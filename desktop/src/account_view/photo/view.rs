use super::*;

fn photo_canvas(
    image: Arc<RenderImage>,
    flag: Option<Painted>,
    generation: u64,
    side: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, w, _| {
            if !w.is_window_active() || !w.is_visible() || generation != guard::generation() {
                return;
            }
            let area = bounds.intersect(&w.content_mask().bounds);
            let expected = side * ui_factor(w);
            let full = area.size.width + px(0.5) >= px(expected)
                && area.size.height + px(0.5) >= px(expected);
            let ok = w
                .paint_image(bounds, bounds, Default::default(), image, 0, false)
                .is_ok();
            if let Some(flag) = flag {
                if !ok {
                    flag.set(Some(Err(())));
                } else if full && flag.get().is_none() {
                    flag.set(Some(Ok(Instant::now())));
                }
            }
        },
    )
    .size(dp(side))
    .flex_none()
}

impl Desktop {
    pub(in crate::account_view) fn hidden_drop_target(
        &self,
        panel: Div,
        cx: &Context<Self>,
    ) -> Div {
        let panel = panel.min_h(dp(260.)).justify_center().items_center();
        if let Some(edit) = self.user.avatar.as_ref()
            && matches!(edit.phase, Phase::Pending(_))
        {
            return panel
                .child(bold("已选择一张图片", 18., self.ink.text))
                .child(
                    row()
                        .flex_wrap()
                        .gap(dp(8.))
                        .child(self.account_button(CancelAccount, "取消", cx))
                        .when_else(
                            edit.enabled && edit.ready(),
                            |e| {
                                e.child(
                                    self.button(ChooseAvatar, "继续预览", false, cx)
                                        .border_color(rgb(self.ink.accent))
                                        .text_color(rgb(self.ink.accent))
                                        .child("继续预览")
                                        .a11y_disabled(false),
                                )
                            },
                            |e| {
                                e.child(
                                    text("继续预览", 14., self.ink.quiet)
                                        .px(dp(12.))
                                        .a11y_disabled(true),
                                )
                            },
                        ),
                );
        }
        #[cfg(windows)]
        let panel = panel.capture_key_down(cx.listener(Self::paste_avatar));
        panel
            .child(bold("拖入一张本机图片", 18., self.ink.text))
            .when_some(self.user.warning, |panel, warning| {
                panel.child(text(warning, 14., self.ink.danger))
            })
            .child(text(
                if cfg!(windows) {
                    "也可按 Ctrl+V 粘贴图片。保存前不会上传。"
                } else {
                    "账号信息已隐藏。选择后可先在本机预览。"
                },
                14.,
                self.ink.quiet,
            ))
            .child(
                row()
                    .flex_wrap()
                    .gap(dp(8.))
                    .child(
                        self.button(ChooseAvatar, "选择图片", false, cx)
                            .border_color(rgb(self.ink.muted))
                            .child("选择图片")
                            .a11y_disabled(false),
                    )
                    .child(self.account_button(CancelAccount, "取消", cx)),
            )
            .on_drop(cx.listener(Self::drop_avatar))
    }

    pub(in crate::account_view) fn current_avatar(&self, side: f32) -> Div {
        let p = self.ink;
        let tile = row()
            .size(dp(side))
            .flex_none()
            .justify_center()
            .rounded_full()
            .bg(rgb(p.base));
        if let Some(image) = self.user.icon.as_ref() {
            tile.child(photo_canvas(image.clone(), None, self.user.epoch, side))
        } else {
            tile.child(Icon::Account.draw(p.accent, side / 2.))
        }
    }

    fn frame_area(&self, draft: &Draft, side: f32, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.ink;
        let tile = row()
            .id("avatar-crop")
            .flex_none()
            .size(dp(side))
            .rounded_full()
            .justify_center()
            .bg(rgb(p.base))
            .aria_label(if draft.applied {
                "待保存的头像"
            } else {
                "头像预览。拖动或用方向键移动，滚轮缩放。"
            });
        let tile = if let Some(frame) = &draft.frame {
            tile.child(photo_canvas(
                frame.image.clone(),
                Some(frame.painted.clone()),
                self.user.epoch,
                side,
            ))
        } else {
            tile.child(text("正在预览…", 14., p.quiet))
        };
        tile.when(!draft.applied, |e| {
            e.cursor(if draft.drag.is_some() {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::OpenHand
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::avatar_drag_start))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::avatar_drag_end))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::avatar_drag_end))
            .on_mouse_move(
                cx.listener(move |s, e, w, cx| s.avatar_drag(e, side * ui_factor(w), w, cx)),
            )
            .on_scroll(cx.listener(Self::scroll_avatar))
        })
    }

    pub(in crate::account_view) fn avatar_view(
        &self,
        panel: Div,
        edit: &EditSession,
        who: account::Identity<'_>,
        narrow: bool,
        tall: f32,
        cx: &Context<Self>,
    ) -> Div {
        let short = edit.short_crop(tall);
        let p = self.ink;
        let button = |id, label: &'static str| {
            self.button(id, label, false, cx)
                .when(!matches!(id, CancelAccount | RemoveAvatar), |e| {
                    e.border_color(rgb(p.muted))
                })
                .when(id == RemoveAvatar, |e| e.text_color(rgb(p.danger)))
                .when(
                    id == ChooseAvatar && matches!(edit.phase, Phase::Choose),
                    |e| e.border_color(rgb(p.accent)).text_color(rgb(p.accent)),
                )
                .child(label)
                .a11y_disabled(false)
        };
        let note = |s| text(s, 14., p.quiet);
        let actions = || row().gap(dp(8.)).flex_wrap();
        let seconds = Operation::Edit
            .seconds(who.site)
            .max(Operation::Me.seconds(who.site));
        let primary = |id, label: &'static str| {
            let wait = if id == ConfirmAccount { seconds } else { 0 };
            let control = if edit.enabled && edit.ready() {
                if wait == 0 {
                    return row()
                        .flex_none()
                        .when(narrow, |e| e.py(dp(4.)))
                        .child(
                            self.button(id, label, false, cx)
                                .w(dp(116.))
                                .justify_center()
                                .child(label),
                        )
                        .a11y_disabled(false)
                        .into_any_element();
                }
                self.submit_when_ready(id, label, wait, cx)
                    .into_any_element()
            } else {
                row()
                    .h(dp(36.))
                    .w(dp(116.))
                    .justify_center()
                    .rounded(dp(8.))
                    .bg(rgb(p.base))
                    .id("avatar-not-ready")
                    .role(Role::Button)
                    .aria_label(label)
                    .child(text(label, 14., p.quiet))
                    .a11y_disabled(true)
                    .into_any_element()
            };
            row()
                .flex_none()
                .when(narrow, |e| e.py(dp(4.)))
                .child(control)
                .into_any_element()
        };
        #[cfg(windows)]
        let panel = panel.when(matches!(edit.phase, Phase::Choose), |panel| {
            panel.capture_key_down(cx.listener(Self::paste_avatar))
        });
        let heading = |title| {
            if short {
                panel.py(dp(10.)).gap(dp(6.))
            } else {
                panel.child(bold(title, 19., p.text))
            }
        };
        let identity = || {
            let name = who.profile.map_or("", |p| p.username.as_str());
            col()
                .gap(dp(5.))
                .w_full()
                .child(connection::destination(
                    &format!("{name}  ·  UID {}", who.uid),
                    p,
                ))
                .child(connection::destination(who.site, p))
        };
        match &edit.phase {
            Phase::DropTarget | Phase::Pending(_) => heading("选择图片"),
            Phase::Choose => heading("更换头像")
                .child(identity())
                .child(
                    col()
                        .items_center()
                        .w_full()
                        .p(dp(18.))
                        .gap(dp(12.))
                        .bg(rgb(p.base))
                        .border_1()
                        .border_color(rgb(p.line))
                        .rounded(dp(12.))
                        .child(self.current_avatar(88.))
                        .when(
                            matches!(edit.previous, Stamp::Set(_)) && self.user.icon.is_none(),
                            |e| e.child(note("已设置头像，当前图片无法预览。")),
                        )
                        .child(
                            actions()
                                .child(button(ChooseAvatar, "选择图片"))
                                .child(note(if cfg!(windows) {
                                    "或拖入图片、按 Ctrl+V 粘贴"
                                } else {
                                    "或拖入一张图片"
                                })),
                        )
                        .child(note(
                            "PNG、JPG、WebP、GIF 或 BMP，最大 16 MB。动图仅用第一帧。",
                        ))
                        .on_drop(cx.listener(Self::drop_avatar)),
                )
                .child(note("选好后可调整和预览。保存前不会上传。"))
                .child(
                    actions()
                        .child(button(CancelAccount, "取消"))
                        .when(matches!(edit.previous, Stamp::Set(_)), |e| {
                            e.child(button(RemoveAvatar, "移除头像"))
                        }),
                ),
            Phase::Picking | Phase::Loading { .. } => {
                heading(if matches!(edit.phase, Phase::Picking) {
                    "选择图片"
                } else {
                    "正在打开图片…"
                })
                .child(actions().child(button(CancelAccount, "取消")))
            }
            Phase::Removing(_) => heading("移除当前头像？")
                .child(identity())
                .child(note("公开头像将被移除，已缓存的图片可能稍后才会更新。"))
                .child(
                    actions()
                        .child(button(CancelAccount, "返回"))
                        .child(primary(ConfirmAccount, "确认移除")),
                ),
            Phase::Crop(draft) => {
                let title = if draft.applied {
                    "保存头像？"
                } else {
                    "调整头像"
                };
                let heading_row = || {
                    row()
                        .w_full()
                        .justify_between()
                        .child(bold(title, 18., p.text))
                        .child(button(CancelAccount, "取消"))
                };
                let mut controls = col()
                    .min_w(px(0.))
                    .flex_1()
                    .gap(dp(if short { 7. } else { 15. }))
                    .when(short && !narrow, |e| e.child(heading_row()));
                if draft.applied {
                    controls = controls
                        .child(identity())
                        .child(text("保存后，其他人可以看到这张头像。", 14., p.warning))
                        .child(
                            actions()
                                .child(button(AdjustAvatar, "返回调整"))
                                .child(primary(ConfirmAccount, "保存更改")),
                        );
                } else {
                    controls = controls
                        .child(note("拖动或用方向键移动图片，滚轮缩放。"))
                        .child(
                            actions()
                                .when_else(
                                    draft.crop.zoom > 100,
                                    |e| e.child(button(ZoomOutAvatar, "缩小")),
                                    |e| e.child(note("缩小").px(dp(12.)).a11y_disabled(true)),
                                )
                                .child(bold(format!("{}%", draft.crop.zoom), 14., p.text))
                                .when_else(
                                    draft.crop.zoom < 320,
                                    |e| e.child(button(ZoomInAvatar, "放大")),
                                    |e| e.child(note("放大").px(dp(12.)).a11y_disabled(true)),
                                ),
                        )
                        .child(
                            actions()
                                .child(button(RotateAvatar, "旋转"))
                                .child(button(ResetAvatar, "重置")),
                        )
                        .child(
                            actions()
                                .child(button(ChooseAvatar, "重新选择"))
                                .child(primary(ApplyAvatar, "应用头像")),
                        );
                }
                let content = if narrow {
                    col().items_center().gap(dp(12.))
                } else {
                    row()
                        .gap(dp(if short { 20. } else { 28. }))
                        .when(short, |e| e.items_start())
                };
                let side = if short || narrow {
                    (tall - 80.).clamp(104., 176.)
                } else {
                    256.
                };
                heading(title)
                    .when(short && narrow, |e| e.child(heading_row()))
                    .child(
                        content
                            .w_full()
                            .child(self.frame_area(draft, side, cx))
                            .child(controls),
                    )
                    .when(!short, |e| {
                        e.child(actions().child(button(CancelAccount, "取消")))
                    })
            }
        }
    }
}
