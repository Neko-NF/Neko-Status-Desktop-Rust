use super::*;

impl Desktop {
    pub(in crate::account_view::follows) fn manage_view(
        &self,
        mut panel: Div,
        stage: &Stage,
        feed: &Feed,
        wait: u64,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let button = |id, label| self.account_button(id, label, cx);
        let who = |target: &Target| {
            col()
                .w_full()
                .gap(dp(5.))
                .child(connection::destination(&target.name, p))
                .child(text(format!("UID {}", target.uid), 13., p.quiet))
        };
        let application = |app: &Application| {
            col()
                .w_full()
                .gap(dp(5.))
                .child(connection::destination(&app.name, p))
                .child(connection::destination(
                    app.key.strip_prefix("win32:").unwrap_or(&app.key),
                    p,
                ))
        };
        let title = match stage {
            Stage::Find { .. } => "查找用户",
            Stage::Waiting(_) => "正在查询…",
            Stage::Results(_) => "查找结果",
            Stage::Person(_) => "管理关注",
            Stage::Apps(_) | Stage::Rule(..) => "应用上线提醒",
            Stage::People(list) => list.title(),
            Stage::Confirm(change, _) | Stage::Safety { change, .. } => prompt(change).0,
        };
        panel = panel.child(
            row()
                .w_full()
                .gap(dp(10.))
                .flex_wrap()
                .justify_between()
                .child(bold(title, 18., p.text))
                .when(wait == 0, |e| {
                    e.child(button(RefreshFollows, "刷新关注列表"))
                }),
        );
        if feed.expires() && !feed.fresh() {
            return panel.child(text("这次查询已过期，请刷新后重新选择。", 14., p.quiet));
        }
        let pages = |count: usize| {
            let page = feed.page;
            let total = count.div_ceil(PER_PAGE);
            row()
                .gap(dp(8.))
                .flex_wrap()
                .when(page > 0, |e| e.child(button(PreviousFollows, "上一页")))
                .child(text(
                    format!("第 {} / {total} 页 · 共 {count} 项", page + 1),
                    14.,
                    p.quiet,
                ))
                .when(page + 1 < total, |e| e.child(button(NextFollows, "下一页")))
        };
        let line = || {
            col()
                .w_full()
                .gap(dp(8.))
                .pt(dp(12.))
                .border_t_1()
                .border_color(rgb(p.line))
        };
        let start = feed.page * PER_PAGE;
        match stage {
            Stage::Find {
                field,
                by_id,
                error,
            } => {
                let mode = |id, label: &'static str, selected| {
                    self.button(id, label, selected, cx)
                        .child(label)
                        .a11y_disabled(false)
                };
                let label = if *by_id { "UID" } else { "用户名" };
                panel
                    .child(
                        row()
                            .gap(dp(8.))
                            .child(mode(FindByName, "用户名", !by_id))
                            .child(mode(FindByUid, "UID", *by_id)),
                    )
                    .child(Input::new(field).aria_label(label))
                    .when_some(*error, |e, reason| e.child(text(reason, 14., p.danger)))
                    .child(self.submit_when_ready(SubmitUserSearch, "查找", wait, cx))
            }
            Stage::Waiting(_) => panel,
            Stage::People(list) => self.directory_view(panel, list, feed.page, wait, cx),
            Stage::Results(rows) => {
                panel = panel.child(row().child(button(FindUser, "重新查找")));
                if rows.is_empty() {
                    return panel.child(text("没有找到用户，请核对用户名或 UID。", 14., p.quiet));
                }
                if rows.len() > PER_PAGE {
                    panel = panel.child(pages(rows.len()));
                }
                for (i, user) in rows.iter().skip(start).take(PER_PAGE).enumerate() {
                    let action = if user.relation.is_some() {
                        "已关注 · 管理"
                    } else {
                        "关注"
                    };
                    panel = panel.child(
                        line().child(who(user)).child(
                            row()
                                .gap(dp(8.))
                                .flex_wrap()
                                .child(button(SLOTS[i], action))
                                .child(button(BLOCKS[i], "拉黑")),
                        ),
                    );
                }
                panel
            }
            Stage::Person(user) => panel.child(who(user)).child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .child(self.submit_when_ready(ShowFollowApps, "应用上线提醒", wait, cx))
                    .child(button(StopFollowing, "取消关注"))
                    .child(button(BlockPerson, "拉黑")),
            ),
            Stage::Apps(catalog) => {
                panel = panel.child(who(&catalog.owner));
                if catalog.apps.is_empty() {
                    return panel.child(text("对方还没有公开可设置提醒的应用。", 14., p.quiet));
                }
                if catalog.apps.len() > PER_PAGE {
                    panel = panel.child(pages(catalog.apps.len()));
                }
                for (i, app) in catalog.apps.iter().skip(start).take(PER_PAGE).enumerate() {
                    let (state, action) = match app.rule.as_ref() {
                        Some(rule) if rule.enabled => ("已启用", "管理提醒"),
                        Some(_) => ("已暂停", "管理提醒"),
                        None => ("未设置", "添加提醒"),
                    };
                    panel = panel.child(
                        line().child(application(app)).child(
                            row()
                                .gap(dp(12.))
                                .flex_wrap()
                                .child(text(state, 14., p.quiet))
                                .child(button(SLOTS[i], action)),
                        ),
                    );
                }
                panel
            }
            Stage::Rule(user, app) => {
                let enabled = app.rule.as_ref().is_some_and(|r| r.enabled);
                panel.child(who(user)).child(application(app)).child(
                    row()
                        .gap(dp(8.))
                        .flex_wrap()
                        .child(button(
                            ToggleAppReminder,
                            if enabled {
                                "暂停提醒"
                            } else {
                                "恢复提醒"
                            },
                        ))
                        .child(button(RemoveAppReminder, "移除提醒")),
                )
            }
            Stage::Confirm(change, since) | Stage::Safety { change, since, .. } => {
                let (_, action, effect) = prompt(change);
                panel = panel.child(who(change.target()));
                if let Change::Rule(_, app, _) = change {
                    panel = panel.child(application(app));
                }
                panel
                    .child(text(effect, 14., p.text))
                    .child(text(format!("当前账号 UID {}", feed.uid), 13., p.quiet))
                    .child(connection::destination(&self.user.site, p))
                    .child(
                        row()
                            .gap(dp(10.))
                            .flex_wrap()
                            .child(button(CancelFollowChange, "取消"))
                            .when_else(
                                since.elapsed() >= CONFIRM_DELAY,
                                |e| {
                                    e.child(self.submit_when_ready(
                                        SaveFollowChange,
                                        action,
                                        wait,
                                        cx,
                                    ))
                                },
                                |e| {
                                    e.child(
                                        text(action, 14., p.quiet).px(dp(10.)).a11y_disabled(true),
                                    )
                                },
                            ),
                    )
            }
        }
    }
}

fn prompt(change: &Change) -> (&'static str, &'static str, &'static str) {
    match change {
        Change::Block(_, _) => (
            "拉黑这位用户？",
            "确认拉黑",
            "双方会取消关注，相关应用上线提醒也会移除。解除拉黑不会自动恢复。",
        ),
        Change::Unblock(_) => (
            "解除拉黑？",
            "解除拉黑",
            "解除后不会自动恢复关注和应用上线提醒。能否重新关注还取决于对方的设置。",
        ),
        Change::Follow(_) => (
            "关注这位用户？",
            "确认关注",
            "关注后，对方可以在关注者列表中看到你。",
        ),
        Change::Unfollow(_) => (
            "取消关注这位用户？",
            "取消关注",
            "此用户的应用上线提醒也会一并移除。",
        ),
        Change::Rule(_, _, RuleChange::Add) => (
            "添加应用上线提醒？",
            "添加提醒",
            "已接收提醒的设备可能在这个应用上线时收到通知。",
        ),
        Change::Rule(_, _, RuleChange::Pause) => (
            "暂停应用上线提醒？",
            "暂停提醒",
            "这个账号会保留提醒设置，恢复前不再接收此应用的新提醒。",
        ),
        Change::Rule(_, _, RuleChange::Resume) => (
            "恢复应用上线提醒？",
            "恢复提醒",
            "此账号接收提醒的设备将重新收到这个应用的上线提醒。",
        ),
        Change::Rule(_, _, RuleChange::Remove) => (
            "移除应用上线提醒？",
            "移除提醒",
            "此账号将不再接收这个应用的新提醒，你仍会关注这位用户。",
        ),
    }
}
