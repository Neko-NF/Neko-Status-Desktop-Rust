use super::*;

impl Panel {
    // A countdown can only proceed when the whole authorization is visible.
    // At high zoom, give that one task the space otherwise occupied by navigation.
    pub(crate) fn compact_countdown(&self, window: &Window) -> bool {
        let size = window.viewport_size();
        let factor = ui_factor(window);
        matches!(
            self.phase,
            Phase::Countdown(_) | Phase::Confirm(..) | Phase::Saving(_)
        ) && (size.width.as_f32() / factor < 580. || size.height.as_f32() / factor < 560.)
    }
}

impl Desktop {
    fn auto_button(&self, id: Intent, label: &'static str, cx: &Context<Self>) -> AnyElement {
        self.button(id, label, false, cx)
            .when(
                matches!(self.automatic.phase, Phase::Countdown(_)),
                |b| match id {
                    CancelStartup => {
                        b.aria_description("按 Esc 取消本次上报，保留以后的启动设置。")
                    }
                    ForgetStartup => b.aria_description("取消本次上报，以后启动时也不上报。"),
                    _ => b,
                },
            )
            .when(id != SaveStartup, |e| e.border_color(rgb(self.ink.muted)))
            .child(label)
            .a11y_disabled(false)
            .into_any_element()
    }

    pub(crate) fn automatic_entry(&self, left: Div, mut panel: Div, cx: &Context<Self>) -> Div {
        let host = self.host.borrow();
        if !self.persist
            || host.preview()
            || host.awaiting_pairing()
            || (!self.automatic.configured()
                && self.automatic.note.is_none()
                && host.state() != (State::Paired { remembered: true }))
        {
            return left;
        }
        let p = self.ink;
        let report = host.snapshot();
        let active = report.active;
        let title = row()
            .gap(dp(9.))
            .child(Icon::Timer.draw(p.accent, 20.))
            .child(bold("启动后上报", 17., p.text));
        panel = panel.child(title);
        match &self.automatic.stored {
            Stored::Closing => {
                panel = panel.child(text("上报已停止，正在关闭启动上报…", 13., p.quiet));
            }
            Stored::Narrowing => {
                panel = panel.child(text("正在更新下次启动的上报范围…", 13., p.quiet));
            }
            Stored::Removing | Stored::Reading(_) => {
                panel = panel.child(text("正在核对启动上报状态…", 13., p.quiet));
            }
            Stored::Off if host.state() != (State::Paired { remembered: true }) => (),
            Stored::Off => {
                let note = if active {
                    "暂停后，可单独设置下次启动时的上报内容。"
                } else if let Some(reason) = report.start_issue {
                    reason
                } else if !self.tray {
                    "托盘不可用，本次仅可手动上报。"
                } else if self.profile.rules_pending() {
                    "请先在隐私规则中重新保存排除名单。"
                } else if self.storage_unavailable() || self.save_failed {
                    "请先恢复本机设置。"
                } else if !guard::monitor_ready() {
                    "正在等待 Windows 会话服务。"
                } else {
                    "默认关闭。开启后，每次启动都有 15 秒可以取消。"
                };
                panel =
                    panel
                        .child(text(note, 13., p.quiet))
                        .when(self.can_choose_startup(), |e| {
                            e.child(row().child(self.auto_button(
                                ReviewStartup,
                                "选择启动时的上报内容",
                                cx,
                            )))
                        });
            }
            Stored::On(_, plan) => {
                panel = self
                    .scope_details(panel, plan.scope, plan.minutes)
                    .child(text(
                        if host.scope_unconfirmed() {
                            "未能确认下次启动的上报范围。请核对以上内容，或关闭启动上报。"
                        } else if plan.scope.any() {
                            "暂停只影响本次。停发某一项后，也会更新下次启动的上报范围。"
                        } else {
                            "已开启。每次启动有 15 秒可以取消。暂停只影响本次。"
                        },
                        13.,
                        if host.scope_unconfirmed() {
                            p.warning
                        } else {
                            p.quiet
                        },
                    ))
                    .child(row().child(self.auto_button(
                        ForgetStartup,
                        if active {
                            "停发并关闭启动上报"
                        } else {
                            "关闭启动上报"
                        },
                        cx,
                    )));
            }
            Stored::Unknown(reason) => {
                let reason = if self.profile.rules_pending() {
                    "排除名单还未保存。请先清除本机启动授权，再保存名单。"
                } else {
                    *reason
                };
                panel = panel.child(text(reason, 14., p.warning)).child(
                    row()
                        .flex_wrap()
                        .gap(dp(8.))
                        .child(self.auto_button(ReloadAutomatic, "重新读取", cx))
                        .child(self.auto_button(
                            ForgetStartup,
                            if active {
                                "停发并清除启动授权"
                            } else {
                                "清除本机启动授权"
                            },
                            cx,
                        )),
                );
            }
        }
        if let Some((message, warning)) = self.automatic.note
            && !matches!(&self.automatic.stored,Stored::Unknown(reason) if *reason == message)
        {
            panel = panel.child(
                gpui_kit::component::live_region::LiveRegion::new("startup-result", message)
                    .text_size(dp(13.))
                    .line_height(dp(19.))
                    .text_color(rgb(if warning { p.warning } else { p.quiet })),
            );
        }
        left.child(panel)
    }

    fn scope_details(&self, panel: Div, scope: Scope, minutes: u32) -> Div {
        let p = self.ink;
        let duration = format!("每 {} 秒 · {minutes} 分钟", self.profile.interval);
        panel
            .child(
                row()
                    .flex_wrap()
                    .gap(dp(8.))
                    .child(bold(scope.label(), 14., p.text))
                    .child(bold(duration, 14., p.text).flex_none()),
            )
            .when(scope.screen, |e| {
                let interval =
                    settings::screenshot::frequency(self.profile.prefs.screenshot.interval());
                e.child(text(
                    format!("主屏截图 · 仅隐私保护图 · {interval}"),
                    13.,
                    p.warning,
                ))
            })
            .when(scope.app == privacy::AppMode::WithTitle, |e| {
                e.child(text("窗口标题可能包含聊天内容和文件名。", 13., p.warning))
            })
            .when(scope.any(), |e| {
                e.child(text(self.connect.rule_count(&self.profile), 13., p.quiet))
                    .child(text(
                        "第一条只上报设备状态。此后按所选范围分享。",
                        13.,
                        p.quiet,
                    ))
            })
    }

    pub(crate) fn automatic_view(&self, body: Div, panel: Div, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let host = self.host.borrow();
        let target = || connection::destination(host.origin().unwrap_or_default(), p);
        let cancel = |name| self.auto_button(CancelStartup, name, cx);
        let title = |name| {
            row()
                .gap(dp(9.))
                .child(Icon::Timer.draw(p.accent, 20.))
                .child(bold(name, 18., p.text))
        };
        let controls = || row().w_full().gap(dp(8.)).flex_wrap();
        let visibility = |flag: Rc<Cell<Option<guard::PaintedArea>>>| {
            flag.set(None);
            canvas(
                |_, _, _| (),
                move |bounds, _, w, _| {
                    let area = bounds.intersect(&w.content_mask().bounds);
                    let full = area.size.height > px(80.)
                        && area.size.width > px(170.)
                        && area.size.width + px(0.5) >= bounds.size.width
                        && area.size.height + px(0.5) >= bounds.size.height;
                    flag.set(
                        (full && w.is_window_active() && w.is_visible())
                            .then(|| guard::PaintedArea::read(bounds, w)),
                    );
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };
        let content = match &self.automatic.phase {
            Phase::Countdown(pending) => {
                let left = pending.left;
                let message = if pending.preflight.is_some() {
                    "正在核对启动上报授权，按 Esc 可取消。"
                } else if pending.counter.is_none() {
                    ""
                } else if left <= 5 {
                    "启动上报倒计时进入最后 5 秒，按 Esc 可取消。"
                } else {
                    "启动上报倒计时已开始，按 Esc 可取消。"
                };
                let label = if pending.preflight.is_some() {
                    "正在核对启动上报授权".to_owned()
                } else {
                    format!("{left} 秒后开始上报")
                };
                let progress = div()
                    .w_full()
                    .h(dp(5.))
                    .rounded_full()
                    .bg(rgb(p.line))
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .w(relative(left as f32 / 15.))
                            .bg(rgb(p.accent)),
                    );
                let panel = panel
                    .relative()
                    .child(accessibility::announcement("startup-countdown", message).assertive())
                    .child(title(label))
                    .child(progress)
                    .child(target());
                self.scope_details(panel, pending.plan.scope, pending.plan.minutes)
                    .child(
                        controls()
                            .child(cancel("本次不上报"))
                            .child(self.auto_button(ForgetStartup, "关闭启动上报", cx)),
                    )
                    .child(text("按 Esc 或切换窗口可取消本次上报。", 13., p.quiet))
                    .child(visibility(pending.visible.clone()))
            }
            Phase::Checking(_, _, _) => panel
                .child(title("正在核对设备".to_owned()))
                .child(target())
                .child(text(
                    "正在向服务器验证设备指纹，不会上报状态。",
                    14.,
                    p.quiet,
                ))
                .child(controls().child(cancel("取消"))),
            Phase::Saving(save) => {
                let panel = panel
                    .relative()
                    .child(title("正在记住启动上报".to_owned()))
                    .child(target());
                self.scope_details(panel, save.plan.scope, save.plan.minutes)
                    .child(text(
                        "保持窗口在前台，切换窗口将取消本次操作。",
                        14.,
                        p.quiet,
                    ))
                    .child(controls().child(cancel("取消")))
                    .child(visibility(self.automatic.visible.clone()))
            }
            Phase::Confirm(_, plan, since) => {
                let panel = panel
                    .relative()
                    .child(title("记住启动上报".to_owned()))
                    .child(target());
                self.scope_details(panel,plan.scope,plan.minutes)
                    .child(text("仅在当前 Windows 账户中记住。下次启动时会先显示 15 秒倒计时。更新或移动 Neko、重新配对、更改上报间隔、截图间隔或排除名单后需重新确认。",14.,p.quiet))
                    .child(controls().child(cancel("取消")).when_else(
                        since.is_some_and(|at| at.elapsed() >= Duration::from_millis(800)),
                        |e|e.child(self.auto_button(SaveStartup,"确认记住",cx)),
                        |e|e.child(text("确认记住",14.,p.quiet).a11y_disabled(true))))
                    .child(visibility(self.automatic.visible.clone()))
            }
            Phase::Idle => panel,
        };
        body.max_w(dp(740.)).child(content)
    }
}
