use super::*;
mod management;
use crate::protocol::{
    Error,
    account::follows::{Activity, Follow, Listing, Problem},
};
use management::{SLOTS, Stage};
use std::{sync::mpsc, time::SystemTime};

const PER_PAGE: usize = 5;
// S considers presence stale after 30 seconds. Never poll in the background.
const FRESH: Duration = Duration::from_secs(30);

enum Contents {
    Reading(mpsc::Receiver<Listing>),
    Loaded(Vec<Follow>),
    Manage(Stage),
    Failed(Problem),
    Stale,
}

pub(super) struct Feed {
    pub(super) revision: u64,
    uid: i32,
    page: usize,
    start: Instant,
    wall: SystemTime,
    contents: Contents,
    notice: Option<&'static str>,
}

impl Feed {
    fn belongs(&self, who: &account::Identity<'_>, site: &str) -> bool {
        self.revision == who.revision
            && self.uid == who.uid
            && who.site == site
            && who.expires.is_some_and(|at| at > account::now())
    }

    fn fresh(&self) -> bool {
        self.start.elapsed() < FRESH && self.wall.elapsed().is_ok_and(|age| age < FRESH)
    }

    pub(super) fn scroll_step(&self) -> usize {
        match self.contents {
            Contents::Reading(_) => 20,
            Contents::Manage(ref stage) => stage.scroll_step(self.page),
            Contents::Stale | Contents::Failed(_) => 21,
            Contents::Loaded(_) => 22 + self.page,
        }
    }

    fn finish(&mut self, w: &mut Window, cx: &mut Context<Desktop>) -> bool {
        if let Contents::Manage(Stage::Waiting(rx)) = &self.contents {
            let Ok(result) = rx.try_recv() else {
                return false;
            };
            self.accept(result, w, cx);
            return true;
        }
        let Contents::Reading(rx) = &self.contents else {
            return false;
        };
        let Ok(result) = rx.try_recv() else {
            return false;
        };
        self.contents = match result {
            Ok(rows) if self.fresh() => {
                self.page = self.page.min(rows.len().saturating_sub(1) / PER_PAGE);
                Contents::Loaded(rows)
            }
            Ok(_) => Contents::Stale,
            Err(issue) => Contents::Failed(issue),
        };
        true
    }
}

impl Panel {
    pub(crate) fn follows_open(&self) -> bool {
        self.follows.is_some()
    }
}

impl Desktop {
    pub(super) fn follow_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.account_preview()
            || self.user.confirm.is_some()
            || self.user.editor.is_some()
            || self.user.avatar.is_some()
            || !guard::Foreground::read(w).valid()
        {
            return;
        }
        let host = self.host.borrow();
        let Status::Known(who) = host.account.status() else {
            return;
        };
        if who.site != self.user.site || who.expires.is_none_or(|at| at <= account::now()) {
            return;
        }
        let mut page = 0;
        if let Some(feed) = &mut self.user.follows {
            if !feed.belongs(&who, &self.user.site) {
                return;
            }
            if id != RefreshFollows
                && (matches!(feed.contents, Contents::Manage(_))
                    || !matches!(id, PreviousFollows | NextFollows))
            {
                let limited = Operation::Follows.seconds(who.site) > 0;
                drop(host);
                return self.manage_follow(id, limited, w, cx);
            }
            if matches!(id, PreviousFollows | NextFollows)
                && let Contents::Loaded(rows) = &feed.contents
                && feed.fresh()
            {
                let last = rows.len().saturating_sub(1) / PER_PAGE;
                let focus = if id == PreviousFollows {
                    feed.page = feed.page.saturating_sub(1);
                    if feed.page == 0 {
                        NextFollows
                    } else {
                        PreviousFollows
                    }
                } else {
                    feed.page = last.min(feed.page + 1);
                    if feed.page == last {
                        PreviousFollows
                    } else {
                        NextFollows
                    }
                };
                self.keys[focus as usize].focus(w, cx);
                cx.notify();
                return;
            }
            if id != RefreshFollows {
                return;
            }
            page = feed.page;
        } else if id != OpenFollows {
            return;
        }
        let limited = Operation::Follows.seconds(who.site);
        let (tx, rx) = mpsc::channel();
        self.user.follows = Some(Feed {
            revision: who.revision,
            uid: who.uid,
            page,
            start: Instant::now(),
            wall: SystemTime::now(),
            notice: None,
            contents: if limited > 0 {
                Contents::Failed(Problem::Transport(Error::Limited(limited)))
            } else {
                Contents::Reading(rx)
            },
        });
        drop(host);
        if limited > 0 {
            self.keys[Back as usize].focus(w, cx);
            cx.notify();
        } else {
            self.run_account(Action::Follows(tx), w, cx);
        }
    }

    pub(super) fn finish_follows(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(feed) = &mut self.user.follows else {
            return false;
        };
        let host = self.host.borrow();
        if let Status::Known(who) = host.account.status()
            && feed.belongs(&who, &self.user.site)
            && feed.finish(w, cx)
        {
            self.user.waiting = false;
            if let Some(target) = host.account.alert_target()
                && let Contents::Loaded(rows) = &mut feed.contents
                && let Some(index) = rows.iter().position(|r| {
                    r.uid == target
                        && matches!(&r.activity, Activity::Watching(apps) if !apps.is_empty())
                })
                && feed.page == 0
            {
                rows[..=index].rotate_right(1);
            }
            let focus = if Operation::Follows.seconds(who.site) == 0 {
                RefreshFollows
            } else {
                Back
            };
            self.keys[focus as usize].focus(w, cx);
            cx.notify();
            return true;
        }
        self.user.follows = None;
        false
    }

    pub(super) fn expire_follows(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(feed) = &mut self.user.follows else {
            return;
        };
        let current = matches!(self.host.borrow().account.status(),
            Status::Known(who) if feed.belongs(&who, &self.user.site));
        if !current {
            self.user.follows = None;
            self.after_account(w, cx);
        } else if feed.expires() && !feed.fresh() {
            feed.contents = Contents::Stale;
            feed.notice = None;
            if !self.keys[Back as usize].is_focused(w) {
                self.keys[RefreshFollows as usize].focus(w, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn follow_list(
        &self,
        mut panel: Div,
        who: account::Identity<'_>,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let Some(feed) = self
            .user
            .follows
            .as_ref()
            .filter(|f| f.belongs(&who, &self.user.site))
        else {
            return panel.child(text("登录状态已变化，请返回账号页。", 14., p.quiet));
        };
        let wait = Operation::Follows.seconds(who.site);
        if let Some(notice) = feed.notice {
            panel = panel.child(text(notice, 14., p.success));
        }
        if let Contents::Manage(stage) = &feed.contents {
            return self.manage_view(panel, stage, feed, wait, cx);
        }
        panel = panel.child(
            row()
                .w_full()
                .gap(dp(10.))
                .flex_wrap()
                .justify_between()
                .child(bold("我关注的用户", 18., p.text))
                .child(self.account_button(FindUser, "查找用户", cx))
                .child(self.submit_when_ready(RefreshFollows, "刷新动态", wait, cx)),
        );
        panel = self.alert_controls(panel, true, cx);
        if wait == 0 {
            panel = panel.child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .child(self.account_button(ListFollowers, "关注我的人", cx))
                    .child(self.account_button(ListBlocked, "黑名单", cx)),
            );
        }
        let rows = match &feed.contents {
            Contents::Loaded(rows) if feed.fresh() => rows,
            Contents::Reading(_) => return panel.child(text("正在加载关注动态…", 14., p.quiet)),
            Contents::Failed(issue) => return panel.child(text(message(*issue), 14., p.danger)),
            _ => return panel.child(text("动态已过期，请刷新。", 14., p.quiet)),
        };
        if rows.is_empty() {
            return panel.child(text("还没有关注任何用户。", 14., p.quiet));
        }
        let pages = rows.len().div_ceil(PER_PAGE);
        let page = feed.page;
        if pages > 1 {
            panel = panel.child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .when(page > 0, |e| {
                        e.child(self.account_button(PreviousFollows, "上一页", cx))
                    })
                    .child(text(
                        format!("第 {} / {pages} 页 · 共 {} 人", page + 1, rows.len()),
                        14.,
                        p.quiet,
                    ))
                    .when(page + 1 < pages, |e| {
                        e.child(self.account_button(NextFollows, "下一页", cx))
                    }),
            );
        }
        for (index, user) in rows.iter().skip(page * PER_PAGE).take(PER_PAGE).enumerate() {
            let mut item = col()
                .w_full()
                .gap(dp(5.))
                .pt(dp(12.))
                .border_t_1()
                .border_color(rgb(p.line))
                .child(connection::destination(&user.name, p))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .flex_wrap()
                        .gap(dp(6.))
                        .child(text(format!("UID {}", user.uid), 13., p.quiet))
                        .when_else(
                            user.relation.is_some(),
                            |e| e.child(self.account_button(SLOTS[index], "管理", cx)),
                            |e| e.child(text("缺少关注记录，请刷新。", 13., p.quiet)),
                        ),
                );
            let label = match &user.activity {
                Activity::Private => "对方未向你开放应用状态",
                Activity::NoRules => "未设置应用上线提醒",
                Activity::Muted => "应用上线提醒已暂停",
                Activity::Watching(apps) if apps.is_empty() => "暂无关注的应用在线",
                Activity::Watching(apps) => {
                    item = item.child(text("刷新时在线", 14., p.success));
                    for app in apps {
                        item = item.child(connection::destination(app, p));
                    }
                    panel = panel.child(item);
                    continue;
                }
            };
            panel = panel.child(item.child(text(label, 14., p.quiet)));
        }
        panel
    }
}

fn message(issue: Problem) -> &'static str {
    match issue {
        Problem::Forbidden => "无权查看或修改。请刷新关注动态，核对账号和对方的公开范围。",
        Problem::Changed => "用户、关注关系或应用状态已变化，请刷新后重新选择。",
        Problem::Conflict => "服务器未接受本次更改，请刷新列表后再试。",
        Problem::Missing => "没有找到这条记录，请刷新关注动态。",
        Problem::Unconfirmed => {
            "更改结果未确认，请重新查看相关关注、提醒或黑名单，再决定是否重试。"
        }
        Problem::UnconfirmedExpired => "登录已过期，请继续登录后重新查看更改结果。",
        Problem::Disabled => "这台服务器尚未启用关注动态。",
        Problem::Unsupported => "这台服务器暂不支持关注动态。",
        Problem::TooLarge => "关注列表过大，暂时无法显示。",
        Problem::Expired => "登录已过期，请返回账号页继续登录。",
        Problem::Transport(Error::Limited(_)) => "刷新太频繁，请稍后再试。",
        Problem::Transport(Error::Unavailable(_)) => "服务器暂时不可用，请稍后刷新。",
        Problem::Transport(Error::Network) => "无法连接到服务器，请检查网络后刷新。",
        _ => "未能读取关注动态，请稍后刷新。",
    }
}
