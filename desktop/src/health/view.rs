use super::*;
use results::Tone;

impl Line {
    fn render(&self, p: Ink) -> Div {
        let color = match self.tone {
            Tone::Quiet => p.quiet,
            Tone::Good => p.success,
            Tone::Warn => p.warning,
            Tone::Error => p.danger,
        };
        col()
            .w_full()
            .border_t_1()
            .border_color(rgb(p.line))
            .py(dp(11.))
            .gap(dp(5.))
            .child(
                row()
                    .justify_between()
                    .flex_wrap()
                    .gap(dp(8.))
                    .child(text(self.name, 14., p.text))
                    .child(bold(self.value, 14., color)),
            )
            .when_some(self.note.clone(), |item, detail| {
                item.child(text(detail, 13., p.quiet).w_full())
            })
    }
}

impl Desktop {
    fn health_button(
        &self,
        id: Intent,
        label: &'static str,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let busy = id == RefreshHealth && self.health.task.is_some();
        div()
            .py(dp(6.))
            .my(dp(-6.))
            .child(
                self.button(id, label, false, cx)
                    .when(id != RefreshHealth, |b| b.border_color(rgb(self.ink.muted)))
                    .child(if busy { "检测中…" } else { label }),
            )
            .a11y_disabled(busy)
    }

    pub(crate) fn health_body(&self, body: Div, area: f32, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let local = self.local_available();
        let mut results = self.results();
        let side_by_side = area >= 820.;
        let action = |id, label| self.health_button(id, label, cx);
        let panel = |title: &'static str, id, label| {
            col()
                .when(side_by_side, |e| e.flex_1())
                .bg(rgb(p.surface))
                .rounded(dp(12.))
                .border_1()
                .border_color(rgb(p.line))
                .px(dp(if area < 580. { 14. } else { 20. }))
                .py(dp(10.))
                .child(
                    row()
                        .pb(dp(10.))
                        .justify_between()
                        .flex_wrap()
                        .gap(dp(8.))
                        .child(bold(title, 17., p.text))
                        .child(action(id, label)),
                )
        };
        let machine = panel("本机环境", HealthSettings, "打开设置")
            .children(results.local.iter().map(|line| line.render(p)))
            .child(results.legacy.render(p));
        #[cfg(windows)]
        let machine = machine.when(local, |e| {
            let warning = self.storage_unavailable()
                || self.profile.notices_muted()
                || resident::notifications::changed();
            let line = Line {
                name: "系统推送通知",
                value: self.notice_status(),
                tone: if warning { Tone::Warn } else { Tone::Quiet },
                note: None,
            };
            e.child(line.render(p))
        });
        let host = self.host.borrow();
        let site = host.origin().filter(|_| {
            local
                && desktop_guard::monitor_ready()
                && matches!(host.state(), device::State::Paired { .. })
        });
        let feedback = site.and_then(|_| results.probe.note.take());
        let service = panel("状态服务", HealthPrivacy, "上报与隐私")
            .child(results.pairing.render(p))
            .child(results.activity.render(p))
            .children(results.scope.iter().map(|line| line.render(p)))
            .child(results.probe.render(p))
            .when_some(site, |panel, site| {
                let test = self.connect.paired_test(&host);
                panel.child(connection::destination(site, p)).child(
                    row()
                        .pt(dp(10.))
                        .gap(dp(8.))
                        .when(!test.is_some_and(|t| t.waiting()), |e| {
                            if test.is_some_and(|t| t.active()) {
                                e.child(action(StopTest, "停止测试"))
                            } else {
                                e.child(action(TestServer, "测试连接"))
                            }
                        })
                        .when(test.is_some_and(|t| t.waiting()), |e| {
                            e.child(
                                row()
                                    .bg(rgb(p.base))
                                    .h(dp(36.))
                                    .rounded(dp(8.))
                                    .px(dp(11.))
                                    .child(text("测试连接", 14., p.quiet))
                                    .a11y_disabled(true),
                            )
                        })
                        .child(
                            text(
                                feedback.unwrap_or_else(|| "匿名测试，不上报设备信息".into()),
                                13.,
                                p.quiet,
                            )
                            .flex_1()
                            .min_w_0(),
                        ),
                )
            });
        let (message, color) = match self.health.copied {
            Some(Ok(())) => ("已复制体检摘要。", p.success),
            Some(Err(reason)) => (reason, p.danger),
            None => ("摘要不含服务器地址、账号或应用信息。", p.quiet),
        };
        body.max_w(dp(1000.))
            .when(local, |body| {
                body.child(
                    row()
                        .justify_between()
                        .flex_wrap()
                        .gap(dp(10.))
                        .child(text(message, 13., color))
                        .child(
                            row()
                                .gap(dp(10.))
                                .child(action(CopyHealth, "复制摘要"))
                                .child(action(RefreshHealth, "重新检测")),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_start()
                    .when(!side_by_side, |e| e.flex_col().items_stretch())
                    .gap(dp(14.))
                    .child(machine)
                    .child(service),
            )
    }
}
