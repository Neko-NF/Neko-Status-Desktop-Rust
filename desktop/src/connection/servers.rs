//! Choosing a saved address only fills a new server field, before secret
//! entry. Editing this list never retargets a device or a signed-in account.
mod pending;
mod view;
use super::*;
use crate::vault::servers::{Book, Change, LIMIT, Problem};
use pending::{Job, Pending, Reply};

#[derive(Clone, Copy)]
enum Destination {
    Device(Method),
    Account,
}

enum Storage {
    Waiting(Pending),
    Ready(Book),
    Failed(Problem),
}

impl Storage {
    fn start(job: Job, epoch: u64, window: guard::Foreground) -> Self {
        match Pending::start(job, epoch, window) {
            Ok(pending) => Self::Waiting(pending),
            Err(issue) => Self::Failed(issue),
        }
    }
}

pub(super) struct Manager {
    storage: Storage,
    back: Option<(Destination, String)>,
    handles: [[FocusHandle; 2]; LIMIT],
    page: PageState,
    notice: Option<(&'static str, bool)>,
}

struct Draft {
    index: Option<usize>,
    field: Entity<InputState>,
}

enum PageState {
    List,
    Edit(Draft),
    Review(Change, Option<Draft>),
}

impl Manager {
    pub(super) fn step(&self) -> usize {
        if self.waiting() {
            return 3;
        }
        match self.page {
            PageState::List => 0,
            PageState::Edit(_) => 1,
            PageState::Review(..) => 2,
        }
    }

    pub(super) fn edits(&self, input: &Entity<InputState>) -> bool {
        matches!(&self.page, PageState::Edit(draft) if draft.field == *input)
    }

    pub(super) fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub(super) fn waiting(&self) -> bool {
        matches!(self.storage, Storage::Waiting(_))
    }

    fn sites(&self) -> Option<&[String]> {
        let Storage::Ready(book) = &self.storage else {
            return None;
        };
        book.sites()
    }

    fn dispatch(&mut self, epoch: u64, window: guard::Foreground, job: impl FnOnce(Book) -> Job) {
        if !matches!(self.storage, Storage::Ready(_)) {
            return;
        }
        if let Storage::Ready(book) =
            std::mem::replace(&mut self.storage, Storage::Failed(Problem::Unavailable))
        {
            self.page = PageState::List;
            self.notice = None;
            self.storage = Storage::start(job(book), epoch, window);
        }
    }

    fn review(&mut self, change: Change) -> Result<(), Problem> {
        let Storage::Ready(book) = &self.storage else {
            return Err(Problem::Unavailable);
        };
        book.preview(&change)?;
        let old = std::mem::replace(&mut self.page, PageState::List);
        let draft = if let PageState::Edit(draft) = old {
            Some(draft)
        } else {
            None
        };
        self.page = PageState::Review(change, draft);
        self.notice = None;
        Ok(())
    }

    fn problem(&mut self, issue: Problem) {
        if self.waiting() || matches!(issue, Problem::Changed | Problem::Unavailable) {
            let opening = matches!(
                &self.storage,
                Storage::Waiting(request) if request.operation.keeps_address(&issue)
            );
            if !opening && let Some((_, address)) = &mut self.back {
                address.clear();
            }
            self.storage = Storage::Failed(issue);
            self.page = PageState::List;
            self.notice = None;
        } else {
            self.notice = Some((message(&issue), true));
        }
    }
}

fn message(issue: &Problem) -> &'static str {
    match issue {
        Problem::Invalid => INVALID_SERVER,
        Problem::Duplicate => "这个地址已经在常用服务器中。",
        Problem::Full => "已保存 8 个地址，请先移除一个。",
        Problem::Same => "地址没有变化。",
        Problem::Unavailable => "暂时无法读取或更改常用服务器，请稍后重试。",
        Problem::Changed => "常用服务器已经变化。请重新读取后再操作。",
        Problem::Unconfirmed => "无法确认更改结果，请重新读取常用服务器。",
        Problem::Interrupted => "操作已取消，未提交更改。",
        Problem::Expired => "操作超时，请稍后重新读取常用服务器。",
        Problem::Busy => "上次操作还没结束，请稍后重新读取。",
    }
}

impl Desktop {
    fn server_window(&self, w: &Window) -> bool {
        (self.page == Page::Privacy || self.account_choosing_site())
            && !self.rehearse
            && !self.ask_close
            && !self.host.borrow().preview()
            && guard::monitor_ready()
            && w.is_visible()
            && w.is_window_active()
            && guard::Foreground::read(w).valid()
            && (!self.connect.busy() || self.connect.epoch == guard::generation())
    }

    fn can_fill(&self) -> bool {
        self.account_choosing_site()
            || (self.page == Page::Privacy
                && self.host.borrow().state() == State::Local
                && !self.host.borrow().saving()
                && !self.storage_unavailable())
    }

    fn return_to_origin(
        &mut self,
        target: Destination,
        site: String,
        epoch: u64,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.connect.abandon();
        match (target, self.page) {
            (Destination::Device(method), Page::Privacy) => {
                self.site_form(site, method, epoch, w, cx)
            }
            (Destination::Account, Page::Account) => self.fill_account_site(site, w, cx),
            _ => cx.notify(),
        }
    }

    fn leave_servers(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.connect.abandon();
        let focus = if self.page == Page::Account {
            AccountPage
        } else {
            Privacy
        };
        self.keys[focus as usize].focus(w, cx);
        cx.notify();
    }

    fn edit_server(&mut self, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Step::Servers(list) = &mut self.connect.stage else {
            return;
        };
        if !matches!(list.page, PageState::List) {
            return;
        }
        let Some(sites) = list.sites() else { return };
        let value = if let Some(i) = index {
            let Some(site) = sites.get(i) else { return };
            site.clone()
        } else {
            if sites.len() >= LIMIT {
                return;
            }
            list.back
                .as_ref()
                .and_then(|(_, s)| protocol::origin(s))
                .filter(|s| !sites.contains(s))
                .unwrap_or_default()
        };
        let input = field("https://", false, value, w, cx);
        list.page = PageState::Edit(Draft {
            index,
            field: input.clone(),
        });
        list.notice = None;
        self.next_on_enter(&input, ReviewServer, w, cx);
        input.update(cx, |v, cx| v.focus(w, cx));
        cx.notify();
    }

    fn server_row(&mut self, i: usize, edit: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !self.server_window(w) {
            return;
        }
        if edit {
            return self.edit_server(Some(i), w, cx);
        }
        if !self.can_fill() {
            return;
        }
        let Step::Servers(list) = &mut self.connect.stage else {
            return;
        };
        if !matches!(list.page, PageState::List) {
            return;
        }
        list.dispatch(self.connect.epoch, guard::Foreground::read(w), |book| {
            Job::Choose(book, i)
        });
        self.keys[CancelDevice as usize].focus(w, cx);
        cx.notify();
    }

    pub(super) fn poll_servers(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.server_window(w) {
            return self.leave_servers(w, cx);
        }
        let can_fill = self.can_fill();
        let Step::Servers(list) = &mut self.connect.stage else {
            return;
        };
        let Storage::Waiting(request) = &list.storage else {
            return;
        };
        let Some(result) = request.poll() else { return };
        match result {
            Ok(Reply::Read(book)) => list.storage = Storage::Ready(book),
            Ok(Reply::Selected(site)) if can_fill => {
                let target = list
                    .back
                    .as_ref()
                    .map_or(Destination::Device(Method::Key), |(m, _)| *m);
                return self.return_to_origin(target, site, self.connect.epoch, w, cx);
            }
            Ok(Reply::Selected(_)) => return self.leave_servers(w, cx),
            Ok(Reply::Saved(book, note)) => {
                list.storage = Storage::Ready(book);
                list.notice = Some((note, false));
            }
            Err(issue) => list.problem(issue),
        }
        cx.notify();
    }

    pub(super) fn server_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        let epoch = guard::generation();
        if !self.server_window(w) || epoch != guard::generation() {
            self.leave_servers(w, cx);
            return;
        }
        if id == ServerList {
            let back = match &self.connect.stage {
                Step::Site {
                    address, method, ..
                } => Some((
                    Destination::Device(*method),
                    address.read(cx).value().to_string(),
                )),
                Step::Closed if self.page == Page::Account => Some((
                    Destination::Account,
                    self.take_account_site(cx).unwrap_or_default(),
                )),
                Step::Closed => None,
                Step::Servers(list) if matches!(list.storage, Storage::Failed(_)) => {
                    list.back.clone()
                }
                _ => return,
            };
            // Discard the old probe and its receipts before a possibly slow read.
            self.connect.stage = Step::Closed;
            self.connect.epoch = epoch;
            self.connect.stage = Step::Servers(Box::new(Manager {
                storage: Storage::start(Job::Open, epoch, guard::Foreground::read(w)),
                back,
                handles: std::array::from_fn(|_| {
                    std::array::from_fn(|_| cx.focus_handle().tab_stop(true))
                }),
                page: PageState::List,
                notice: None,
            }));
            self.watch_form(w, cx);
        } else if id == AddServer {
            return self.edit_server(None, w, cx);
        }
        let window = guard::Foreground::read(w);
        let Step::Servers(list) = &mut self.connect.stage else {
            return;
        };
        if let Storage::Waiting(request) = &list.storage
            && id != ServerList
        {
            if id != CancelDevice {
                return;
            }
            if request.operation.editing() {
                list.problem(request.cancel());
                cx.notify();
                return;
            }
        }
        let result = match id {
            ServerList => Ok(()),
            CancelDevice => {
                list.notice = None;
                match std::mem::replace(&mut list.page, PageState::List) {
                    PageState::List => {
                        let back = list.back.take();
                        self.connect.stage = Step::Closed;
                        if let Some((target, site)) = back
                            && self.can_fill()
                        {
                            return self.return_to_origin(target, site, epoch, w, cx);
                        }
                        self.keys[ServerList as usize].focus(w, cx);
                        cx.notify();
                        return;
                    }
                    PageState::Review(_, Some(draft)) => list.page = PageState::Edit(draft),
                    _ => (),
                }
                Ok(())
            }
            ReviewServer => {
                let PageState::Edit(draft) = &list.page else {
                    return;
                };
                let index = draft.index;
                let site = protocol::origin(&draft.field.read(cx).value());
                site.ok_or(Problem::Invalid)
                    .and_then(|s| list.review(Change::Save(index, s)))
            }
            RemoveServer => match list.page {
                PageState::Edit(Draft { index: Some(i), .. }) => list.review(Change::Remove(i)),
                PageState::List
                    if matches!(list.storage, Storage::Ready(_)) && list.sites().is_none() =>
                {
                    list.review(Change::ClearDamaged)
                }
                _ => return,
            },
            SaveServer | ConfirmServerRemoval => {
                let PageState::Review(change, _) = &list.page else {
                    return;
                };
                if (id == SaveServer) != matches!(change, Change::Save(..)) {
                    return;
                }
                let Storage::Ready(book) = &list.storage else {
                    return;
                };
                let empty_draft = match change {
                    Change::Save(Some(i), _) | Change::Remove(i) => list
                        .back
                        .as_ref()
                        .and_then(|(_, address)| protocol::origin(address))
                        .is_some_and(|site| {
                            book.sites().and_then(|sites| sites.get(*i)) == Some(&site)
                        }),
                    Change::ClearDamaged => true,
                    Change::Save(None, _) => false,
                };
                // A confirmed change can still complete after we stop waiting.
                // Never suggest the removed or superseded address on return.
                if empty_draft && let Some((_, address)) = &mut list.back {
                    address.clear();
                }
                let PageState::Review(change, _) =
                    std::mem::replace(&mut list.page, PageState::List)
                else {
                    return;
                };
                list.dispatch(epoch, window, |book| Job::Apply(book, change));
                Ok(())
            }
            _ => return,
        };
        if let Err(issue) = result {
            list.problem(issue);
        }
        if let PageState::Edit(draft) = &list.page {
            draft.field.update(cx, |v, cx| v.focus(w, cx));
        } else {
            self.keys[CancelDevice as usize].focus(w, cx);
        }
        cx.notify();
    }
}
