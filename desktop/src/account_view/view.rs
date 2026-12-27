use super::*;

fn date(seconds: i64) -> String {
    let Ok(utc) = time::OffsetDateTime::from_unix_timestamp(seconds) else {
        return "时间未知".into();
    };
    let (local, zone) = time::UtcOffset::local_offset_at(utc)
        .ok()
        .and_then(|zone| utc.checked_to_offset(zone))
        .map_or((utc, " UTC"), |dt| (dt, ""));
    format!(
        "{} 年 {} 月 {} 日 {:02}:{:02}{}",
        local.year(),
        local.month() as u8,
        local.day(),
        local.hour(),
        local.minute(),
        zone
    )
}

impl Desktop {
    pub(super) fn account_button(
        &self,
        id: Intent,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        self.button(id, label, false, cx)
            .child(label)
            .a11y_disabled(false)
    }

    pub(crate) fn account_body(
        &self,
        mut body: Div,
        panel: Div,
        narrow: bool,
        tall: f32,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let host = self.host.borrow();
        let panel = panel.py(dp(if narrow { 16. } else { 22. })).gap(dp(14.));
        let title = |s| bold(s, 18., p.text);
        let note = |s| text(s, 14., p.quiet);
        let button = |id, label| self.account_button(id, label, cx);
        if self.user.drop_target() && self.user.epoch == guard::generation() && w.is_visible() {
            return body
                .max_w(dp(720.))
                .child(self.hidden_drop_target(panel, cx));
        }
        if self.user.task.is_none()
            || self.user.epoch != guard::generation()
            || !w.is_window_active()
            || (self.user.follows_open() && !guard::Foreground::read(w).valid())
            || !w.is_visible()
        {
            return body.child(
                panel
                    .child(title("账号信息已隐藏"))
                    .child(row().child(button(ResumeAccount, "继续查看"))),
            );
        }
        if self.connect.servers_open() {
            return body.max_w(dp(720.)).child(self.saved_servers(panel, cx));
        }
        if let Some(consent) = &self.user.alert_consent
            && let Status::Known(who) = host.account.status()
        {
            return body.child(self.alert_prompt(panel, consent, &who, cx));
        }
        if self.user.follows_open()
            && let Status::Known(who) = host.account.status()
        {
            return body.child(self.follow_list(panel, who, cx));
        }
        let short_crop = self
            .user
            .avatar
            .as_ref()
            .is_some_and(|edit| edit.short_crop(tall));
        if short_crop {
            body = col().gap(dp(8.)).w_full();
        }
        if let Some(message) = self
            .user
            .warning
            .map(Message::Problem)
            .or(host.account.message)
        {
            let (label, color) = match message {
                Message::ProfileSaved => ("个人信息已保存。", p.success),
                Message::ProfileField(_, label) => (label, p.danger),
                Message::Done(label) => (label, p.success),
                Message::CurrentPassword => ("当前密码不正确，请重新输入。", p.danger),
                Message::Problem(label) => (label, p.danger),
            };
            body = body.child(
                text(label, 14., color)
                    .w_full()
                    .p(dp(12.))
                    .rounded(dp(8.))
                    .bg(rgb(p.surface)),
            );
        }
        if let Some(photo) = &self.user.avatar
            && let Status::Known(who) = host.account.status()
        {
            return body.max_w(dp(720.)).child(self.avatar_view(
                panel,
                photo,
                who,
                narrow && (!short_crop || w.viewport_size().width.as_f32() / ui_factor(w) < 480.),
                tall,
                cx,
            ));
        }
        if let Some(editor) = &self.user.editor
            && matches!(self.user.confirm, None | Some((SubmitAccount, _)))
            && !host.account.busy()
        {
            return body
                .max_w(dp(568.))
                .child(self.account_form(panel, editor, narrow, w, cx));
        }
        let panel = match host.account.status() {
            Status::Pending(job) => {
                let label = match job {
                    Job::Read => "正在检查本机登录记录…",
                    Job::Remove => "正在移除本机登录…",
                    Job::Register => "正在注册账号…",
                    Job::Remote(Operation::Login) => "正在登录…",
                    Job::Remote(Operation::Edit) => "正在保存并核对个人信息…",
                    Job::Remote(Operation::Me) => "正在刷新个人信息…",
                    Job::Remote(Operation::Follows) => "正在加载关注动态…",
                    Job::Remote(Operation::FollowLookup) => "正在查找用户或应用…",
                    Job::Remote(Operation::FollowChange) => "正在核对并更新关注设置…",
                    Job::Remote(Operation::Password) => "正在修改密码…",
                    Job::Remote(Operation::Refresh) => "正在重新验证登录…",
                    Job::Remote(Operation::Logout) => "正在退出登录…",
                };
                panel
                    .child(title(label))
                    .when(
                        !matches!(
                            job,
                            Job::Read
                                | Job::Remote(
                                    Operation::Me | Operation::Follows | Operation::FollowLookup
                                )
                        ),
                        |e| e.child(note("停止等待不会撤回已经提交的操作。")),
                    )
                    .child(row().child(button(CancelAccount, "停止等待")))
            }
            Status::Locked => panel
                .child(title("无法读取本机登录记录"))
                .child(note(
                    "请检查 Windows 凭据管理器中的 Neko 账号记录，再试一次。",
                ))
                .child(row().child(button(CheckAccount, "重新检查"))),
            Status::Unopened | Status::Empty => panel
                .child(title("检查登录状态"))
                .child(row().child(button(CheckAccount, "重新检查"))),
            Status::Known(who) => return body.child(self.account_details(panel, who, narrow, cx)),
        };
        body.child(panel)
    }

    fn account_form(
        &self,
        mut panel: Div,
        editor: &Editor,
        narrow: bool,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let mode = editor.mode;
        let preview = self.account_preview();
        let button = |id, label| self.account_button(id, label, cx);
        let note = |s| text(s, 13., p.quiet);
        let entry = |i: usize| {
            let (label, input) = &editor.inputs[i];
            col()
                .gap(dp(6.))
                .w_full()
                .child(bold(*label, 14., p.text))
                .child(Input::new(input).aria_label(*label))
                .when_some(editor.error.filter(|(idx, _)| *idx == i), |e, (_, why)| {
                    e.child(text(why, 14., p.danger))
                })
        };
        if mode == Mode::Address {
            let choosing = self.account_choosing_site();
            let ready = choosing && guard::monitor_ready();
            let check = editor.readiness.as_ref().filter(|_| ready);
            return panel
                .when(narrow, |e| e.gap(dp(8.)))
                .child(
                    row()
                        .gap(dp(10.))
                        .flex_wrap()
                        .when(!narrow, |e| e.child(Icon::Account.draw(p.accent, 22.)))
                        .child(bold("登录 / 注册", 19., p.text))
                        .when(ready, |e| {
                            e.child(div().flex_1()).child(
                                self.button(ServerList, "常用服务器", false, cx)
                                    .text_color(rgb(p.accent))
                                    .child("常用服务器")
                                    .a11y_disabled(false),
                            )
                        }),
                )
                .child(entry(0))
                .child(
                    row()
                        .gap(dp(8.))
                        .flex_wrap()
                        .child(button(EnterServer, "继续"))
                        .when(ready, |e| e.child(self.test_server_button(check, cx))),
                )
                .when_some(
                    check.and_then(connection::Readiness::message),
                    |e, (s, failed)| e.child(text(s, 14., if failed { p.warning } else { p.text })),
                )
                .when(choosing && !ready, |e| {
                    e.child(note("Windows 会话恢复后可测试连接或选择常用服务器。"))
                })
                .child(text("登录账号不会配对设备或开启上报。", 14., p.quiet));
        }
        if mode == Mode::Profile {
            return self.profile_form(panel, editor, entry, cx);
        }
        let is_login = mode == Mode::Login;
        let primary = match mode {
            Mode::Login => "登录",
            Mode::Register => "确认注册",
            _ => "确认修改",
        };
        let host = self.host.borrow();
        let (website, seconds) = if mode == Mode::Password {
            let Status::Known(who) = host.account.status() else {
                return panel;
            };
            panel = panel.child(bold("修改密码", 18., p.text)).child(text(
                format!("UID {}", who.uid),
                14.,
                p.quiet,
            ));
            (who.site, Operation::Password.seconds(who.site))
        } else {
            let tab = |id, label, chosen| {
                self.button(id, label, chosen, cx)
                    .child(label)
                    .a11y_disabled(false)
            };
            panel = panel.child(
                row()
                    .gap(dp(5.))
                    .child(tab(AccountLogin, "账号登录", is_login))
                    .child(tab(AccountRegister, "注册账号", !is_login)),
            );
            let site = self.user.site.as_str();
            (site, editor.seconds(site))
        };
        panel = panel.child(
            row()
                .gap(dp(8.))
                .child(
                    col()
                        .flex_1()
                        .gap(dp(4.))
                        .child(note("服务器"))
                        .child(connection::destination(website, p)),
                )
                .when(mode != Mode::Password, |e| {
                    e.child(button(AccountAddress, "更改地址"))
                }),
        );
        for index in 0..editor.inputs.len() {
            panel = panel.child(entry(index));
        }
        if is_login {
            panel = panel.child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .child(
                        toggle_switch("account-remember", w)
                            .label("记住登录")
                            .color(rgb(p.accent))
                            .checked(editor.remember)
                            .on_change(cx.listener(|s, value: &bool, w, cx| {
                                if let Some(form) = &mut s.user.editor
                                    && s.page == Page::Account
                                    && form.mode == Mode::Login
                                    && s.user.epoch == guard::generation()
                                    && !s.ask_close
                                    && w.is_visible()
                                    && w.is_window_active()
                                {
                                    form.remember = *value;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(note(if editor.remember {
                        "下次可在本机继续登录。"
                    } else {
                        "退出程序后需重新登录。"
                    })),
            );
        }
        if preview {
            return panel.child(note("演示模式下不提交账号信息。"));
        }
        let hint = match mode {
            Mode::Login => "只登录账号，不会配对设备或开启上报。",
            Mode::Register => "注册后需重新登录，不会自动配对设备。",
            _ => "修改后，其他设备下次续期时需要重新登录。",
        };
        panel
            .child(note(hint))
            .child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .child(self.submit_when_ready(SubmitAccount, primary, seconds, cx))
                    .when(mode == Mode::Password, |e| {
                        e.child(button(CancelAccount, "取消"))
                    }),
            )
            .when(!narrow, |e| e.gap(dp(16.)))
    }
}

impl Desktop {
    fn account_details(
        &self,
        mut panel: Div,
        who: account::Identity<'_>,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let button = |id, label| self.account_button(id, label, cx);
        let note = |s| text(s, 14., p.quiet);
        let now = account::now();
        let active = who.expires.is_some_and(|at| at > now);
        let renew = !who.check_password && who.renewal_until > now;
        let caption = if active {
            "个人信息"
        } else if who.check_password {
            "请重新登录"
        } else if !renew {
            "登录已过期"
        } else if who.profile.is_some() {
            "请重新验证登录"
        } else {
            "已记住登录"
        };
        panel = panel
            .child(
                row()
                    .gap(dp(12.))
                    .when_else(
                        active && self.user.icon.is_some(),
                        |e| e.child(self.current_avatar(48.)),
                        |e| e.child(Icon::Account.draw(p.accent, 26.)),
                    )
                    .child(bold(caption, 19., p.text))
                    .flex_wrap()
                    .when(
                        active
                            && self.user.confirm.is_none()
                            && who
                                .profile
                                .is_some_and(|v| v.avatar.stamp != crate::avatar::Stamp::Unknown),
                        |e| {
                            e.child(
                                self.button(EditAvatar, "更换头像", false, cx)
                                    .border_color(rgb(p.muted))
                                    .child("更换头像")
                                    .a11y_disabled(false),
                            )
                        },
                    ),
            )
            .child(
                col()
                    .w_full()
                    .gap(dp(7.))
                    .when_some(who.profile, |e, profile| {
                        e.child(connection::destination(&profile.username, p))
                            .child(note(match (profile.admin, profile.email.is_some()) {
                                (true, true) => "管理员 · 已绑定邮箱",
                                (true, false) => "管理员",
                                (false, true) => "已绑定邮箱",
                                _ => "普通账号",
                            }))
                    })
                    .child(text(format!("UID {}", who.uid), 14., p.quiet))
                    .child(connection::destination(who.site, p)),
            );
        if let Some((id, at)) = self.user.confirm {
            let (action, explain, delay) = match id {
                SignOut => (
                    "确认退出",
                    "本机会停止接收提醒并尝试撤销提醒登记，再向服务器退出登录。设备配对和上报不变。",
                    Operation::Logout.seconds(who.site),
                ),
                RemoveLogin => (
                    "仅在本机退出",
                    "只清除本机登录并停收提醒，不通知服务器。若已开启提醒，请先停止并确认撤销登记。",
                    0,
                ),
                _ => (
                    "继续登录",
                    "将使用原来的服务器重新验证账号。中断后可能需要重新输入密码。",
                    Operation::Refresh.seconds(who.site),
                ),
            };
            return panel.child(note(explain)).child(
                row()
                    .gap(dp(10.))
                    .flex_wrap()
                    .child(button(CancelAccount, "取消"))
                    .when_else(
                        at.elapsed() >= Duration::from_millis(600),
                        |e| e.child(self.submit_when_ready(ConfirmAccount, action, delay, cx)),
                        |e| e.child(text(action, 14., p.quiet).px(dp(10.)).a11y_disabled(true)),
                    ),
            );
        }
        panel = panel
            .child(div().w_full().h(px(1.)).bg(rgb(p.line)))
            .child(note(if who.saved {
                "已在本机记住登录"
            } else {
                "仅本次登录"
            }))
            .when_some(who.expires.filter(|t| *t > now), |e, until| {
                e.child(text(format!("登录有效至 {}", date(until)), 14., p.quiet))
            })
            .when(renew, |e| {
                e.child(text(
                    format!("可在 {} 前续期", date(who.renewal_until)),
                    14.,
                    p.quiet,
                ))
            })
            .when(!renew && !active, |e| {
                e.child(note("请先退出当前账号，再使用密码登录。"))
            });
        if active || renew {
            let actions = row()
                .gap(dp(8.))
                .flex_wrap()
                .when(active, |e| {
                    e.when(
                        who.profile.is_some()
                            && !who.check_password
                            && self.can_pair_from_account(),
                        |e| e.child(button(PairFromAccount, "配对这台电脑")),
                    )
                    .child(button(OpenFollows, "关注动态"))
                    .child(self.submit_when_ready(
                        RefreshProfile,
                        "刷新资料",
                        Operation::Me.seconds(who.site),
                        cx,
                    ))
                    .when(who.profile.is_some_and(|p| p.email_known), |e| {
                        e.child(button(EditProfile, "编辑个人信息"))
                    })
                    .child(button(ChangePassword, "修改密码"))
                })
                .when(renew, |e| {
                    e.child(button(RenewLogin, if active { "续期" } else { "继续登录" }))
                });
            panel = panel.child(actions);
        }
        panel = self.alert_controls(panel, active, cx);
        panel.child(
            row()
                .gap(dp(if narrow { 4. } else { 12. }))
                .flex_wrap()
                .child(button(SignOut, "退出登录"))
                .child(button(RemoveLogin, "仅在本机退出")),
        )
    }
}
