//! Choosing a saved address only fills a new server field, before secret
//! entry. Editing this list never retargets a device or a signed-in account.
mod view;
use super::*;
use crate::vault::servers::{Book, Change, LIMIT, Problem};

#[derive(Clone, Copy)]
enum Destination {
    Device(Method),
    Account,
}

pub(super) struct Manager {
    book: Result<Book, Problem>,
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

    fn sites(&self) -> Option<&[String]> {
        self.book.as_ref().ok()?.sites()
    }

    fn review(&mut self, change: Change) -> Result<(), Problem> {
        let Ok(book) = &self.book else {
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
        if matches!(
            issue,
            Problem::Changed | Problem::Unavailable | Problem::Unconfirmed
        ) {
            if let Some((_, address)) = &mut self.back {
                address.clear();
            }
            self.book = Err(issue);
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
        let Ok(book) = &list.book else { return };
        let target = list
            .back
            .as_ref()
            .map_or(Destination::Device(Method::Key), |(m, _)| *m);
        let epoch = self.connect.epoch;
        match book.choose(i) {
            Err(issue) => {
                list.problem(issue);
                self.keys[CancelDevice as usize].focus(w, cx);
            }
            Ok(site) if self.server_window(w) => {
                return self.return_to_origin(target, site, epoch, w, cx);
            }
            Ok(_) => self.connect.abandon(),
        }
        cx.notify();
    }

    pub(super) fn server_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.server_window(w) {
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
                    self.account_site(cx).unwrap_or_default(),
                )),
                Step::Closed => None,
                Step::Servers(list) if list.book.is_err() => list.back.clone(),
                _ => return,
            };
            let epoch = guard::generation();
            // Discard the old probe and its receipts before a possibly slow read.
            self.connect.stage = Step::Closed;
            let book = Book::open();
            if !self.server_window(w) || epoch != guard::generation() {
                self.leave_servers(w, cx);
                return;
            }
            self.connect.epoch = epoch;
            self.connect.stage = Step::Servers(Box::new(Manager {
                book,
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
        let epoch = self.connect.epoch;
        let window = guard::Foreground::read(w);
        let Step::Servers(list) = &mut self.connect.stage else {
            return;
        };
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
                PageState::List if list.book.is_ok() && list.sites().is_none() => {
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
                let Ok(book) = &mut list.book else { return };
                let valid =
                    || epoch == guard::generation() && guard::monitor_ready() && window.valid();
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
                let result = book.apply(change, valid);
                if !valid() {
                    self.leave_servers(w, cx);
                    return;
                }
                if result.is_ok() {
                    // Do not silently substitute a changed destination or
                    // leave a removed suggestion in the returning form.
                    if empty_draft && let Some((_, address)) = &mut list.back {
                        address.clear();
                    }
                    let note = match change {
                        Change::Save(_, _) => "地址已保存。",
                        Change::Remove(_) => "已从常用服务器移除。",
                        Change::ClearDamaged => "已清除损坏的列表。",
                    };
                    list.notice = Some((note, false));
                    list.page = PageState::List;
                }
                result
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
