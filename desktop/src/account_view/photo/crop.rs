use super::*;

impl Draft {
    fn zoom(&mut self, delta: i16) {
        self.crop.zoom = self.crop.zoom.saturating_add_signed(delta).clamp(100, 320);
    }
}

impl Desktop {
    // Coalesce drag updates. Only one PNG is encoded at a time, and an
    // old or intermediate crop must never enable the save button.
    pub(super) fn render_avatar(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &mut self.user.avatar else {
            return;
        };
        let Phase::Crop(draft) = &edit.phase else {
            return;
        };
        if draft.applied {
            return;
        }
        edit.enabled = false;
        cx.notify();
        if edit.work.is_some() || draft.frame.as_ref().is_some_and(|f| f.crop == draft.crop) {
            return;
        }
        let source = draft.source.clone();
        let crop = draft.crop;
        let id = edit.id;
        let generation = guard::generation();
        let work = cx
            .background_executor()
            .spawn(async move { source.preview(crop) });
        edit.work = Some(cx.spawn_in(w, async move |weak, cx| {
            let result = work.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if s.user.avatar.as_ref().is_none_or(|edit| edit.id != id) {
                    return;
                }
                if generation != guard::generation() || !s.avatar_focused(w) {
                    s.close_account(cx);
                    return;
                }
                let Some(edit) = &mut s.user.avatar else {
                    return;
                };
                edit.work = None;
                let Phase::Crop(draft) = &mut edit.phase else {
                    return;
                };
                if draft.crop != crop {
                    s.render_avatar(w, cx);
                    return;
                }
                let Ok(png) = result else {
                    s.photo_error(FAILED, w, cx);
                    return;
                };
                let Some(image) = image(png.pixels_bgra()) else {
                    s.photo_error(FAILED, w, cx);
                    return;
                };
                if let Some(old) = draft.frame.replace(Frame {
                    image,
                    png,
                    crop,
                    painted: Default::default(),
                }) {
                    let _ = w.drop_image(old.image);
                }
                cx.notify();
            });
        }));
    }

    fn modify_avatar(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        mutate: impl FnOnce(&mut Draft),
    ) -> bool {
        if self.user.avatar.is_none() || !self.avatar_focused(w) {
            return false;
        }
        let Some(edit) = &mut self.user.avatar else {
            return false;
        };
        let Phase::Crop(draft) = &mut edit.phase else {
            return false;
        };
        if draft.applied {
            return false;
        }
        let before = draft.crop;
        mutate(draft);
        if before != draft.crop {
            self.render_avatar(w, cx);
        }
        true
    }

    pub(super) fn crop_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        self.modify_avatar(w, cx, |draft| {
            draft.drag = None;
            match id {
                ResetAvatar => draft.crop = Crop::default(),
                RotateAvatar => {
                    let crop = &mut draft.crop;
                    (crop.x, crop.y) = (-crop.y, crop.x);
                    crop.turns = (crop.turns + 1) % 4;
                }
                ZoomInAvatar => draft.zoom(20),
                ZoomOutAvatar => draft.zoom(-20),
                _ => {}
            }
        });
    }

    pub(crate) fn avatar_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let delta = match key {
            "left" => [-12., 0.],
            "right" => [12., 0.],
            "up" => [0., -12.],
            "down" => [0., 12.],
            _ => return false,
        };
        self.modify_avatar(w, cx, |draft| {
            draft.crop = draft.source.pan(draft.crop, delta, SIDE as f32);
        })
    }

    pub(super) fn avatar_drag_start(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modify_avatar(w, cx, |d| d.drag = Some((e.position, d.crop))) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub(super) fn avatar_drag_end(
        &mut self,
        _: &MouseUpEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modify_avatar(w, cx, |d| d.drag = None) {
            cx.notify();
        }
    }

    pub(super) fn avatar_drag(
        &mut self,
        e: &MouseMoveEvent,
        side: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !e.dragging() {
            return;
        }
        self.modify_avatar(w, cx, |d| {
            if let Some((start, crop)) = d.drag {
                let delta = e.position - start;
                d.crop = d.source.pan(crop, [delta.x.into(), delta.y.into()], side);
            }
        });
    }

    pub(super) fn scroll_avatar(
        &mut self,
        e: &ScrollEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lines: f32 = e.delta.pixel_delta(px(40.)).y.into();
        if self.modify_avatar(w, cx, |draft| {
            draft.drag = None;
            draft.zoom((lines / 3.).round().clamp(-40., 40.) as i16);
        }) {
            cx.stop_propagation();
        }
    }
}
