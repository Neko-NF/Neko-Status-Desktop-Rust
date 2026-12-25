use super::*;

impl Desktop {
    pub(crate) fn saved_servers(&self, panel: Div, cx: &Context<Self>) -> Div {
        match &self.connect.stage {
            Step::Servers(list) => self.server_panel(panel, list, cx),
            _ => panel,
        }
    }

    pub(in crate::connection) fn server_panel(
        &self,
        panel: Div,
        list: &Manager,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let button = |id, label| {
            self.button(id, label, false, cx)
                .when(matches!(id, RemoveServer | ConfirmServerRemoval), |e| {
                    e.text_color(rgb(p.danger))
                })
                .when(id == ConfirmServerRemoval, |e| {
                    e.border_color(rgb(p.danger))
                })
                .when(id == AddServer, |e| e.text_color(rgb(p.accent)))
                .child(label)
                .a11y_disabled(false)
        };
        let actions = || row().gap(dp(8.)).flex_wrap();
        let note = |label: &'static str| text(label, 13., p.quiet);
        let title = match &list.page {
            PageState::List => "常用服务器",
            PageState::Edit(draft) if draft.index.is_some() => "编辑地址",
            PageState::Edit(_) => "添加常用服务器",
            PageState::Review(Change::Save(None, _), _) => "保存这个地址？",
            PageState::Review(Change::Save(Some(_), _), _) => "更改这个地址？",
            PageState::Review(Change::Remove(_), _) => "从常用服务器移除？",
            PageState::Review(Change::ClearDamaged, _) => "清除损坏的列表？",
        };
        let mut heading = row()
            .flex_wrap()
            .justify_between()
            .gap(dp(6.))
            .child(bold(title, 18., p.text));
        if matches!(list.page, PageState::List) {
            let done = if matches!(list.storage, Storage::Failed(_)) {
                "返回"
            } else {
                "完成"
            };
            let mut controls = actions().child(button(CancelDevice, done));
            match &list.storage {
                Storage::Waiting(request) => {
                    let cancel = if request.operation.editing() {
                        "停止等待"
                    } else {
                        "取消"
                    };
                    return panel
                        .child(heading)
                        .child(text(request.operation.title(), 14., p.text))
                        .when(request.operation.editing(), |e| {
                            e.child(note("停止等待不会撤回已提交的更改。"))
                        })
                        .child(actions().child(button(CancelDevice, cancel)));
                }
                Storage::Failed(issue) => {
                    return panel
                        .child(heading)
                        .child(text(message(issue), 14., p.warning))
                        .child(controls.child(button(ServerList, "重新读取")));
                }
                Storage::Ready(book) if book.sites().is_none() => {
                    return panel
                        .child(heading)
                        .child(text(
                            "常用服务器列表已损坏，清除后可以重新添加。",
                            14.,
                            p.warning,
                        ))
                        .child(controls.child(button(RemoveServer, "清除列表")));
                }
                _ => (),
            }
            if list.sites().is_some_and(|sites| sites.len() < LIMIT) {
                controls = controls.child(button(AddServer, "添加地址"));
            }
            heading = heading.child(controls);
        }
        let mut panel = panel.child(heading);
        if let Some((message, warning)) = list.notice {
            panel = panel.child(text(
                message,
                14.,
                if warning { p.danger } else { p.success },
            ));
        }
        let sites = list.sites().unwrap_or_default();
        match &list.page {
            PageState::List => {
                let fill = self.can_fill();
                if sites.is_empty() {
                    panel = panel.child(note("还没有常用服务器。添加后，登录或配对时都可以选择。"));
                } else if !fill {
                    panel = panel.child(note("修改地址不影响当前配对或登录。"));
                }
                if sites.len() == LIMIT {
                    panel = panel.child(note("已保存 8 个地址。移除一个后可以继续添加。"));
                }
                for (i, site) in sites.iter().enumerate() {
                    let control = |edit: bool| {
                        let label = if edit { "编辑" } else { "填入地址" };
                        row()
                            .id(("server-choice", i * 2 + usize::from(edit)))
                            .track_focus(&list.handles[i][usize::from(edit)])
                            .role(Role::Button)
                            .aria_label(format!("{label} {site}"))
                            .h(dp(36.))
                            .flex_none()
                            .px(dp(10.))
                            .rounded(dp(8.))
                            .cursor_pointer()
                            .hover(move |e| e.bg(rgb(p.selected)))
                            .focus_visible(move |e| e.border_2().border_color(rgb(p.focus)))
                            .child(text(label, 14., if edit { p.text } else { p.accent }))
                            .on_click(cx.listener(move |s, e, w, cx| {
                                s.clicks.protect(e);
                                s.server_row(i, edit, w, cx);
                            }))
                            .a11y_disabled(false)
                    };
                    panel = panel.child(div().h(px(1.)).bg(rgb(p.line))).child(
                        col().gap(dp(5.)).child(destination(site, p)).child(
                            actions()
                                .when(fill, |e| e.child(control(false)))
                                .child(control(true)),
                        ),
                    );
                }
                panel
            }
            PageState::Edit(draft) => panel
                .child(note("仅保存在本机，不会连接服务器。"))
                .child(bold("服务器地址", 14., p.text))
                .child(Input::new(&draft.field).aria_label("服务器地址"))
                .child(
                    actions()
                        .child(button(CancelDevice, "取消"))
                        .child(button(ReviewServer, "下一步"))
                        .when(draft.index.is_some(), |e| {
                            e.child(button(RemoveServer, "移除地址"))
                        }),
                ),
            PageState::Review(change, draft) => {
                let back = if draft.is_some() {
                    "返回编辑"
                } else {
                    "返回列表"
                };
                let (id, action) = match change {
                    Change::Save(index, site) => {
                        if let Some(i) = index {
                            panel = panel
                                .child(note("原地址"))
                                .child(destination(&sites[*i], p))
                                .child(note("新地址"));
                        }
                        panel = panel
                            .child(destination(site, p))
                            .child(note("只记住这个地址，不保存账号或设备密钥。"));
                        (SaveServer, "保存地址")
                    }
                    Change::Remove(i) => {
                        panel = panel
                            .child(destination(&sites[*i], p))
                            .child(note("配对和账号不受影响。"));
                        (ConfirmServerRemoval, "确认移除")
                    }
                    Change::ClearDamaged => {
                        panel =
                            panel.child(note("本机保存的常用地址都将移除。配对和账号不受影响。"));
                        (ConfirmServerRemoval, "确认清除")
                    }
                };
                panel.child(
                    actions()
                        .child(button(CancelDevice, back))
                        .child(button(id, action)),
                )
            }
        }
    }
}
