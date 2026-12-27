use super::*;

fn waiting(label: &'static str, p: Ink) -> impl IntoElement {
    waiting_for(label, p, None)
}

fn waiting_for(label: &'static str, p: Ink, reason: Option<&'static str>) -> impl IntoElement {
    row()
        .h(dp(36.))
        .flex_none()
        .px(dp(11.))
        .border_1()
        .border_color(transparent_black())
        .font_weight(FontWeight::MEDIUM)
        .rounded(dp(8.))
        .bg(rgb(p.base))
        .text_size(dp(14.))
        .text_color(rgb(p.quiet))
        .id("confirm-wait")
        .role(Role::Button)
        .aria_label(label)
        .when_some(reason, |e, reason| e.aria_description(reason))
        .child(label)
        .a11y_disabled(true)
}

impl Desktop {
    pub(crate) fn test_server_button(
        &self,
        check: Option<&probe::Check>,
        cx: &Context<Self>,
    ) -> AnyElement {
        if check.is_some_and(probe::Check::waiting) {
            return waiting("测试连接", self.ink).into_any_element();
        }
        let (id, label) = if check.is_some_and(probe::Check::active) {
            (StopTest, "停止测试")
        } else {
            (TestServer, "测试连接")
        };
        self.button(id, label, false, cx)
            .border_color(rgb(self.ink.muted))
            .child(label)
            .a11y_disabled(false)
            .into_any_element()
    }

    pub(crate) fn consent_summary(&self, panel: Div, cx: &Context<Self>) -> Option<Div> {
        let Step::Consent {
            startup,
            base,
            optional,
            minutes,
            since,
        } = &self.connect.stage
        else {
            return None;
        };
        let p = self.ink;
        let host = self.host.borrow();
        let preview = host.preview();
        let note = |s: &'static str| text(s, 13., p.quiet);
        // GPUI Kit scrolls the innermost marked control into view on Tab.
        // Include the focus ring without changing the button's hit box.
        let button = |id, label| {
            div()
                .py(dp(8.))
                .my(dp(-8.))
                .child(
                    self.button(id, label, false, cx)
                        .when(id == StartShare, |b| {
                            b.aria_description(if *startup {
                                "只核对设备，确认后才会记住启动授权。"
                            } else if preview {
                                "离线示例，不会发送数据。"
                            } else {
                                "开始前会核对设备，之后按所选范围上报。"
                            })
                        })
                        .child(label),
                )
                .a11y_disabled(false)
        };
        let action = if *startup {
            "核对设备"
        } else if preview {
            "开始模拟"
        } else {
            "开始上报"
        };
        let too_short = *startup && optional.any() && self.interval >= minutes.saturating_mul(60);
        let needs_review =
            optional.any() && self.profile.rules_pending() && self.connect.reviewed.is_none();
        let mut scope = if *minutes == 0 {
            format!("{} · 直到暂停或退出", optional.label())
        } else {
            format!("{} · {minutes} 分钟", optional.label())
        };
        if *startup && optional.any() {
            scope.push_str(&format!(" · 排除名单 {} 条", self.profile.rules.len()));
        }
        let available = !self.storage_unavailable();
        let summary = panel
            .child(
                row()
                    .gap(dp(9.))
                    .child(Icon::Shield.draw(p.accent, 20.))
                    .child(bold(
                        if *startup {
                            "下次启动时"
                        } else {
                            "本次上报"
                        },
                        17.,
                        p.text,
                    )),
            )
            .child(note("服务器"))
            .child(destination(host.origin().unwrap_or_default(), p))
            .child(div().h(px(1.)).bg(rgb(p.line)))
            .child(if *base {
                bold(scope, 14., p.text)
            } else {
                note("请先选择设备状态。")
            })
            .when(*startup, |e| e.child(note("每次启动时有 15 秒可以取消。")))
            .when(*startup && optional.any(), |e| {
                e.child(note(
                    "第一条只发设备状态。从第二条开始分享所选内容，按已保存的名单排除。",
                ))
            })
            .map(|panel| self.rule_entry(panel, cx))
            .when(needs_review, |e| {
                e.child(text(
                    "名单上次保存失败，需重新核对才能附加内容。",
                    14.,
                    p.danger,
                ))
            })
            .when(!optional.any() && self.connect.reviewed.is_some(), |e| {
                e.child(text("仅选设备状态时，名单草稿不会保存。", 13., p.warning))
            })
            .when(too_short, |e| {
                e.child(text(
                    "当前时长只够发一条设备状态。请延长时长，或在设置中缩短上报间隔。",
                    14.,
                    p.warning,
                ))
            })
            .when(!preview, |e| {
                e.child(note(match (self.prefs.close, self.tray) {
                    (preferences::CloseAction::Tray, true) => {
                        "关闭窗口后继续上报，可从托盘暂停。主动退出时会尝试通知服务器。"
                    }
                    (preferences::CloseAction::Ask, _) => {
                        "最小化后继续上报。主动退出时会尝试通知服务器。"
                    }
                    (preferences::CloseAction::Tray, false) => {
                        "点 × 退出并停发。Ctrl+W 最小化后继续上报。退出时会尝试通知服务器。"
                    }
                    (preferences::CloseAction::Exit, _) => {
                        "点 × 或按 Ctrl+W 退出并停发。最小化后继续上报。退出时会尝试通知服务器。"
                    }
                }))
            })
            .child(div().h(px(1.)).bg(rgb(p.line)))
            .child(note(if *startup {
                "现在只核对设备指纹，不会上报。确认后才会记住你的选择。"
            } else if preview {
                "离线示例，不会向服务器发送数据。"
            } else {
                "当前未上报。开始前会核对设备指纹。"
            }))
            .child(
                row()
                    .gap(dp(8.))
                    .flex_wrap()
                    .child(button(CancelDevice, "取消"))
                    .child(
                        if *base && available && since.is_none() && !needs_review && !too_short {
                            button(StartShare, action).into_any_element()
                        } else {
                            let reason = if !*base {
                                "请先勾选设备状态。"
                            } else if needs_review {
                                "请先核对排除名单。"
                            } else if too_short {
                                "请延长上报时长，或缩短上报间隔。"
                            } else {
                                "暂时无法开始，请稍候。"
                            };
                            waiting_for(action, p, Some(reason)).into_any_element()
                        },
                    ),
            );
        Some(summary)
    }
}

impl Desktop {
    // Preserve the hit targets of Edit and Cancel as a wait expires.
    pub(crate) fn submit_when_ready(
        &self,
        id: Intent,
        label: &'static str,
        seconds: u64,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        row().w(dp(116.)).h(dp(36.)).flex_none().when_else(
            seconds == 0,
            |e| {
                e.child(
                    self.button(id, label, false, cx)
                        .w_full()
                        .justify_center()
                        .child(label)
                        .a11y_disabled(false),
                )
            },
            |e| {
                e.child(
                    row()
                        .id("auth-wait")
                        .w_full()
                        .h_full()
                        .justify_center()
                        .rounded(dp(8.))
                        .bg(rgb(p.base))
                        .role(Role::Button)
                        .aria_label(format!("{label}，{seconds} 秒后可重试"))
                        .child(text(format!("等待 {seconds} 秒"), 14., p.quiet))
                        .a11y_disabled(true),
                )
            },
        )
    }

    pub(crate) fn device_panel(&self, mut panel: Div, w: &mut Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let host = self.host.borrow();
        let state = host.state();
        let preview = host.preview();
        let option = |id, label: &'static str, selected| {
            self.button(id, label, selected, cx)
                .when(
                    matches!(
                        id,
                        AllowBase
                            | AllowApp
                            | AllowTitle
                            | AllowScreen
                            | Timed15
                            | Timed30
                            | Timed60
                            | UntilStop
                    ),
                    |b| {
                        b.gap(dp(4.)).px(dp(7.)).child(
                            div()
                                .size(dp(14.))
                                .when(selected, |e| e.child(Icon::Check.draw(p.accent, 14.))),
                        )
                    },
                )
                .when(
                    !selected
                        && matches!(
                            id,
                            KeyMethod
                                | LoginMethod
                                | RegisterMethod
                                | AllowBase
                                | AllowApp
                                | AllowTitle
                                | AllowScreen
                                | ForgetDevice
                        ),
                    |b| b.border_color(rgb(p.muted)),
                )
                .when(id == ServerList, |b| b.text_color(rgb(p.accent)))
                .when(id == RemoveDevice, |b| {
                    b.text_color(rgb(p.danger)).border_color(rgb(p.danger))
                })
                .child(label)
                .a11y_disabled(false)
        };
        let button = |id, label| option(id, label, false);
        let pending = |label| waiting(label, p);
        let note = |s: &'static str| text(s, 13., p.quiet);
        let actions = || row().flex_wrap().gap(dp(8.));
        let label = |s: &'static str| bold(s, 14., p.text);
        let modes = |method| {
            actions()
                .child(option(KeyMethod, "设备密钥", method == Some(Method::Key)))
                .child(option(
                    LoginMethod,
                    "登录并配对",
                    method == Some(Method::Login),
                ))
                .child(option(
                    RegisterMethod,
                    "注册账号",
                    method == Some(Method::Register),
                ))
        };
        let report = host.snapshot();
        let title = match self.connect.stage {
            Step::Servers(ref list) => return self.server_panel(panel, list, cx),
            Step::Preflight(..) => "正在核对本机凭据",
            Step::CheckingFile(_) => "正在核对本机设置",
            Step::Saving(_) => "正在保存设备密钥",
            Step::Closed if state == State::Local && host.saving() => "正在清理本机密钥",
            Step::Consent { startup: true, .. } => "启动后上报",
            Step::Consent { .. } => "设置上报内容",
            Step::Removing(_) => "移除本机配对",
            Step::Register(_) => "注册账号",
            Step::Submitting(_) => "正在注册",
            Step::Registered(ref result) => result.title(),
            Step::Failed { .. } => "配对未完成",
            Step::Checking(ref op, _, _) if op.ready() => "确认本机配对",
            Step::Checking(..) => "正在验证",
            _ if state == State::Reading => "正在读取设备配对",
            _ if matches!(state, State::ReadFailed(_)) => "未读取设备配对",
            _ if state == State::Locked => "凭据待核对",
            _ if state == State::Removing => "正在移除本机配对",
            _ if state == State::RemovalFailed => "未能确认配对已移除",
            _ if state != State::Local => {
                if preview {
                    "已模拟配对"
                } else {
                    "已配对"
                }
            }
            _ => "连接服务器",
        };
        let done = matches!(state, State::Paired { .. });
        let icon = motion::lock(self.connect.animated, done, p.accent, w, cx);
        panel = panel.child(
            row()
                .flex_wrap()
                .justify_between()
                .gap(dp(8.))
                .child(
                    row()
                        .gap(dp(10.))
                        .child(icon)
                        .child(bold(title, 18., p.text)),
                )
                .when(
                    !preview
                        && guard::monitor_ready()
                        && matches!(self.connect.stage, Step::Closed | Step::Site { .. }),
                    |e| e.child(button(ServerList, "常用服务器")),
                ),
        );
        if preview {
            panel = panel.child(text("离线示例 · 请勿输入真实凭据", 13., p.accent));
        }
        if let Some(error) = self.connect.error {
            panel = panel.child(text(error, 14., p.danger));
            if self.connect.discarded_review {
                panel = panel.child(text("排除名单草稿未保存，请重新核对。", 13., p.warning));
            }
        } else if matches!(self.connect.stage, Step::Closed) && host.registration_pending {
            panel = panel.child(text(registration::UNKNOWN, 14., p.warning));
        }
        if let Some(site) = host.origin()
            && !matches!(self.connect.stage, Step::Consent { .. })
        {
            panel = panel.child(destination(site, p));
        }
        match &self.connect.stage {
            Step::Servers(_) => panel,
            Step::Saving(_) => panel
                .child(note("尚未完成配对。取消后需重新验证。"))
                .child(actions().child(button(CancelDevice, "取消配对"))),
            Step::Closed if state == State::Local && host.saving() => panel
                .child(note("未完成配对。正在核对是否已清理本机密钥。")),
            Step::CheckingFile(_) => panel
                .child(note("尚未开始上报。"))
                .child(actions().child(button(CancelDevice, "取消"))),
            Step::Preflight(_, action, _) => panel
                .child(note(match action {
                    StartShare => "尚未开始上报。",
                    SubmitRegistration => "尚未提交注册。",
                    AcceptDevice => "尚未完成配对。",
                    _ => "尚未提交配对信息。",
                }))
                .child(actions().child(button(CancelDevice, "取消"))),
            Step::Consent {
                startup,
                base,
                optional,
                minutes,
                ..
            } => {
                let mut choices = actions();
                for (id, name, m) in [
                    (Timed15, "15 分钟", 15),
                    (Timed30, "30 分钟", 30),
                    (Timed60, "60 分钟", 60),
                    (UntilStop, "直到暂停", 0),
                ] {
                    if !startup || m != 0 {
                        choices = choices.child(option(id, name, *minutes == m));
                    }
                }
                let notice = format!(
                    "每 {} 秒上报在线或离开状态、版本和会话标识，以及可用的电量、充电和屏幕状态。上报前会验证设备指纹。",
                    self.interval
                );
                let mut fields = actions().child(option(AllowBase, "设备状态", *base));
                for (id, name, enabled) in [
                    (AllowApp, "仅应用", optional.app == privacy::AppMode::Name),
                    (
                        AllowTitle,
                        "应用与窗口标题",
                        optional.app == privacy::AppMode::WithTitle,
                    ),
                    (AllowScreen, "主屏截图", optional.screen),
                ] {
                    fields = if *base {
                        fields.child(option(id, name, enabled))
                    } else {
                        fields.child(
                            row()
                                .id(("disabled-scope", id as usize))
                                .role(Role::CheckBox)
                                .aria_label(name)
                                .aria_description("请先勾选设备状态。")
                                .aria_toggled(false.into())
                                .h(dp(36.))
                                .px(dp(17.))
                                .rounded(dp(8.))
                                .bg(rgb(p.base))
                                .child(text(name, 14., p.quiet))
                                .a11y_disabled(true),
                        )
                    };
                }
                panel
                    .child(label("上报内容"))
                    .child(text(notice, 13., p.quiet))
                    .when(self.interval >= 300, |e| {
                        e.child(text(
                            "间隔达到 5 分钟，服务可能在下次上报前显示离线。",
                            13.,
                            p.warning,
                        ))
                    })

                    .child(fields)
                    .when(*base, |e| {
                        match optional.app {
                            privacy::AppMode::Name => e.child(note("仅上报前台应用的程序名，不读取窗口标题。")),
                            privacy::AppMode::WithTitle => e.child(text("窗口标题可能包含文件名、聊天内容等隐私。",13.,p.warning)),
                            privacy::AppMode::Off => e,
                        }
                    })
                    .when(optional.screen, |e| e
                       .child(bold(format!("截图间隔 · {}",settings::screenshot::frequency(self.prefs.screenshot.interval())),14.,p.text))
                       .child(text("只发送 16 × 10 色块的隐私保护图，仍可能看出窗口布局。收起 Neko 后才会分享截图。停发不会删除已上传的截图。",13.,p.warning))
                    )
                    .when(optional.any(), |e| e.child(note(
                        if optional.screen {
                            "本机检查前台应用和主屏窗口。设有排除名单时会核对程序名，遇到排除项或无法确认时跳过截图。"
                        } else {
                            "前台应用在排除名单中时，不上报应用名和窗口标题。"
                        },
                    )))
                    .child(label("上报时长"))
                    .child(choices)
            }
            Step::Closed if state == State::Reading => panel
                .child(note("正在核对本机凭据，尚未上报。"))
                .child(actions().child(button(CancelRestore, "取消读取"))),
            Step::Closed if let State::ReadFailed(reason) = state => panel
                .child(text(reason, 14., p.warning))
                .child(actions().child(button(RetryRestore, "重新读取"))),
            Step::Closed if state == State::Removing => panel.child(note(
                "已停止上报。正在删除本机密钥，请等待移除结果后再退出。"
            )),
            Step::Closed if state == State::Local && self.storage_unavailable() => {
                panel.child(note("本机设置不可读。请恢复设置后再配对。"))
            }
            Step::Closed if state == State::Local && !preview && !guard::monitor_ready() => {
                panel.child(note(WAIT_SESSION))
            }
            Step::Closed if state == State::Local => panel
                .child(note("配对时会验证设备指纹。配对后不会自动上报。"))
                .child(modes(None)),
            Step::Closed => {
                let status = match state {
                    State::Locked => {
                        "无法确认本机密钥。请用原 Windows 账户重开核对，或移除后重新配对。"
                    }
                    State::RemovalFailed if self.automatic.configured() => {
                        "本次已停发。启动上报仍可能开启，请先关闭启动上报，再重试移除配对。"
                    }
                    State::RemovalFailed => "本机密钥可能仍在。请重试移除。若凭据已更改，请重开核对。",
                    State::Paired { remembered: true } => "当前 Windows 账户已记住这台设备。",
                    _ => "仅本次运行有效。退出后需要重新配对。",
                };
                let test = self.connect.paired_test(&host);
                let reason = if !preview && !guard::monitor_ready() {
                    Some(WAIT_SESSION)
                } else {
                    report.start_issue
                };
                panel
                    .when(done && !report.active && !report.history.is_empty(), |e| {
                        e.child(bold(format!("仅本机 · {}", report.status), 14., p.text))
                    })
                    .child(note(status))
                    .when_some(reason.filter(|_| done), |e, reason| {
                        e.child(text(reason, 14., p.warning))
                    })
                    .child(
                        actions()
                            .when(
                                done && reason.is_none()
                                    && !report.active
                                    && !self.storage_unavailable(),
                                |e| e.child(button(ReviewShare, "设置上报")),
                            )
                            .when(
                                done && !preview
                                    && guard::monitor_ready()
                                    && host.origin().is_some(),
                                |e| e.child(self.test_server_button(test, cx)),
                            )
                            .child(button(
                                ForgetDevice,
                                if state == State::RemovalFailed {
                                    "重试移除"
                                } else {
                                    "移除本机配对"
                                },
                            )),
                    )
                    .when_some(
                        test.and_then(probe::Check::message),
                        |e, (message, failed)| {
                            e.child(text(message, 14., if failed { p.warning } else { p.text }))
                        },
                    )
            }
            Step::Register(draft) => self.register_form(panel, draft, preview, cx),
            Step::Submitting(op) => panel
                .child(destination(&op.site, p))
                .child(note("正在等待服务器确认。停止等待不会撤回已提交的注册。"))
                .child(actions().child(button(CancelDevice, "停止等待"))),
            Step::Registered(result) => self.registration_result(panel, result, cx),
            Step::Failed { site, .. } => panel.child(destination(site, p)).child(
                actions()
                    .child(button(RetryPair, "重新填写"))
                    .child(button(CancelDevice, "取消")),
            ),
            Step::Account { site, user } => panel
                .child(destination(site, p))
                .child(note("核对账号后，下一步需要输入密码来配对这台电脑。"))
                .child(label("用户名"))
                .child(Input::new(user).aria_label("用户名"))
                .child(
                    actions()
                        .child(button(Continue, "下一步"))
                        .child(button(EditSite, "更改地址"))
                        .child(button(CancelDevice, "取消")),
                ),
            Step::Site {
                address,
                method,
                check,
            } => panel
                .child(modes(Some(*method)))
                .child(label("服务器地址"))
                .child(Input::new(address).aria_label("服务器地址"))
                .when(
                    !preview && self.connect.error.is_none() && check.message().is_none(),
                    |e| e.child(note("测试连接时不会发送账号或设备信息。")),
                )
                .when_some(check.message(), |e, (message, failed)| {
                    e.child(text(message, 14., if failed { p.warning } else { p.text }))
                })
                .child(
                    actions()
                        .child(button(Continue, "下一步"))
                        .when(!preview, |e| e.child(self.test_server_button(Some(check), cx)))
                        .child(button(CancelDevice, "取消")),
                ),
            Step::Secret {
                site,
                user,
                input,
                remember,
                remaining,
            } => {
                let name = if user.is_some() {
                    "密码"
                } else {
                    "设备密钥"
                };
                let verify = if preview {
                    "模拟验证"
                } else if user.is_some() {
                    "登录并配对"
                } else {
                    "验证设备密钥"
                };
                let details = if preview {
                    "离线验证不会连接服务器。"
                } else if user.is_some() {
                    "将向下方服务器发送账号、密码、电脑名和设备指纹。登录可能创建设备，本机不保存密码。"
                } else {
                    "将向下方服务器发送设备密钥和指纹，核对绑定。"
                };
                let save_key = toggle_switch("remember-device", w)
                    .accessibility_label("使用 Windows 凭据管理器记住设备密钥")
                    .checked(*remember)
                    .color(rgb(p.accent))
                    .on_change(cx.listener(|s, value: &bool, _, cx| {
                        if let Step::Secret { remember, .. } = &mut s.connect.stage {
                            *remember = *value;
                            cx.notify();
                        }
                    }));
                let controls = actions()
                    .child(self.submit_when_ready(Verify, verify, *remaining, cx))
                    .child(button(EditSite, "更改地址"))
                    .child(button(CancelDevice, "取消"));
                panel
                    .when_some(user.as_ref(), |e, user| {
                        e.child(
                            text(format!("账号  {user}"), 14., p.text)
                                .w_full()
                                .truncate(),
                        )
                    })
                    .child(label(name))
                    .child(Input::new(input).aria_label(name))
                    .when(!preview, |e| {
                        e.child(
                            row()
                                .justify_between()
                                .child(text("记住设备密钥", 14., p.text))
                                .child(save_key),
                        )
                    })
                    .child(note(details))
                    .child(destination(site, p))
                    .child(controls)
            }
            Step::Checking(op, seen, _) => panel
                .child(destination(op.origin(), p))
                .when_some(op.pairing_note(), |e, decision| {
                    use protocol::PairingNote;
                    let (message, color) = match decision {
                        PairingNote::Matched => ("服务器确认此密钥与这台电脑匹配。", p.text),
                        PairingNote::Unbound => ("密钥有效，但服务器尚未绑定电脑。确认后只在本机配对。", p.warning),
                        PairingNote::Issued => ("服务器已为此账号返回设备密钥。",p.text),
                    };
                    e.child(text(message, 14., color))
                })
                .child(note(if !op.ready() {
                    "正在等待服务答复，尚未配对。"
                } else if op.remember() {
                    "请在 20 秒内确认。将密钥保存到 Windows 凭据管理器，不会开始上报。"
                } else {
                    "请在 20 秒内确认。仅本次运行有效，不会开始上报。"
                }))
                .child(actions().child(button(CancelDevice, "取消")).when(
                    op.ready() && seen.is_none(),
                    |b| {
                        let unbound = op.pairing_note() == Some(protocol::PairingNote::Unbound);
                        b.when(unbound, |row| row.child(button(LoginMethod, "改用登录并配对")))
                        .child(button(
                            AcceptDevice,
                            if preview {
                                "确认模拟配对"
                            } else if unbound {
                                "仅在本机配对"
                            } else {
                                "确认配对"
                            },
                        ))
                    },
                )),
            Step::Removing(since) => panel
                .child(note(
                    "停止上报，关闭启动上报，并删除本机密钥和上报记录。服务器上的设备、密钥和已上传内容仍会保留。",
                ))
                .child(
                    actions()
                        .child(button(CancelDevice, "取消"))
                        .child(if since.is_none() {
                            button(RemoveDevice, "确认移除").into_any_element()
                        } else {
                            pending("确认移除").into_any_element()
                        }),
                ),
        }
    }
}
