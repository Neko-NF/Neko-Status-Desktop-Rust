use super::*;
use crate::protocol::account::{Edit, EditError, Profile};

impl Panel {
    pub(super) fn edits_profile(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|e| e.mode == Mode::Profile)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Merge {
    Server,
    Draft,
    Choose,
}

fn merge_field(initial: &str, draft: &str, latest: &str) -> Merge {
    if initial == latest || draft == latest {
        Merge::Draft
    } else if initial == draft {
        Merge::Server
    } else {
        Merge::Choose
    }
}

fn value(profile: &Profile, index: usize) -> &str {
    if index == 0 {
        &profile.username
    } else {
        profile.email.as_deref().unwrap_or_default()
    }
}

impl Editor {
    pub(super) fn conflict(&self) -> Option<usize> {
        self.conflicts.iter().position(|pending| *pending)
    }

    fn focus_field(&self, index: usize, w: &mut Window, cx: &mut Context<Desktop>) {
        self.inputs[index]
            .1
            .update(cx, |input, cx| input.focus(w, cx));
    }

    fn reconcile(&mut self, current: &Profile, w: &mut Window, cx: &mut Context<Desktop>) {
        let Some(before) = &self.baseline else { return };
        for i in 0..2 {
            let latest = value(current, i);
            match merge_field(value(before, i), &self.get(i, cx), latest) {
                Merge::Server => self.inputs[i].1.update(cx, |field, cx| {
                    field.set_value(latest.to_owned(), w, cx);
                }),
                Merge::Draft => {}
                Merge::Choose => self.conflicts[i] = true,
            }
        }
        self.baseline = Some(current.clone());
    }

    fn changes(&mut self, w: &mut Window, cx: &mut Context<Desktop>) -> Option<Edit> {
        let before = self.baseline.as_ref()?;
        let error = match Edit::new(before, self.get(0, cx), self.get(1, cx)) {
            Ok(change) => return Some(change),
            Err(EditError::Username) => (0, "用户名需 2–32 个字符，可用中文、英文、数字和下划线。"),
            Err(EditError::Email) => (1, "请输入有效的电子邮箱，最多 191 个字符。"),
            Err(EditError::Unchanged) => (0, "个人信息没有变化。"),
            Err(EditError::Incomplete) => (1, "未能读取邮箱，请先刷新个人信息。"),
        };
        self.error = Some(error);
        self.focus_field(error.0, w, cx);
        None
    }
}

impl Desktop {
    pub(super) fn resume_profile(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut host = self.host.borrow_mut();
        let Some(editor) = &mut self.user.editor else {
            return false;
        };
        let current = match host.account.status() {
            Status::Known(who)
                if who.site == self.user.site
                    && editor.baseline.as_ref().is_some_and(|p| p.id == who.uid) =>
            {
                who.profile
            }
            _ => {
                self.user.editor = None;
                return false;
            }
        };
        self.user.warning = None;
        if host.account.message == Some(Message::ProfileSaved) {
            self.user.editor = None;
            self.keys[EditProfile as usize].focus(w, cx);
            return true;
        }
        if let Some(profile) = current.filter(|p| p.email_known) {
            editor.reconcile(profile, w, cx);
        }
        if editor.conflict().is_some() {
            if matches!(host.account.message, Some(Message::Done(_))) {
                host.account.message = None;
            }
            editor.error = None;
            self.keys[UseServerValue as usize].focus(w, cx);
            return true;
        }
        let field = if let Some(Message::ProfileField(index, why)) = host.account.message {
            host.account.message = None;
            editor.error = Some((index, why));
            index
        } else {
            0
        };
        editor.focus_field(field, w, cx);
        true
    }

    pub(super) fn profile_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        let mut host = self.host.borrow_mut();
        let Status::Known(who) = host.account.status() else {
            return;
        };
        let active = who.expires.is_some_and(|at| at > account::now());
        let current = who.profile.filter(|p| p.email_known);
        if who.site != self.user.site {
            return;
        }
        if id == EditProfile && self.user.editor.is_none() && self.user.confirm.is_none() && active
        {
            let Some(profile) = current else { return };
            self.user.editor = Some(Editor::new(
                Mode::Profile,
                profile.username.clone(),
                Some(profile),
                w,
                cx,
            ));
            self.user.warning = None;
            host.account.message = None;
            return;
        }
        let Some(editor) = &mut self.user.editor else {
            return;
        };
        if editor.baseline.as_ref().is_none_or(|p| p.id != who.uid) {
            self.user.editor = None;
            self.user.confirm = None;
            return;
        }
        if id == CancelAccount {
            self.user.warning = None;
            if self.user.confirm.take().is_some() {
                editor.focus_field(1, w, cx);
            } else {
                self.user.editor = None;
                self.keys[AccountPage as usize].focus(w, cx);
            }
            return;
        }
        if let Some(index) = editor.conflict() {
            match id {
                UseServerValue => {
                    let Some(before) = editor.baseline.as_ref() else {
                        return;
                    };
                    let latest = value(before, index).to_owned();
                    editor.inputs[index]
                        .1
                        .update(cx, |field, cx| field.set_value(latest, w, cx));
                }
                KeepDraftValue => {}
                _ => return,
            }
            editor.conflicts[index] = false;
            if editor.conflict().is_some() {
                self.keys[UseServerValue as usize].focus(w, cx);
            } else {
                editor.focus_field(index, w, cx);
            }
            return;
        }
        let (choice, confirmed) = match self.user.confirm {
            Some((action, at))
                if id == ConfirmAccount && at.elapsed() >= Duration::from_millis(600) =>
            {
                (action, true)
            }
            None if id != ConfirmAccount => (id, false),
            _ => return,
        };
        let action = match choice {
            RenewLogin if !active && !who.check_password && who.renewal_until > account::now() => {
                confirmed.then_some(Action::Refresh)
            }
            RefreshProfile if active && current.is_none() => Some(Action::Profile),
            SubmitAccount if active && current.is_some() && editor.seconds(who.site) == 0 => {
                let Some(change) = editor.changes(w, cx) else {
                    self.user.confirm = None;
                    return;
                };
                if change.clears_email() && !confirmed {
                    None
                } else {
                    Some(Action::EditProfile {
                        site: who.site.to_owned(),
                        change,
                    })
                }
            }
            _ => return,
        };
        drop(host);
        if let Some(action) = action {
            self.run_account(action, w, cx);
        } else {
            self.user.confirm = Some((choice, Instant::now()));
            self.keys[CancelAccount as usize].focus(w, cx);
        }
    }
}

impl Desktop {
    pub(super) fn profile_form(
        &self,
        mut panel: Div,
        editor: &Editor,
        entry: impl Fn(usize) -> Div,
        cx: &Context<Self>,
    ) -> Div {
        let host = self.host.borrow();
        let Status::Known(who) = host.account.status() else {
            return panel;
        };
        let Some(before) = editor
            .baseline
            .as_ref()
            .filter(|v| v.id == who.uid && who.site == self.user.site)
        else {
            return panel;
        };
        let p = self.ink;
        let button = |id, label| self.account_button(id, label, cx);
        let info = |label, value: &str| {
            row()
                .gap(px(8.))
                .w_full()
                .child(text(label, 14., p.quiet).w(px(56.)).flex_none())
                .child(col().flex_1().child(connection::destination(value, p)))
        };
        if let Some(index) = editor.conflict() {
            let draft = editor.get(index, cx);
            let latest = value(before, index);
            return panel
                .child(bold(
                    if index == 0 {
                        "用户名已在别处修改"
                    } else {
                        "电子邮箱已在别处修改"
                    },
                    19.,
                    p.text,
                ))
                .child(info(
                    "账号",
                    &format!("{}  ·  UID {}", before.username, who.uid),
                ))
                .child(info("服务器", who.site))
                .child(div().h(px(1.)).bg(rgb(p.line)))
                .child(info(
                    "已保存",
                    if latest.is_empty() {
                        "未设置"
                    } else {
                        latest
                    },
                ))
                .child(info(
                    "我的修改",
                    match (index, draft.is_empty()) {
                        (0, true) => "未填写用户名",
                        (_, true) => "清除电子邮箱",
                        _ => &draft,
                    },
                ))
                .child(text(
                    "选择要保留的内容。回到编辑页后，点「保存更改」才会提交。",
                    14.,
                    p.quiet,
                ))
                .child(
                    row()
                        .gap(px(8.))
                        .flex_wrap()
                        .child(button(
                            UseServerValue,
                            if index == 0 {
                                "使用最新用户名"
                            } else if latest.is_empty() {
                                "保持未设置"
                            } else {
                                "使用最新邮箱"
                            },
                        ))
                        .child(button(
                            KeepDraftValue,
                            if index == 0 && draft.is_empty() {
                                "重新填写用户名"
                            } else {
                                "保留我的修改"
                            },
                        ))
                        .child(button(CancelAccount, "放弃编辑")),
                );
        }
        let disabled = |label: &'static str| {
            row()
                .w(px(116.))
                .h(px(36.))
                .justify_center()
                .bg(rgb(p.base))
                .rounded(px(8.))
                .id("account-save-disabled")
                .role(Role::Button)
                .aria_label(label)
                .child(text(label, 14., p.quiet))
                .a11y_disabled(true)
        };
        let active = who.expires.is_some_and(|at| at > account::now());
        let available = who.profile.is_some_and(|p| p.email_known);
        let clearing = self.user.confirm.filter(|(id, _)| *id == SubmitAccount);
        panel = panel
            .child(bold(
                if clearing.is_some() {
                    "清除电子邮箱？"
                } else {
                    "编辑个人信息"
                },
                19.,
                p.text,
            ))
            .child(
                col()
                    .gap(px(6.))
                    .w_full()
                    .child(info(
                        "账号",
                        &format!("{}  ·  UID {}", before.username, who.uid),
                    ))
                    .child(info("服务器", who.site)),
            );
        let name = editor.get(0, cx);
        if let Some((_, at)) = clearing {
            let show_clear = active && available && before.email.is_some();
            panel = panel
                .child(info("将移除", before.email.as_deref().unwrap_or_default()))
                .when(*name != before.username, |e| {
                    e.child(info("新用户名", &name))
                })
                .when(!show_clear, |e| {
                    e.child(text("请返回验证登录后再修改。", 14., p.danger))
                });
            return panel.child(
                row()
                    .gap(px(8.))
                    .flex_wrap()
                    .child(button(CancelAccount, "返回修改"))
                    .when(show_clear, |e| {
                        e.when_else(
                            at.elapsed() >= Duration::from_millis(600),
                            |e| {
                                e.child(self.submit_when_ready(
                                    ConfirmAccount,
                                    "清除并保存",
                                    editor.seconds(who.site),
                                    cx,
                                ))
                            },
                            |e| e.child(disabled("清除并保存")),
                        )
                    }),
            );
        }
        panel = panel.child(entry(0)).child(entry(1));
        let mut actions = row().gap(px(8.)).flex_wrap();
        if !active {
            if !who.check_password && who.renewal_until > account::now() {
                actions = actions.child(button(RenewLogin, "继续登录"));
            } else {
                panel = panel.child(text("登录已过期，请返回并重新登录。", 14., p.quiet));
            }
        } else if !available {
            actions = actions.child(self.submit_when_ready(
                RefreshProfile,
                "刷新资料",
                Operation::Me.seconds(who.site),
                cx,
            ));
        } else if *name == before.username
            && editor.get(1, cx).as_str() == before.email.as_deref().unwrap_or_default()
        {
            actions = actions.child(disabled("保存更改"));
        } else {
            actions = actions.child(self.submit_when_ready(
                SubmitAccount,
                "保存更改",
                editor.seconds(who.site),
                cx,
            ));
        }
        panel.child(actions.child(button(CancelAccount, "取消")))
    }
}

#[cfg(test)]
mod tests {
    use super::{Merge, merge_field};
    #[test]
    fn compare_only_independent_edits_and_never_silently_replace_a_remote_value() {
        use Merge::*;
        for (before, draft, latest, decision) in [
            ("A", "A", "C", Server),
            ("A", "B", "A", Draft),
            ("A", "B", "B", Draft),
            ("A", "B", "C", Choose),
            ("", "B", "C", Choose),
            ("A", "", "C", Choose),
            ("A", "B", "", Choose),
            ("A", "", "", Draft),
        ] {
            assert_eq!(merge_field(before, draft, latest), decision);
        }
    }
}
