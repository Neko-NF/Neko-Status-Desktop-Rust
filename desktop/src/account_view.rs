//! Account navigation and the lifetime of edit fields. Leaving the foreground
//! drops the draft. Only the resident knows about access and renewal tokens.
use super::*;
use crate::{
    account::{self, Action, Job, Message, Status},
    desktop_guard as guard,
    protocol::account::Operation,
};
mod alerts;
mod editor;
mod follows;
mod photo;
mod profile;
mod view;
use editor::{Editor, Mode};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Deadlines {
    remaining: u64,
    ready: bool,
    active: bool,
    renewable: bool,
    alerts: account::alerts::Status,
    alert_ready: bool,
}

#[derive(Default)]
pub(super) struct Panel {
    editor: Option<Editor>,
    follows: Option<follows::Feed>,
    alert_consent: Option<alerts::Consent>,
    avatar: Option<photo::EditSession>,
    icon: Option<Arc<RenderImage>>,
    confirm: Option<(Intent, Instant)>,
    site: String,
    confirmed_site: bool,
    retry_name: Option<(zeroize::Zeroizing<String>, bool)>,
    warning: Option<&'static str>,
    task: Option<Task<()>>,
    epoch: u64,
    waiting: bool,
}

impl Panel {
    pub fn hidden(&self) -> bool {
        self.task.is_none()
    }

    pub(super) fn changing_avatar(&self) -> bool {
        self.avatar.is_some()
    }

    pub fn testing(&self) -> bool {
        self.editor
            .as_ref()
            .and_then(|e| e.readiness.as_ref())
            .is_some_and(connection::Readiness::active)
    }

    pub fn editing(&self) -> bool {
        self.avatar.is_some()
            || self.follows_open()
            || self.alert_consent.is_some()
            || self.confirm.is_some()
            || self.waiting
            || self
                .editor
                .as_ref()
                .is_some_and(|e| e.mode != Mode::Address)
    }

    pub fn scroll_step(&self) -> usize {
        if self.alert_consent.is_some() {
            19
        } else if let Some(feed) = &self.follows {
            feed.scroll_step()
        } else if self.waiting {
            7
        } else if let Some(draft) = &self.avatar {
            draft.step()
        } else if self.confirm.is_some() {
            6
        } else if let Some(editor) = &self.editor {
            editor
                .conflict()
                .map_or(1 + editor.mode as usize, |i| 14 + i)
        } else {
            0
        }
    }

    fn edit(&mut self, mode: Mode, w: &mut Window, cx: &mut Context<Desktop>) {
        let value = if mode == Mode::Address {
            self.site.clone()
        } else {
            String::new()
        };
        let previous = self.retry_name.take().filter(|_| mode == Mode::Login);
        let mut editor = Editor::new(
            mode,
            previous.as_ref().map_or(value, |(s, _)| s.to_string()),
            None,
            w,
            cx,
        );
        if let Some((_, remember)) = previous {
            editor.remember = remember;
            editor.inputs[1].1.update(cx, |v, cx| v.focus(w, cx));
        }
        self.editor = Some(editor);
        self.warning = None;
        self.confirm = None;
    }
}

impl Desktop {
    fn account_preview(&self) -> bool {
        self.host.borrow().preview() || self.rehearse || !self.persist
    }

    pub(crate) fn account_choosing_site(&self) -> bool {
        self.page == Page::Account
            && !self.account_preview()
            && !self.user.hidden()
            && !self.user.waiting
            && self.user.epoch == guard::generation()
            && self
                .user
                .editor
                .as_ref()
                .is_some_and(|e| e.mode == Mode::Address)
            && matches!(self.host.borrow().account.status(), Status::Empty)
    }

    pub(crate) fn take_account_site(&mut self, cx: &App) -> Option<String> {
        if !self.account_choosing_site() {
            return None;
        }
        let editor = self.user.editor.as_mut()?;
        // Cancel before opening the address book, even if its read is slow.
        editor.readiness = None;
        Some(editor.get(0, cx).to_string())
    }

    fn poll_account_test(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(check) = self.user.editor.as_mut().and_then(|e| e.readiness.as_mut()) else {
            return false;
        };
        if check.active() && !guard::Foreground::read(w).valid() {
            check.cancel();
            cx.notify();
        } else if check.poll() {
            if check.waiting() && self.keys[TestServer as usize].is_focused(w) {
                self.keys[AccountPage as usize].focus(w, cx);
            }
            cx.notify();
        }
        check.active()
    }

    pub(crate) fn fill_account_site(
        &mut self,
        site: String,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.account_choosing_site() {
            self.user.site = site;
            self.user.confirmed_site = false;
            self.user.retry_name = None;
            self.user.edit(Mode::Address, w, cx);
        }
        cx.notify();
    }

    pub(super) fn close_account(&mut self, cx: &mut Context<Self>) {
        self.host.borrow().account.cancel_alert_start();
        if self.page == Page::Account && self.connect.servers_open() {
            self.connect.abandon();
        }
        if self.host.borrow().account.busy() {
            let host = self.host.clone();
            host.borrow().account.cancel();
            // The host survives a closed window. Dispose of cancelled replies
            // without waiting for the next visit to the account page.
            cx.spawn(async move |_, cx| {
                while host.borrow_mut().account.drain_cancelled() {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                }
            })
            .detach();
        }
        if matches!(
            self.host.borrow().account.message,
            Some(
                Message::Done(_)
                    | Message::ProfileSaved
                    | Message::ProfileField(..)
                    | Message::CurrentPassword
            )
        ) {
            self.host.borrow_mut().account.message = None;
        }
        self.user.clear_images(cx);
        self.user = Panel::default();
        cx.notify();
    }

    pub(super) fn restore_account_focus(&self, w: &mut Window, cx: &mut Context<Self>) {
        if self.page == Page::Account && !self.ask_close {
            let target = if self.user.awaiting_avatar_source() {
                CancelAccount
            } else {
                ResumeAccount
            };
            self.keys[target as usize].focus(w, cx);
        }
    }

    // Only redraw for a visible deadline, including the end of the
    // confirmation guard. The panel has no periodic network activity.
    fn account_deadlines(&self) -> Deadlines {
        if let Some(form) = &self.user.editor
            && form.mode != Mode::Profile
        {
            return Deadlines {
                remaining: form.seconds(&self.user.site),
                ..Default::default()
            };
        }
        let host = self.host.borrow();
        let Status::Known(who) = host.account.status() else {
            return Deadlines::default();
        };
        let now = account::now();
        let (remaining, ready) = match self.user.confirm {
            Some((id, at)) => (
                match id {
                    SignOut => Operation::Logout.seconds(who.site),
                    RenewLogin => Operation::Refresh.seconds(who.site),
                    SubmitAccount => Operation::Edit
                        .seconds(who.site)
                        .max(Operation::Me.seconds(who.site)),
                    _ => 0,
                },
                at.elapsed() >= Duration::from_millis(600),
            ),
            None if (self.user.edits_profile() || self.user.avatar.is_some())
                && who.profile.is_some() =>
            {
                (
                    Operation::Edit
                        .seconds(who.site)
                        .max(Operation::Me.seconds(who.site)),
                    false,
                )
            }
            None if self.user.follows_open() => (
                Operation::Follows.seconds(who.site),
                self.user.follow_ready(),
            ),
            None => (Operation::Me.seconds(who.site), false),
        };
        Deadlines {
            remaining,
            ready,
            active: who.expires.is_some_and(|e| e > now),
            renewable: !who.check_password && who.renewal_until > now,
            alerts: host.account.alerts_status(),
            alert_ready: self
                .user
                .alert_consent
                .as_ref()
                .is_some_and(|consent| consent.ready(&who)),
        }
    }

    fn keep_account_focus(&self, deadlines: Deadlines, w: &mut Window, cx: &mut Context<Self>) {
        let focused = |id: Intent| self.keys[id as usize].is_focused(w);
        if (!deadlines.alerts.phase.working() && focused(StopAlerts))
            || (!deadlines.active
                && (focused(ReviewAlerts) || focused(RevokeAlerts) || focused(BeginAlerts)))
            || (!deadlines.alert_ready && focused(BeginAlerts))
            || (!deadlines.active
                && (focused(ChangePassword)
                    || focused(RefreshProfile)
                    || focused(PairFromAccount)
                    || focused(OpenFollows)
                    || focused(EditProfile)
                    || focused(EditAvatar)
                    || (self.user.edits_profile()
                        && (focused(SubmitAccount) || focused(ConfirmAccount)))))
            || (!deadlines.renewable && focused(RenewLogin))
        {
            self.keys[AccountPage as usize].focus(w, cx);
        }
    }

    pub(super) fn open_account(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_visible() || !w.is_window_active() || self.ask_close {
            return;
        }
        if self.page == Page::Overview {
            self.return_focus = Home
        }
        self.page = Page::Account;
        self.user.clear_images(cx);
        self.user = Panel {
            epoch: guard::generation(),
            site: self.host.borrow().origin().unwrap_or_default().to_owned(),
            ..Default::default()
        };
        self.keys[AccountPage as usize].focus(w, cx);
        self.user.task = Some(cx.spawn_in(w, async move |weak, cx| {
            let mut delay = 100;
            let mut last = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
                if !weak
                    .update_in(cx, |s, w, cx| {
                        if s.page != Page::Account
                            || (!w.is_window_active() && !s.user.awaiting_avatar_source())
                            || !w.is_visible()
                            || (s.user.follows_open() && !guard::Foreground::read(w).valid())
                            || s.user.epoch != guard::generation()
                        {
                            s.restore_account_focus(w, cx);
                            s.close_account(cx);
                            return false;
                        }
                        let finished = s.host.borrow_mut().account.poll();
                        // Cleanup after a blur can finish while the user is
                        // already back on this page. It need not be our poll
                        // that consumes the result.
                        if finished || (s.user.waiting && !s.host.borrow().account.busy()) {
                            s.after_account(w, cx);
                        }
                        if !s.user.waiting {
                            s.expire_follows(w, cx);
                        }
                        let updating_avatar = s.poll_avatar(w, cx);
                        let testing = s.poll_account_test(w, cx);
                        delay = if updating_avatar
                            || testing
                            || s.user.waiting
                            || s.user.confirm.is_some_and(|(_, when)| {
                                when.elapsed() < Duration::from_millis(700)
                            }) {
                            100
                        } else {
                            500
                        };
                        let deadlines = s.account_deadlines();
                        if !s.user.waiting && last.replace(deadlines) != Some(deadlines) {
                            s.keep_account_focus(deadlines, w, cx);
                            cx.notify()
                        }
                        true
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
        self.host.borrow_mut().account.poll();
        let preview = self.account_preview();
        let check = {
            let host = self.host.borrow();
            matches!(host.account.status(), Status::Unopened) && host.account.message.is_none()
        };
        if !preview && check {
            self.run_account(Action::Read, w, cx);
        } else {
            self.after_account(w, cx);
        }
        cx.notify();
    }

    fn after_account(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.finish_follows(w, cx) {
            return;
        }
        self.refresh_avatar(cx);
        let preview = self.account_preview();
        if self.user.edits_profile()
            && !self.host.borrow().account.busy()
            && self.resume_profile(w, cx)
        {
            self.user.waiting = false;
            cx.notify();
            return;
        }
        let host = self.host.borrow();
        let correcting =
            self.user.waiting && host.account.message == Some(Message::CurrentPassword);
        self.user.warning = None;
        self.user.waiting = host.account.busy();
        if preview || matches!(host.account.status(), Status::Empty) {
            let mode = if !self.user.confirmed_site || self.user.site.is_empty() {
                Mode::Address
            } else {
                Mode::Login
            };
            self.user.edit(mode, w, cx);
        } else if self.user.waiting {
            self.keys[CancelAccount as usize].focus(w, cx);
        } else {
            // A device may belong to another server. Always show and confirm
            // the account address again after logout or a failed renewal.
            if let Status::Known(who) = host.account.status() {
                self.user.site = who.site.to_string();
            }
            self.user.confirmed_site = false;
            self.user.retry_name = None;
            if correcting {
                drop(host);
                self.host.borrow_mut().account.message = None;
                self.user.edit(Mode::Password, w, cx);
                if let Some(editor) = &mut self.user.editor {
                    editor.error = Some((0, "当前密码不正确，请重新输入。"));
                }
            } else {
                let focus = match host.account.status() {
                    Status::Unopened | Status::Locked => CheckAccount,
                    _ => AccountPage,
                };
                self.keys[focus as usize].focus(w, cx);
            }
        }
        cx.notify();
    }

    fn run_account(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        if self.account_preview() {
            return;
        }
        self.user.warning = None;
        self.user.confirm = None;
        self.user.clear_images(cx);
        if !self.user.edits_profile() {
            self.user.editor = None;
        }
        self.user.retry_name = match &action {
            Action::Login { name, remember, .. } => Some((name.clone(), *remember)),
            Action::Register { name, .. } => Some((name.clone(), false)),
            _ => None,
        };
        let window = guard::Foreground::read(w);
        let result = self.host.borrow_mut().account.start(action, window);
        match result {
            Ok(revision) => {
                if let Some(feed) = &mut self.user.follows {
                    feed.revision = revision;
                }
                self.user.waiting = true;
                self.keys[CancelAccount as usize].focus(w, cx);
            }
            Err(e) => {
                self.after_account(w, cx);
                self.user.warning = Some(e);
            }
        }
        cx.notify();
    }

    pub(super) fn account_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Account
            || self.connect.servers_open()
            || self.ask_close
            || !w.is_visible()
            || !w.is_window_active()
            || self.user.task.is_none()
        {
            return;
        }
        if self.user.epoch != guard::generation() {
            self.close_account(cx);
            return;
        }
        if self.host.borrow().account.busy() {
            if id == CancelAccount {
                self.user.retry_name = None;
                let stopped = {
                    let mut host = self.host.borrow_mut();
                    host.account.cancel();
                    host.account.poll()
                };
                if stopped {
                    self.after_account(w, cx);
                } else {
                    self.user.warning = Some("正在停止。已提交的请求可能已生效。");
                    cx.notify();
                }
            }
            return;
        }
        if self.user.alert_consent.is_some()
            || matches!(
                id,
                ReviewAlerts | BeginAlerts | StopAlerts | RevokeAlerts | CancelAlerts
            )
        {
            return self.alert_action(id, w, cx);
        }
        if self.user.follows_open()
            || matches!(
                id,
                OpenFollows | RefreshFollows | PreviousFollows | NextFollows
            )
        {
            return self.follow_action(id, w, cx);
        }
        let preview = self.account_preview();
        if id == PairFromAccount {
            return self.pair_from_account(w, cx);
        }
        if !preview && (self.user.avatar.is_some() || id == EditAvatar) {
            self.avatar_action(id, w, cx);
            cx.notify();
            return;
        }
        if !preview && (self.user.edits_profile() || id == EditProfile) {
            self.profile_action(id, w, cx);
            cx.notify();
            return;
        }
        if matches!(id, TestServer | StopTest) {
            if !self.account_choosing_site() || !guard::monitor_ready() {
                return;
            }
            let Some(editor) = self.user.editor.as_mut() else {
                return;
            };
            if id == StopTest {
                if let Some(check) = &mut editor.readiness {
                    check.cancel();
                }
            } else if let Some(target) = editor.target(w, cx) {
                let check = editor.readiness.get_or_insert_default();
                check.begin(target, self.user.epoch, guard::Foreground::read(w));
            }
            if editor.error.is_none() {
                let waiting = editor
                    .readiness
                    .as_ref()
                    .is_some_and(connection::Readiness::waiting);
                self.keys[if waiting { AccountPage } else { TestServer } as usize].focus(w, cx);
            }
            cx.notify();
            return;
        }
        let editor = self.user.editor.as_mut();
        self.user.warning = None;
        match id {
            CheckAccount if !preview => self.run_account(Action::Read, w, cx),
            EnterServer => {
                if let Some(site) = editor.and_then(|e| e.target(w, cx)) {
                    self.user.site = site;
                    self.user.confirmed_site = true;
                    self.host.borrow_mut().account.message = None;
                    self.user.edit(Mode::Login, w, cx);
                }
            }
            AccountLogin | AccountRegister | AccountAddress if editor.is_some() => {
                let mode = match id {
                    AccountLogin => Mode::Login,
                    AccountRegister => Mode::Register,
                    _ => Mode::Address,
                };
                if !self.user.confirmed_site
                    || editor.is_some_and(|e| e.mode == mode || e.mode == Mode::Password)
                {
                    return;
                }
                self.host.borrow_mut().account.message = None;
                self.user.edit(mode, w, cx);
            }
            SubmitAccount if !preview => {
                let Some(form) = editor.as_deref() else {
                    return;
                };
                if (form.mode != Mode::Password && !self.user.confirmed_site)
                    || form.seconds(&self.user.site) > 0
                {
                    return;
                }
                if let Some(action) = editor.and_then(|e| e.submit(&self.user.site, w, cx)) {
                    self.run_account(action, w, cx);
                }
            }
            ChangePassword if !preview => {
                self.host.borrow_mut().account.message = None;
                self.user.edit(Mode::Password, w, cx);
            }
            RefreshProfile if !preview => self.run_account(Action::Profile, w, cx),
            RenewLogin | SignOut | RemoveLogin if !preview => {
                self.user.confirm = Some((id, Instant::now()));
                self.keys[CancelAccount as usize].focus(w, cx);
            }
            ConfirmAccount if !preview => {
                let Some((choice, at)) = self.user.confirm else {
                    return;
                };
                if at.elapsed() < Duration::from_millis(600) {
                    return;
                }
                let action = match choice {
                    RenewLogin => Action::Refresh,
                    SignOut => Action::Logout,
                    RemoveLogin => Action::Remove,
                    _ => return,
                };
                self.run_account(action, w, cx);
            }
            CancelAccount => {
                if editor.is_some_and(|e| matches!(e.mode, Mode::Login | Mode::Register)) {
                    self.user.edit(Mode::Address, w, cx);
                } else {
                    self.user.confirm = None;
                    self.user.editor = None;
                    self.keys[AccountPage as usize].focus(w, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }
}
