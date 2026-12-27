use super::*;

impl Desktop {
    pub(crate) fn picture_entry(&self, panel: Div, active: bool, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let detail = if active {
            "暂停上报后可单独截取清晰图。"
        } else if self.profile.rules_pending() {
            "请在隐私规则中核对并重新保存排除名单。"
        } else if self.connect.draft_rules() {
            "请先保存或取消排除名单的修改。"
        } else if self.save_failed || self.storage_unavailable() {
            "请先恢复本机设置。"
        } else if !guard::monitor_ready() {
            "正在等待 Windows 会话服务。"
        } else {
            "先在本机预览，确认后才发送。"
        };
        panel.child(div().w_full().h(px(1.)).bg(rgb(p.line))).child(
            row()
                .gap(dp(10.))
                .w_full()
                .flex_wrap()
                .justify_between()
                .child(
                    col()
                        .gap(dp(5.))
                        .child(bold("清晰截图", 15., p.text))
                        .child(text(detail, 13., p.quiet)),
                )
                .when(self.ready_for_picture(), |e| {
                    e.child(
                        self.button(OpenPicture, "立即截图", false, cx)
                            .border_color(rgb(p.muted))
                            .child(Icon::Monitor.draw(p.text, 17.))
                            .child("立即截图")
                            .a11y_disabled(false),
                    )
                }),
        )
    }

    fn picture_button(&self, id: Intent, label: &'static str, cx: &Context<Self>) -> AnyElement {
        self.button(id, label, false, cx)
            .border_color(rgb(self.ink.muted))
            .child(label)
            .a11y_disabled(false)
            .into_any_element()
    }

    fn picture_title(&self, label: &'static str) -> Div {
        row()
            .gap(dp(9.))
            .child(Icon::Monitor.draw(self.ink.accent, 20.))
            .child(bold(label, 18., self.ink.text))
    }

    pub(crate) fn picture_view(
        &self,
        body: Div,
        panel: Div,
        w: &Window,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let note = |label| text(label, 14., p.quiet);
        let cancel = |label| self.picture_button(CancelPicture, label, cx);
        let content = match &self.picture.step {
            Step::Choose => panel
                .child(self.picture_title("立即截图"))
                .child(text(
                    "将截取整个主屏幕。请先收起不想分享的窗口和通知。",
                    14.,
                    p.warning,
                ))
                .child(note(
                    "Neko 会最小化。截图前切回 Neko 即可取消。主屏上有已排除的应用时会跳过截图。",
                ))
                .child(text(self.connect.rule_count(&self.profile), 14., p.text))
                .child(
                    controls()
                        .child(cancel("取消"))
                        .child(self.picture_button(PictureLater, "3 秒后截图", cx))
                        .child(self.picture_button(PictureKey, "使用快捷键", cx)),
                )
                .child(note("选择快捷键后，请在 15 秒内按 Ctrl+Shift+F8。"))
                .child(note("截图后请在 15 秒内切回 Neko。离开预览会丢弃截图。"))
                .when(self.target().is_none(), |e| {
                    e.child(note("当前未配对，只能在本机预览。"))
                }),
            Step::Preparing(..) | Step::Inspecting(..) => panel
                .child(self.picture_title("正在核对排除名单"))
                .child(controls().child(cancel(if self.picture.preparing() {
                    "取消截图"
                } else {
                    "丢弃截图"
                }))),
            Step::Capture(_) | Step::Restoring { .. } => panel
                .child(self.picture_title("主屏截图"))
                .child(note(
                    if matches!(self.picture.step, Step::Restoring { .. }) {
                        "请在 15 秒内切回 Neko 查看结果。"
                    } else {
                        "准备截图…"
                    },
                ))
                .child(controls().child(cancel("取消截图"))),
            Step::Review(view) => self.review_picture(panel, view, w, cx),
            Step::Checking(..) => panel
                .child(self.picture_title("正在核对设备和排除名单"))
                .child(note("截图尚未发出。"))
                .child(controls().child(cancel("停止发送"))),
            Step::Sending(..) => {
                let report = self.host.borrow().snapshot();
                panel
                    .child(self.picture_title("正在发送截图"))
                    .when(report.active, |e| {
                        e.child(text(
                            format!("{} · {}", report.status, report.detail),
                            14.,
                            p.text,
                        ))
                    })
                    .child(note("停止后，已发出的图片仍可能送达。"))
                    .child(controls().child(cancel("停止发送")))
            }
            Step::Done(reply) => panel
                .child(self.picture_title(if reply.stored {
                    "截图已发送"
                } else {
                    "主屏截图"
                }))
                .child(text(
                    reply.message,
                    14.,
                    if reply.stored { p.success } else { p.warning },
                ))
                .child(controls().child(cancel("返回隐私"))),
            Step::Closed => panel,
        };
        body.max_w(dp(900.)).child(content)
    }

    fn review_picture(&self, panel: Div, view: &Preview, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let (width, height) = view.frame.size();
        let factor = ui_factor(w);
        let h = (w.viewport_size().height.as_f32() - 406. * factor).clamp(124., 500. * factor);
        let detail = format!(
            "{width} × {height}  ·  {} 秒后丢弃",
            view.start.remaining(SECONDS)
        );
        let mut panel = panel
            .child(
                controls()
                    .justify_between()
                    .child(self.picture_title("截图预览"))
                    .child(text(detail, 13., p.quiet)),
            )
            .child(
                // The entry button is absent throughout review. Its focus
                // handle now anchors the image, above the scrollable actions.
                view.image(h, self.picture.epoch, p)
                    .id("picture-review-image")
                    .track_focus(&self.keys[OpenPicture as usize])
                    .role(Role::Image)
                    .aria_label("截图预览")
                    .focus_visible(move |e| {
                        e.shadow(vec![
                            BoxShadow::new(px(0.), px(0.), rgb(p.focus).into())
                                .spread_radius(px(2.)),
                        ])
                    }),
            );
        view.confirm_area.set(None);
        let mut actions = controls().child(self.picture_button(CancelPicture, "丢弃截图", cx));
        if view.zoom || (view.zoomable.get() && view.reviewed() && view.confirm.is_none()) {
            let label = if view.zoom {
                "查看全图"
            } else {
                "放大查看"
            };
            actions = actions.child(self.picture_button(ZoomPicture, label, cx));
        }
        if let Some((_, site)) = &self.picture.recipient {
            panel = panel
                .child(connection::destination(site, p))
                .child(text("先用设备指纹核对配对。随图发送在线或离开状态、电量、充电与屏幕状态、版本和会话标识。", 13., p.quiet))
                .child(text("截图可能含应用名和窗口标题。拿到链接的人也可能看到，停发不会删除图片。", 14., p.warning));
            if let Some(message) = view.blocked {
                panel = panel.child(text(message, 14., p.warning));
            }
            if view.confirm.is_some() {
                actions = actions.child(self.picture_button(BackToPicture, "返回预览", cx));
                if view.can_send() {
                    let area = view.confirm_area.clone();
                    let visible = canvas(
                        |_, _, _| (),
                        move |bounds, _, w, _| {
                            let full = action_visible(bounds, w.content_mask().bounds);
                            area.set(full.then(|| guard::PaintedArea::read(bounds, w)));
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full();
                    actions = actions.child(
                        self.button(ConfirmPicture, "确认发送一次", false, cx)
                            .relative()
                            .child("确认发送一次")
                            .child(visible)
                            .a11y_disabled(false),
                    );
                } else {
                    actions = actions.child(text("确认发送一次", 14., p.quiet).a11y_disabled(true));
                }
            } else if view.reviewed() && !view.zoom {
                actions = actions.child(self.picture_button(SendPicture, "发送截图", cx));
            } else if !view.zoom {
                let hint = match view.visibility.get() {
                    Visibility::ScreenUnavailable => "暂时无法确认屏幕已点亮，请稍候",
                    Visibility::Clipped => "向上滚动，查看完整截图",
                    Visibility::Obscured => "请让截图完整显示在同一屏幕上，移开遮挡的窗口",
                    _ => "请先查看完整截图",
                };
                actions = actions.child(text(hint, 14., p.quiet));
            }
        } else {
            panel = panel.child(text(
                "仅本机预览。配对后可重新截图并选择发送。",
                14.,
                p.quiet,
            ));
        }
        panel.child(actions)
    }
}

fn controls() -> Div {
    row().gap(dp(8.)).flex_wrap().w_full()
}

impl Preview {
    fn image(&self, height: f32, epoch: u64, p: Ink) -> Div {
        let display = self.display.clone();
        let visibility = self.visibility.clone();
        let area = self.area.clone();
        let zoomable = self.zoomable.clone();
        let (width, height_px) = self.frame.size();
        // GPUI may skip this canvas when a scroll moves it completely out of view.
        area.set(None);
        let picture = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if epoch != guard::generation()
                    || !window.is_visible()
                    || !window.is_window_active()
                    || !trigger::preview_allowed(guard::Foreground::read(window))
                {
                    visibility.set(Visibility::Failed);
                    return;
                }
                let image = ObjectFit::Contain.get_bounds(bounds, display.size(0));
                // Use the actual painted size, including sidebar and panel insets.
                zoomable.set(
                    image.size.width < px(width as f32) || image.size.height < px(height_px as f32),
                );
                let visible = image.intersect(&window.content_mask().bounds);
                let full = visible.size.width > px(2.)
                    && visible.size.height > px(2.)
                    && visible.size.width + px(0.5) >= image.size.width
                    && visible.size.height + px(0.5) >= image.size.height;
                if window
                    .paint_image(bounds, image, Default::default(), display, 0, false)
                    .is_err()
                {
                    visibility.set(Visibility::Failed);
                } else {
                    area.set(full.then(|| guard::PaintedArea::read(image, window)));
                    visibility.set(visibility.get().paint(full));
                }
            },
        )
        .flex_none();
        let area = div().w_full().h(px(height)).flex_none().bg(rgb(p.base));
        if self.zoom {
            let (w, h) = self.frame.size();
            area.child(
                div()
                    .size_full()
                    .overflow_scrollbar()
                    .id("original-picture")
                    .child(picture.w(px(w as f32)).h(px(h as f32))),
            )
        } else {
            area.child(picture.size_full())
        }
    }
}
