//! A new input entity per step prevents undo or autofill from carrying a
//! password across destinations. The destination is frozen before secret entry.
mod preflight;
mod probe;
pub(super) use probe::Check as Readiness;
mod registration;
mod rules;
mod servers;
mod view;
use super::*;
use crate::{
    desktop_guard as guard,
    device::{Attempt, Failure, State},
    protocol::{Credentials, Error},
};
use gpui_kit::component::input::InputEvent;

#[derive(Default)]
pub(super) struct Form {
    stage: Step,
    paired: Option<probe::Paired>,
    editor: Option<rules::Editor>,
    reviewed: Option<Vec<String>>,
    discarded_review: bool,
    epoch: u64,
    task: Option<Task<()>>,
    error: Option<&'static str>,
    animated: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Method {
    Key,
    Login,
    Register,
}

#[derive(Default)]
enum Step {
    #[default]
    Closed,
    Site {
        address: Entity<InputState>,
        method: Method,
        check: probe::Check,
    },
    Account {
        site: String,
        user: Entity<InputState>,
    },
    Secret {
        site: String,
        user: Option<String>,
        input: Entity<InputState>,
        remember: bool,
        remaining: u64,
    },
    Servers(Box<servers::Manager>),
    Preflight(device::preflight::Preflight, Intent, Box<Step>),
    CheckingFile(Box<preflight::PendingFile>),
    Saving(device::saving::Saving),
    Checking(Attempt, Option<Instant>, Method),
    Failed {
        site: String,
        method: Method,
    },
    Register(registration::Draft),
    Submitting(registration::Pending),
    Registered(registration::Received),
    Removing(Option<Instant>),
    Consent {
        startup: bool,
        base: bool,
        optional: privacy::Scope,
        minutes: u32,
        since: Option<Instant>,
    },
}

impl Form {
    pub(crate) fn servers_open(&self) -> bool {
        matches!(self.stage, Step::Servers(_))
    }

    // A short window can be scrolled past the next prompt. Reset only on
    // actual transitions, never on typing, periodic checks or countdowns.
    pub fn scroll_step(&self) -> usize {
        if let Some(page) = self.editor_step() {
            return 11 + page;
        }
        match self.stage {
            Step::Closed => 0,
            Step::Preflight(..) | Step::CheckingFile(_) | Step::Saving(_) => 16,
            Step::Site { .. } => 1,
            Step::Account { .. } => 2,
            Step::Secret { .. } => 3,
            Step::Checking(..) => 4,
            Step::Failed { .. } => 5,
            Step::Register(_) => 6,
            Step::Submitting(_) => 7,
            Step::Registered(_) => 8,
            Step::Removing(_) => 9,
            Step::Consent { .. } => 10,
            Step::Servers(ref list) => 11 + list.step(),
        }
    }

    pub(super) fn testing(&self) -> bool {
        matches!(&self.stage, Step::Site {check, ..} if check.active())
            || self.paired.as_ref().is_some_and(|p| p.check.active())
    }

    pub(super) fn has_paired_test(&self) -> bool {
        self.paired.is_some()
    }

    pub(crate) fn paired_test(&self, host: &device::Device) -> Option<&probe::Check> {
        self.paired
            .as_ref()
            .filter(|probe| probe.matches(host.recipient(), guard::generation()))
            .map(|probe| &probe.check)
    }

    pub(super) fn clear_test(&mut self) {
        if self.paired.take().is_some() {
            self.task = None;
        }
    }

    pub fn busy(&self) -> bool {
        self.editing() || !matches!(self.stage, Step::Closed)
    }
    pub(super) fn abandon(&mut self) {
        let uncertain = matches!(self.stage, Step::Submitting(_));
        *self = Self::default();
        if uncertain {
            self.error = Some(registration::UNKNOWN);
        }
    }

    fn poll(&mut self) -> bool {
        if !self.busy() {
            return false;
        }
        if self.epoch != guard::generation() {
            self.fail(if matches!(self.stage, Step::Submitting(_)) {
                registration::UNKNOWN
            } else {
                "系统会话已改变，请重新操作。"
            });
            return true;
        }
        if self.poll_rules() {
            return true;
        }
        if let Step::Site { check, .. } = &mut self.stage {
            return check.poll();
        }
        if let Step::Submitting(op) = &self.stage {
            if let Some(answer) = op.poll() {
                self.stage = Step::Registered(registration::Received {
                    site: op.site.clone(),
                    username: op.username.clone(),
                    answer,
                });
                return true;
            }
            return false;
        }
        if let Step::Register(draft) = &mut self.stage {
            let seconds = protocol::REGISTRATION.seconds(&draft.site);
            return std::mem::replace(&mut draft.remaining, seconds) != seconds;
        }
        if let Step::Secret {
            site,
            user,
            remaining,
            ..
        } = &mut self.stage
        {
            let seconds = protocol::pairing_delay(user.is_some()).seconds(site);
            return std::mem::replace(remaining, seconds) != seconds;
        }
        if let Step::Removing(since) | Step::Consent { since, .. } = &mut self.stage
            && since.is_some_and(|t| t.elapsed() >= Duration::from_millis(550))
        {
            *since = None;
            return true;
        }
        if let Step::Checking(op, seen, method) = &mut self.stage {
            match op.poll() {
                Ok(true) => {
                    *seen = Some(Instant::now());
                    self.animated = *seen;
                    return true;
                }
                Ok(false) if seen.is_some_and(|t| t.elapsed() >= Duration::from_millis(600)) => {
                    *seen = None;
                    return true;
                }
                Ok(false) => (),
                Err(e) => {
                    self.stage = if e == Error::Cancelled {
                        Step::Closed
                    } else {
                        Step::Failed {
                            site: op.origin().to_owned(),
                            method: *method,
                        }
                    };
                    self.error = Some(match e {
                        Error::Cancelled => "验证已取消或确认已过期，请重新配对。",
                        Error::Conflict => "绑定冲突。请在服务端核对设备，本机不会接管。",
                        Error::Invalid => "输入格式有误，请核对配对信息。",
                        Error::Identity => "无法读取设备身份。请检查 Windows 后重试。",
                        Error::Rejected => "服务已拒绝，请核对账号或设备密钥。",
                        Error::Network => "连接失败或超时，请检查网络与服务地址。",
                        Error::Unconfirmed => "没有收到可信答复。请核对服务版本与地址。",
                        Error::Limited(_) => "服务正在限流，请稍后再配对。",
                        Error::Unavailable(_) => "服务暂不可用，请稍后再配对。",
                    });
                    return true;
                }
            }
        }
        false
    }

    fn fail(&mut self, message: &'static str) {
        self.editor = None;
        self.discarded_review = self.reviewed.take().is_some();
        self.stage = Step::Closed;
        self.error = Some(message);
    }

    fn storage_error(&mut self, why: Failure) {
        self.fail(match why {
            Failure::Changed => "凭据已更改或不可读。请退出并重新核对。",
            Failure::Storage => "无法保存设备密钥。请重试，或取消勾选“记住设备密钥”。",
            Failure::Unverified => "未能确认保存结果。请先核对本机配对。",
            Failure::TimedOut => "保存超时，未完成配对。请核对本机密钥后重试。",
            Failure::Interrupted => "桌面状态或操作已改变，配对已取消。",
        });
    }
}

pub(super) fn field(
    label: &'static str,
    mask: bool,
    value: String,
    w: &mut Window,
    cx: &mut Context<Desktop>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder(label)
            .masked(mask)
            .default_value(value)
            .validate(move |s, _| {
                s.encode_utf16().count() <= if mask { 2048 } else { 255 }
                    && !s.chars().any(char::is_control)
            })
    })
}

// Long ASCII origins must always be readable, including the end of the host.
// Allow reliable wrapping even when a single label is wider than the panel.
pub(super) fn destination(site: &str, p: Ink) -> Div {
    let mut visible = String::new();
    for (i, c) in site.chars().enumerate() {
        if i != 0 && i % 22 == 0 {
            visible.push('\u{200b}');
        }
        visible.push(c);
    }
    bold(visible, 14., p.text).w_full()
}

fn validate_secret(account: bool, secret: &str) -> Result<(), &'static str> {
    if account && secret.is_empty() {
        Err("请输入密码。")
    } else if !account && !protocol::valid_key(secret) {
        Err("请输入完整的设备密钥，不能带空格。")
    } else {
        Ok(())
    }
}

const WAIT_SESSION: &str = "正在等待 Windows 会话服务。恢复后即可连接和上报。";
pub(super) const INVALID_SERVER: &str =
    "请输入完整的服务器地址，例如 https://status.example.com，不含页面路径。";

impl Desktop {
    fn remove_pairing(&mut self, cx: &mut Context<Self>) {
        let removal = self.host.borrow_mut().remove();
        let Some(removal) = removal else {
            self.read_automatic(cx);
            return;
        };
        self.automatic = Default::default();
        self.read_automatic(cx);
        let host = self.host.clone();
        cx.spawn(async move |_, cx| {
            while !removal.done(&mut host.borrow_mut()) {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
            // The task outlives the window that requested removal.
            cx.update(|cx| cx.refresh_windows());
        })
        .detach();
    }

    fn test_fallback(&self) -> Intent {
        if self.page == Page::Health {
            HealthPrivacy
        } else {
            Privacy
        }
    }

    fn poll_test(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let fallback = self.test_fallback();
        let Some(probe) = self.connect.paired.as_mut() else {
            return false;
        };
        let active = w.is_visible() && w.is_window_active();
        if !active
            || !guard::monitor_ready()
            || !probe.matches(self.host.borrow().recipient(), guard::generation())
            || (probe.check.active() && !guard::Foreground::read(w).valid())
        {
            self.connect.clear_test();
            if self.keys[TestServer as usize].is_focused(w) {
                self.keys[fallback as usize].focus(w, cx);
            }
            cx.notify();
            return false;
        }
        if probe.check.poll() {
            if probe.check.waiting() && self.keys[TestServer as usize].is_focused(w) {
                self.keys[fallback as usize].focus(w, cx);
            }
            cx.notify();
        }
        probe.running()
    }

    fn watch_form(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.connect.task = Some(cx.spawn_in(w, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if !weak
                    .update_in(cx, |s, w, cx| {
                        if s.connect.checking_device() {
                            s.poll_device(w, cx);
                            return s.connect.busy();
                        }
                        if s.connect.paired.is_some() {
                            return s.poll_test(w, cx);
                        }
                        if matches!(&s.connect.stage, Step::Servers(list) if list.waiting()) {
                            s.poll_servers(w, cx);
                            return s.connect.servers_open();
                        }
                        if s.poll_program(w, cx) || s.poll_target(w, cx) {
                            return s.connect.busy();
                        }
                        if s.connect.poll() {
                            let focus = match s.connect.stage {
                                Step::Closed
                                    if !s.connect.editing()
                                        && s.page == Page::Privacy
                                        && !s.ask_close =>
                                {
                                    Some(Privacy)
                                }
                                Step::Registered(_) => {
                                    s.host.borrow_mut().registration_pending = false;
                                    Some(LoginExisting)
                                }
                                Step::Failed { .. } => Some(RetryPair),
                                Step::Site { ref check, .. }
                                    if check.waiting()
                                        && s.keys[TestServer as usize].is_focused(w) =>
                                {
                                    Some(Privacy)
                                }
                                _ => None,
                            };
                            if let Some(id) = focus
                                && w.is_window_active()
                            {
                                s.keys[id as usize].focus(w, cx);
                            }
                            cx.notify();
                        }
                        s.connect.busy()
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }

    fn next_on_enter(
        &self,
        input: &Entity<InputState>,
        id: Intent,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(input, w, move |s, field, evt: &InputEvent, w, cx| {
            if matches!(evt, InputEvent::Change)
                && let Step::Site { address, check, .. } = &mut s.connect.stage
                && address == field
            {
                *check = probe::Check::for_address(&field.read(cx).value());
                s.connect.error = None;
                cx.notify();
            }
            if matches!(evt, InputEvent::Change)
                && let Step::Servers(list) = &mut s.connect.stage
                && list.edits(field)
            {
                list.clear_notice();
                cx.notify();
            }
            if !matches!(evt, InputEvent::PressEnter { .. }) {
                return;
            }
            match &s.connect.stage {
                Step::Site { address, .. } if address == field => (),
                Step::Account { user, .. } if user == field => (),
                Step::Servers(list) if list.edits(field) => (),
                _ => return,
            }
            s.connection_action(id, w, cx);
        })
        .detach();
    }

    pub(super) fn can_pair_from_account(&self) -> bool {
        let host = self.host.borrow();
        self.page == Page::Account
            && self.persist
            && !self.rehearse
            && !host.preview()
            && !self.user.editing()
            && !self.user.testing()
            && !self.connect.busy()
            && !self.automatic.busy()
            && !self.storage_unavailable()
            && guard::monitor_ready()
            && host.state() == State::Local
            && !host.saving()
            && !host.credentials_busy()
            && !host.registration_pending
    }

    pub(super) fn pair_from_account(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.can_pair_from_account() || !guard::Foreground::read(w).valid() {
            return;
        }
        let epoch = guard::generation();
        let (site, name) = {
            let host = self.host.borrow();
            let account::Status::Known(identity) = host.account.status() else {
                return;
            };
            let Some(profile) = identity.profile else {
                return;
            };
            if identity.check_password || identity.expires.is_none_or(|at| at <= account::now()) {
                return;
            }
            let Some(site) = protocol::origin(identity.site).filter(|site| site == identity.site)
            else {
                return;
            };
            (site, profile.username.to_string())
        };
        self.act(Privacy, w, cx);
        if self.page != Page::Privacy
            || self.connect.busy()
            || epoch != guard::generation()
            || !guard::Foreground::read(w).valid()
        {
            return;
        }
        self.connect.epoch = epoch;
        let user = field("用户名", false, name, w, cx);
        self.next_on_enter(&user, Continue, w, cx);
        user.update(cx, |v, cx| v.focus(w, cx));
        self.connect.stage = Step::Account { site, user };
        self.watch_form(w, cx);
        cx.notify();
    }

    fn site_form(
        &mut self,
        value: String,
        method: Method,
        epoch: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let check = probe::Check::for_address(&value);
        let address = field("https://", false, value, w, cx);
        self.next_on_enter(&address, Continue, w, cx);
        address.update(cx, |v, cx| v.focus(w, cx));
        self.connect.epoch = epoch;
        self.connect.stage = Step::Site {
            address,
            method,
            check,
        };
        self.watch_form(w, cx);
        cx.notify();
    }

    fn checked_action(
        &mut self,
        id: Intent,
        verified: Option<device::preflight::Verified>,
        file: Option<preferences::FileProof>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page == Page::Account && (id == ServerList || self.connect.servers_open()) {
            self.server_action(id, w, cx);
            return;
        }
        let health_test = self.page == Page::Health
            && matches!(id, TestServer | StopTest)
            && !self.connect.busy()
            && self.persist
            && !self.host.borrow().preview();
        if self.connect.editing()
            || (self.page != Page::Privacy && !health_test)
            || self.rehearse
            || !w.is_visible()
            || !w.is_window_active()
        {
            return;
        }
        let preview = self.host.borrow().preview();
        let window = guard::Foreground::read(w);
        let epoch = guard::generation();
        self.connect.error = None;
        self.connect.discarded_review = false;
        if self.connect.busy() && epoch != self.connect.epoch {
            self.connect.abandon();
            cx.notify();
            return;
        }
        let state = self.host.borrow().state();
        let ready = preview || guard::monitor_ready();
        if id == ServerList || matches!(self.connect.stage, Step::Servers(_)) {
            return self.server_action(id, w, cx);
        }
        if matches!(id, StartShare | SubmitRegistration | Verify | AcceptDevice)
            && self.host.borrow().credentials_busy()
        {
            self.connect.error = Some(device::preflight::BUSY);
            cx.notify();
            return;
        }
        let mut focus = Back;
        match id {
            ReviewShare | ReviewStartup
                if matches!(state, State::Paired { .. })
                    && !self.storage_unavailable()
                    && ready
                    && !self.host.borrow().snapshot().active
                    && self.host.borrow().snapshot().start_issue.is_none()
                    && !self.connect.busy() =>
            {
                let startup = id == ReviewStartup;
                if startup && !self.can_choose_startup() {
                    return;
                }
                self.connect.epoch = epoch;
                self.connect.stage = Step::Consent {
                    startup,
                    base: false,
                    optional: Default::default(),
                    minutes: 30,
                    since: Some(Instant::now()),
                };
                self.watch_form(w, cx);
                focus = AllowBase;
            }
            AllowBase | AllowApp | AllowTitle | AllowScreen | Timed15 | Timed30 | Timed60
            | UntilStop => {
                let Step::Consent {
                    startup,
                    base,
                    optional,
                    minutes,
                    since,
                } = &mut self.connect.stage
                else {
                    return;
                };
                match id {
                    AllowBase => {
                        *base = !*base;
                        if !*base {
                            *optional = Default::default();
                        }
                    }
                    AllowApp if *base => optional.toggle_app(privacy::AppMode::Name),
                    AllowTitle if *base => optional.toggle_app(privacy::AppMode::WithTitle),
                    AllowScreen if *base => optional.screen = !optional.screen,
                    AllowApp | AllowTitle | AllowScreen => return,
                    Timed15 => *minutes = 15,
                    Timed30 => *minutes = 30,
                    Timed60 => *minutes = 60,
                    UntilStop if *startup => return,
                    _ => *minutes = 0,
                }
                *since = Some(Instant::now());
                focus = id;
            }
            StartShare => {
                let Step::Consent {
                    startup,
                    base: true,
                    optional,
                    minutes,
                    since,
                } = self.connect.stage
                else {
                    return;
                };
                if since.is_some() {
                    return;
                }
                if startup && optional.any() && self.interval >= minutes.saturating_mul(60) {
                    return;
                }
                self.keys[Privacy as usize].focus(w, cx);
                if startup && self.connect.draft_rules() {
                    self.connect
                        .fail("请先在隐私规则中保存名单，再设置启动上报。");
                    cx.notify();
                    return;
                }
                if !startup && optional.any() {
                    if let Some(names) = self.connect.reviewed.take() {
                        return self.persist_rules(names, verified, w, cx);
                    }
                    if self.profile.rules_pending() {
                        self.connect
                            .fail("排除名单未保存。未开始上报，请重新核对。");
                        cx.notify();
                        return;
                    }
                }
                if !preview && file.is_none() {
                    return self.begin_share_check(verified, w, cx);
                }
                self.connect = Default::default();
                if !preview
                    && (self.interval != self.profile.interval
                        || (optional.screen
                            && self.prefs.screenshot != self.profile.prefs.screenshot)
                        || !file.as_ref().is_some_and(|f| f.matches(&self.profile)))
                {
                    self.connect
                        .fail("设置已更改或不可读，请重开窗口核对后再授权。");
                    cx.notify();
                    return;
                }
                if startup {
                    return self.check_automatic(optional, minutes, epoch, w, cx);
                }
                let verified = verified.zip(file).map(|(v, proof)| v.with_file(proof));
                if self.host.borrow_mut().start(
                    crate::sharing::Consent {
                        minutes,
                        epoch,
                        window,
                        scope: optional,
                        screen_interval: self
                            .prefs
                            .screenshot
                            .interval()
                            .filter(|_| optional.screen),
                        startup: None,
                    },
                    &self.profile,
                    verified,
                ) {
                    self.history_open = false;
                    self.retry_motion = None;
                    Self::observe_reports(w, cx);
                    focus = Pause;
                } else {
                    self.connect
                        .fail("无法开始上报。请核对凭据与桌面状态，必要时重新配对。");
                }
            }
            StopTest if self.connect.testing() => {
                if let Some(probe) = &mut self.connect.paired {
                    probe.check.cancel();
                } else if let Step::Site { check, .. } = &mut self.connect.stage {
                    check.cancel();
                }
                focus = TestServer;
            }
            TestServer if self.connect.testing() => return,
            TestServer
                if matches!(state, State::Paired { .. })
                    && ready
                    && !preview
                    && !self.connect.busy()
                    && !self.automatic.busy()
                    && !self.picture.open()
                    && !self.ask_close =>
            {
                let host = self.host.borrow();
                let Some(recipient) = host.recipient() else {
                    return;
                };
                let mut probe = self
                    .connect
                    .paired
                    .take()
                    .filter(|p| p.matches(Some(recipient), epoch))
                    .unwrap_or_else(|| probe::Paired::new(recipient, epoch));
                probe.check.begin(recipient.1.to_owned(), epoch, window);
                drop(host);
                focus = if probe.check.waiting() {
                    self.test_fallback()
                } else {
                    TestServer
                };
                let ticking = probe.running();
                self.connect.paired = Some(probe);
                if ticking {
                    self.watch_form(w, cx);
                }
            }
            TestServer
                if state == State::Local && !preview && ready && !self.storage_unavailable() =>
            {
                let Step::Site { address, check, .. } = &mut self.connect.stage else {
                    return;
                };
                if let Some(origin) = protocol::origin(&address.read(cx).value()) {
                    check.begin(origin, epoch, window);
                } else {
                    self.connect.error = Some(INVALID_SERVER);
                    address.update(cx, |v, cx| v.focus(w, cx));
                    cx.notify();
                    return;
                }
                focus = if check.waiting() { Privacy } else { TestServer };
            }
            SubmitRegistration
                if state == State::Local && ready && !self.storage_unavailable() && !preview =>
            {
                let Step::Register(draft) = &mut self.connect.stage else {
                    return;
                };
                if draft.remaining > 0 || protocol::REGISTRATION.seconds(&draft.site) > 0 {
                    return;
                }
                if !verified.is_some_and(|v| v.consume(&self.host.borrow(), epoch)) {
                    self.connect.storage_error(Failure::Interrupted);
                    cx.notify();
                    return;
                }
                if !draft.validate_all(w, cx) {
                    cx.notify();
                    return;
                }
                match draft.begin(epoch, w, cx) {
                    Ok(pending) => {
                        self.host.borrow_mut().registration_pending = true;
                        self.connect.stage = Step::Submitting(pending);
                        focus = CancelDevice;
                    }
                    Err(problem) => {
                        self.connect.error = Some(problem);
                        cx.notify();
                        return;
                    }
                }
            }
            LoginExisting | ChooseName
                if state == State::Local && ready && !self.storage_unavailable() =>
            {
                let Step::Registered(result) = &self.connect.stage else {
                    return;
                };
                let site = result.site.clone();
                if id == ChooseName {
                    self.connect.stage =
                        Step::Register(registration::Draft::new(site, String::new(), w, cx));
                } else {
                    let user = field("用户名", false, result.username.to_string(), w, cx);
                    self.next_on_enter(&user, Continue, w, cx);
                    user.update(cx, |v, cx| v.focus(w, cx));
                    self.connect.stage = Step::Account { site, user };
                }
                cx.notify();
                return;
            }
            KeyMethod | LoginMethod | RegisterMethod | RetryPair | EditSite
                if state == State::Local
                    && !self.host.borrow().saving()
                    && ready
                    && !self.storage_unavailable() =>
            {
                let chosen = match id {
                    LoginMethod => Method::Login,
                    RegisterMethod => Method::Register,
                    _ => Method::Key,
                };
                if matches!(id, KeyMethod | LoginMethod | RegisterMethod)
                    && let Step::Site {
                        address, method, ..
                    } = &mut self.connect.stage
                {
                    *method = chosen;
                    address.update(cx, |v, cx| v.focus(w, cx));
                    cx.notify();
                    return;
                }
                let (method, value) = match (&self.connect.stage, id) {
                    (Step::Checking(op, None, Method::Key), LoginMethod)
                        if op.pairing_note() == Some(protocol::PairingNote::Unbound)
                            && window.valid() =>
                    {
                        (Method::Login, op.origin().to_owned())
                    }
                    (Step::Register(draft), EditSite) => (Method::Register, draft.site.clone()),
                    (Step::Failed { site, method }, RetryPair) => (*method, site.clone()),
                    (Step::Account { site, .. }, EditSite) => (Method::Login, site.clone()),
                    (Step::Secret { site, user, .. }, EditSite) => (
                        if user.is_some() {
                            Method::Login
                        } else {
                            Method::Key
                        },
                        site.clone(),
                    ),
                    (Step::Closed, KeyMethod | LoginMethod | RegisterMethod) => (
                        chosen,
                        if preview {
                            "https://demo.example".into()
                        } else {
                            String::new()
                        },
                    ),
                    _ => return,
                };
                self.host.borrow_mut().registration_pending = false;
                return self.site_form(value, method, epoch, w, cx);
            }
            Continue => {
                let (site, user) = match &self.connect.stage {
                    Step::Site {
                        address, method, ..
                    } => {
                        let Some(site) = protocol::origin(&address.read(cx).value()) else {
                            self.connect.error = Some(INVALID_SERVER);
                            cx.notify();
                            return;
                        };
                        if *method == Method::Register {
                            self.connect.stage = Step::Register(registration::Draft::new(
                                site,
                                if preview {
                                    "Fixture".into()
                                } else {
                                    String::new()
                                },
                                w,
                                cx,
                            ));
                            cx.notify();
                            return;
                        }
                        if *method == Method::Login {
                            let user = field(
                                "用户名",
                                false,
                                if preview {
                                    "Fixture".into()
                                } else {
                                    String::new()
                                },
                                w,
                                cx,
                            );
                            self.next_on_enter(&user, Continue, w, cx);
                            user.update(cx, |v, cx| v.focus(w, cx));
                            self.connect.stage = Step::Account { site, user };
                            cx.notify();
                            return;
                        }
                        (site, None)
                    }
                    Step::Account { site, user } => {
                        let user = user.read(cx).value();
                        if user.trim().is_empty() || user.encode_utf16().count() > 128 {
                            self.connect.error = Some("请输入用户名，最多 128 个字符。");
                            cx.notify();
                            return;
                        }
                        (site.clone(), Some(user.to_string()))
                    }
                    _ => return,
                };
                let input = field(
                    if user.is_some() {
                        "输入密码"
                    } else {
                        "输入设备密钥"
                    },
                    true,
                    if preview {
                        "fixture-only".into()
                    } else {
                        String::new()
                    },
                    w,
                    cx,
                );
                // Enter auto-repeat must never cross from a secret field
                // into a network dispatch. Verification needs explicit focus.
                input.update(cx, |v, cx| v.focus(w, cx));
                self.connect.stage = Step::Secret {
                    remaining: protocol::pairing_delay(user.is_some()).seconds(&site),
                    site,
                    user,
                    input,
                    remember: false,
                };
                cx.notify();
                return;
            }
            Verify => {
                let Step::Secret {
                    site,
                    user,
                    input,
                    remember,
                    remaining: 0,
                } = &self.connect.stage
                else {
                    return;
                };
                let method = if user.is_some() {
                    Method::Login
                } else {
                    Method::Key
                };
                let secret = input.read(cx).value();
                if let Err(reason) = validate_secret(user.is_some(), &secret) {
                    self.connect.error = Some(reason);
                    input.update(cx, |v, cx| v.focus(w, cx));
                    cx.notify();
                    return;
                }
                let credentials = match user {
                    Some(username) => Credentials::Account {
                        username: username.clone(),
                        password: secret.to_string(),
                    },
                    None => Credentials::Key(secret.to_string()),
                };
                match self.host.borrow_mut().begin_checked(
                    site,
                    credentials,
                    *remember,
                    epoch,
                    window,
                    verified,
                ) {
                    Ok(op) => {
                        self.connect.stage = Step::Checking(op, None, method);
                        focus = CancelDevice;
                    }
                    Err(e) => self.connect.storage_error(e),
                }
            }
            AcceptDevice if matches!(&self.connect.stage,Step::Checking(op,None,_) if op.ready()) =>
            {
                let Step::Checking(op, _, _) = std::mem::take(&mut self.connect.stage) else {
                    return;
                };
                let valid =
                    || w.is_visible() && w.is_window_active() && (preview || window.valid());
                let accepted = self
                    .host
                    .borrow_mut()
                    .begin_accept(op, valid, verified, window);
                match accepted {
                    Ok(None) => self.connect.animated = Some(Instant::now()),
                    Ok(Some((save, settlement))) => {
                        self.connect.stage = Step::Saving(save);
                        self.watch_save(settlement, cx);
                        focus = CancelDevice;
                    }
                    Err(e) => self.connect.storage_error(e),
                }
            }
            ForgetDevice
                if !self.connect.busy()
                    && matches!(
                        state,
                        State::Locked | State::Paired { .. } | State::RemovalFailed
                    ) =>
            {
                self.connect.stage = Step::Removing(Some(Instant::now()));
                self.connect.epoch = epoch;
                self.watch_form(w, cx);
                focus = CancelDevice;
            }
            RemoveDevice if matches!(self.connect.stage, Step::Removing(None)) => {
                self.connect = Default::default();
                self.remove_pairing(cx);
            }
            CancelDevice => self.connect.abandon(),
            _ => return,
        }
        if id == AcceptDevice && !self.host.borrow().saving() {
            self.read_automatic(cx);
        }
        self.keys[focus as usize].focus(w, cx);
        cx.notify();
    }
}
