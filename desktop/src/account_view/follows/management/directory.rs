use super::*;
use zeroize::Zeroizing;

pub(super) const BLOCKS: [Intent; PER_PAGE] =
    [BlockSlot1, BlockSlot2, BlockSlot3, BlockSlot4, BlockSlot5];

pub(in crate::account_view::follows) struct Directory {
    group: People,
    users: Vec<Target>,
    visible: Vec<usize>,
    filter: Entity<InputState>,
}

impl Directory {
    pub(super) fn new(
        group: People,
        users: Vec<Target>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        let filter = connection::field("按用户名或 UID 筛选", false, String::new(), w, cx);
        cx.subscribe_in(&filter, w, |s, input, event: &InputEvent, _, cx| {
            if !matches!(event, InputEvent::Change) || s.user.waiting {
                return;
            }
            let Some(feed) = &mut s.user.follows else {
                return;
            };
            let Contents::Manage(Stage::People(list)) = &mut feed.contents else {
                return;
            };
            if &list.filter != input {
                return;
            }
            let query = Zeroizing::new(input.read(cx).value().trim().to_lowercase());
            list.visible.clear();
            if query.encode_utf16().count() <= 128 {
                for (i, user) in list.users.iter().enumerate() {
                    if query.is_empty()
                        || query.as_str() == user.uid.to_string()
                        || Zeroizing::new(user.name.to_lowercase()).contains(query.as_str())
                    {
                        list.visible.push(i);
                    }
                }
            }
            feed.page = 0;
            cx.notify();
        })
        .detach();
        Self {
            group,
            visible: (0..users.len()).collect(),
            users,
            filter,
        }
    }

    pub(super) fn title(&self) -> &'static str {
        match self.group {
            People::Followers => "关注我的人",
            People::Blocked => "黑名单",
        }
    }

    pub(super) fn len(&self) -> usize {
        self.visible.len()
    }

    fn get(&self, index: usize) -> Option<&Target> {
        self.users.get(*self.visible.get(index)?)
    }
}

impl Feed {
    pub(super) fn directory_request(&self, id: Intent) -> Option<Request> {
        match id {
            ListFollowers => Some(Request::People(People::Followers)),
            ListBlocked => Some(Request::People(People::Blocked)),
            _ => {
                let Contents::Manage(Stage::People(list)) = &self.contents else {
                    return None;
                };
                if id == RefreshPeople {
                    return Some(Request::People(list.group));
                }
                if list.group != People::Followers {
                    return None;
                }
                let slot = SLOTS.iter().position(|item| *item == id)?;
                let user = list.get(self.page * PER_PAGE + slot)?;
                Some(Request::Lookup(Query::Uid(user.uid)))
            }
        }
    }

    pub(super) fn safety_change(&self, id: Intent) -> Option<Change> {
        let Contents::Manage(stage) = &self.contents else {
            return None;
        };
        if let Stage::Person(target) = stage
            && id == BlockPerson
        {
            return Some(Change::Block(target.clone(), Source::Following));
        }
        let slot = BLOCKS.iter().position(|item| *item == id)?;
        let index = self.page * PER_PAGE + slot;
        match stage {
            Stage::Results(users) => Some(Change::Block(users.get(index)?.clone(), Source::Search)),
            Stage::People(list) => {
                let target = list.get(index)?.clone();
                Some(match list.group {
                    People::Followers => Change::Block(target, Source::Follower),
                    People::Blocked => Change::Unblock(target),
                })
            }
            _ => None,
        }
    }
}

impl Desktop {
    pub(super) fn directory_view(
        &self,
        mut panel: Div,
        list: &Directory,
        page: usize,
        wait: u64,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let button = |id, label| self.account_button(id, label, cx);
        let followers = list.group == People::Followers;
        panel = panel.child(
            row()
                .w_full()
                .gap(dp(8.))
                .flex_wrap()
                .child(self.submit_when_ready(RefreshPeople, "刷新", wait, cx))
                .when(wait == 0, |e| {
                    if followers {
                        e.child(button(ListBlocked, "黑名单"))
                    } else {
                        e.child(button(ListFollowers, "关注我的人"))
                    }
                }),
        );
        if list.users.is_empty() {
            let empty = if followers {
                "还没有人关注你。"
            } else {
                "黑名单为空。"
            };
            return panel.child(text(empty, 14., p.quiet));
        }
        panel = panel.child(Input::new(&list.filter).aria_label("按用户名或 UID 筛选"));
        if list.len() == 0 {
            return panel.child(text("当前列表里没有匹配的用户。", 14., p.quiet));
        }
        let pages = list.len().div_ceil(PER_PAGE);
        if pages > 1 {
            panel = panel.child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .when(page > 0, |e| e.child(button(PreviousFollows, "上一页")))
                    .child(text(
                        format!("第 {} / {pages} 页 · 共 {} 人", page + 1, list.len()),
                        14.,
                        p.quiet,
                    ))
                    .when(page + 1 < pages, |e| e.child(button(NextFollows, "下一页"))),
            );
        }
        for slot in 0..PER_PAGE {
            let Some(target) = list.get(page * PER_PAGE + slot) else {
                break;
            };
            panel = panel.child(
                col()
                    .w_full()
                    .gap(dp(6.))
                    .pt(dp(12.))
                    .border_t_1()
                    .border_color(rgb(p.line))
                    .child(connection::destination(&target.name, p))
                    .child(text(format!("UID {}", target.uid), 13., p.quiet))
                    .child(
                        row()
                            .gap(dp(8.))
                            .flex_wrap()
                            .when(followers && wait == 0, |e| {
                                e.child(button(SLOTS[slot], "查找此用户"))
                            })
                            .child(button(
                                BLOCKS[slot],
                                if followers { "拉黑" } else { "解除拉黑" },
                            )),
                    ),
            );
        }
        panel
    }
}
