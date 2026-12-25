use super::*;
use preferences::UiScale;

impl UiScale {
    fn target(self, id: Intent) -> Option<Self> {
        match id {
            ScaleDown => self.step(false),
            ScaleUp => self.step(true),
            ScaleReset if self != UiScale::default() => Some(UiScale::default()),
            _ => None,
        }
    }
}

impl Desktop {
    pub(crate) fn change_scale(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(scale) = self.prefs.scale.target(id) {
            self.prefs.scale = scale;
            // Layout choices are hidden below their window breakpoint.
            // Keep keyboard access when zoom crosses it from that row.
            if self.page == Page::Settings
                && [Sidebar, Split, Workbench]
                    .iter()
                    .any(|item| self.keys[*item as usize].is_focused(w))
            {
                let viewport = w.viewport_size();
                let width = viewport.width.as_f32();
                let height = viewport.height.as_f32();
                let factor = f32::from(scale.fitted(width, height)) / 100.;
                if width / factor < 950. || height / factor < 600. {
                    self.keys[Settings as usize].focus(w, cx);
                }
            }
            self.refresh_theme(w, cx, true);
        }
    }

    pub(crate) fn scale_shortcut(
        &mut self,
        e: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = &e.keystroke;
        let m = key.modifiers;
        if !m.control || m.alt || m.platform || m.function || e.prefer_character_input {
            return false;
        }
        let id = match key.key.as_str() {
            "=" | "+" => ScaleUp,
            "-" if !m.shift => ScaleDown,
            "0" if !m.shift => ScaleReset,
            _ => return false,
        };
        // Never alter a pending permission, image review or migration. A
        // shortcut must also keep keyboard focus in the current page.
        if self.ask_close
            || self.picture.open()
            || self.user.changing_avatar()
            || self.automatic.busy()
            || self.transfer.busy()
            || !w.is_window_active()
        {
            return false;
        }
        w.prevent_default();
        cx.stop_propagation();
        if !e.is_held {
            self.change_scale(id, w, cx);
        }
        true
    }

    pub(super) fn scale_control(&self, w: &Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let scale = self.prefs.scale;
        let percent = scale.percent();
        let shown = (ui_factor(w) * 100.).round() as u8;
        let button = |id: Intent, label: &'static str, title: &'static str, width| {
            if scale.target(id).is_some() {
                self.button(id, label, false, cx)
                    .border_color(rgb(p.muted))
                    .h(dp(32.))
                    .w(dp(width))
                    .px_0()
                    .justify_center()
                    .child(title)
                    .a11y_disabled(false)
                    .into_any_element()
            } else {
                row()
                    .h(dp(32.))
                    .w(dp(width))
                    .justify_center()
                    .rounded(dp(8.))
                    .bg(rgb(p.base))
                    .text_size(dp(14.))
                    .text_color(rgb(p.quiet))
                    .id(("scale-limit", id as usize))
                    // Reaching a stop must not erase the focused element or
                    // redirect repeated Enter presses to a different action.
                    .when(self.keys[id as usize].is_focused(w), |e| {
                        e.track_focus(&self.keys[id as usize])
                            .border_1()
                            .border_color(transparent_black())
                            .focus_visible(move |e| e.border_2().border_color(rgb(p.focus)))
                    })
                    .role(Role::Button)
                    .aria_label(label)
                    .child(title)
                    .a11y_disabled(true)
                    .into_any_element()
            }
        };
        let controls = row()
            .gap(dp(6.))
            .flex_none()
            .child(button(ScaleDown, "缩小界面，Ctrl 与减号", "−", 34.))
            .child(
                bold(format!("{percent}%"), 14., p.text)
                    .w(dp(50.))
                    .text_center(),
            )
            .child(button(ScaleUp, "放大界面，Ctrl 与加号", "+", 34.))
            .child(button(
                ScaleReset,
                "恢复界面缩放至 100%，Ctrl 与 0",
                "恢复 100%",
                92.,
            ));
        col()
            .gap(dp(6.))
            .w_full()
            .child(
                row()
                    .gap(dp(8.))
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .child(text("界面缩放", 14., p.text))
                    .child(controls),
            )
            .when(shown != percent, |e| {
                e.child(text(
                    format!("当前显示 {shown}%，放大窗口恢复 {percent}%。"),
                    13.,
                    p.quiet,
                ))
            })
    }
}
