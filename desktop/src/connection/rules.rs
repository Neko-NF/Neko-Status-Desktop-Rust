//! Editable only in a visible, idle window. Reviewing during consent does
//! not write anything until the user starts a grant with optional content.
mod picker;
mod program;
mod target;
use super::*;
use crate::preferences::Profile;
use picker::Picker;
use zeroize::Zeroizing;

type Picked = Result<Option<Zeroizing<String>>, &'static str>;

const PAGE: usize = 6;

pub(super) struct Editor {
    names: Vec<String>,
    picker: Option<Picker>,
    initial: Vec<String>,
    page: usize,
    save_delay: Option<Instant>,
    handles: [FocusHandle; picker::SLOTS],
    input: Entity<InputState>,
    trial: std::cell::OnceCell<Option<String>>,
    warning: Option<&'static str>,
}

impl Editor {
    // Keep saved rows in place until confirmation, including removals
    // that can still be undone. New rows share the same 64-name budget.
    fn rows(&self) -> impl Iterator<Item = &String> {
        self.initial
            .iter()
            .chain(self.names.iter().filter(|n| !self.initial.contains(n)))
    }

    fn trial(&self, current: &[String], cx: &Context<Desktop>) -> Option<String> {
        self.trial
            .get_or_init(|| {
                let input = self.input.read(cx).value();
                if !privacy::valid_rule(&input) {
                    return None;
                }
                let saved = privacy::matched_rule(&input, current);
                let draft = privacy::matched_rule(&input, &self.names);
                Some(match (saved, draft) {
                    (Some(a), Some(b)) if a != b => {
                        format!("当前按「{a}」排除。保存后改为按「{b}」排除。")
                    }
                    (Some(rule), Some(_)) => format!("已按「{rule}」排除，同名程序也受保护。"),
                    (Some(rule), None) => {
                        format!("当前按「{rule}」排除。保存后，这个程序将不再被排除。")
                    }
                    (None, Some(rule)) => format!("当前名单未匹配。保存后将按「{rule}」排除。"),
                    (None, None) => "名单未匹配这个程序。要排除它，请点击「添加」。".to_owned(),
                })
            })
            .clone()
    }

    fn retain_originals(&mut self) {
        self.trial.take();
        // Re-adding a saved executable should restore its place and
        // spelling, including any suffix tracked for import rollback.
        let mut remaining = std::mem::take(&mut self.names);
        for original in &self.initial {
            let key = original.to_lowercase();
            if let Some(i) = remaining.iter().position(|s| s.to_lowercase() == key) {
                remaining.remove(i);
                self.names.push(original.clone());
            }
        }
        self.names.append(&mut remaining);
    }

    fn finish_pick(&mut self, result: Picked) {
        self.picker = None;
        self.save_delay = Some(Instant::now());
        self.warning = match result {
            Ok(Some(mut name)) => {
                let key = privacy::exclusion_key(&name);
                let result = edit(&mut self.names, std::mem::take(&mut *name), true);
                if result.is_ok() {
                    self.retain_originals();
                }
                // Re-adding a saved row restores its original page.
                let row = self
                    .rows()
                    .position(|n| self.names.contains(n) && privacy::exclusion_key(n) == key);
                if let Some(row) = row {
                    self.page = row / PAGE;
                }
                result.err()
            }
            Ok(None) => None,
            Err(message) => Some(message),
        };
    }

    fn last_page(&self) -> usize {
        self.rows().count().saturating_sub(1) / PAGE
    }
}

impl Form {
    pub fn picking(&self) -> bool {
        self.editor.as_ref().is_some_and(|e| e.picker.is_some())
    }
    pub(super) fn editor_step(&self) -> Option<usize> {
        let editor = self.editor.as_ref()?;
        Some(match &editor.picker {
            Some(p) => 2 * p.page() + 1,
            None => 2 * editor.page,
        })
    }
    pub(super) fn poll_rules(&mut self) -> bool {
        let Some(editor) = &mut self.editor else {
            return false;
        };
        if editor
            .save_delay
            .is_some_and(|start| start.elapsed() >= Duration::from_millis(600))
        {
            editor.save_delay = None;
            return true;
        }
        editor
            .picker
            .as_mut()
            .is_some_and(|p| p.poll(&editor.names))
    }

    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }
    pub fn draft_rules(&self) -> bool {
        self.reviewed.is_some() || self.editor.is_some()
    }
    pub fn can_edit_rules(&self) -> bool {
        matches!(
            self.stage,
            Step::Closed | Step::Consent { startup: false, .. }
        )
    }
    pub fn rule_count(&self, profile: &Profile) -> String {
        if let Some(names) = &self.reviewed {
            format!("待保存排除项 · {} 个", names.len())
        } else if profile.rules_pending() {
            "名单未保存 · 请核对".into()
        } else {
            format!("已排除 {} 个应用", profile.rules.len())
        }
    }
}

fn restore_saved(names: &mut Vec<String>, original: &str) -> Result<(), &'static str> {
    // Some migrated profiles contain different spellings with the same
    // runtime match key. Undo follows the original storage equality.
    if names.len() >= 64 {
        return Err("名单已满。请先移除一项，再撤销移除。");
    }
    names.push(original.to_owned());
    if !privacy::valid_rules(names) {
        names.pop();
        return Err("名单中已有这个程序。");
    }
    Ok(())
}

fn edit(names: &mut Vec<String>, name: String, add: bool) -> Result<(), &'static str> {
    if !privacy::valid_rules(std::slice::from_ref(&name)) {
        return Err("填写文件名和 .exe 后缀，不含路径，最多 128 个字符。");
    }
    if add {
        if names.len() >= 64 {
            return Err("最多可排除 64 个程序。");
        }
        let key = privacy::exclusion_key(&name);
        if names.iter().any(|s| privacy::exclusion_key(s) == key) {
            return Err("名单中已有这个程序。");
        }
        names.push(name);
    } else {
        let exact = name.to_lowercase();
        let index = names
            .iter()
            .position(|s| s.to_lowercase() == exact)
            .ok_or("名单中未找到这个文件名。")?;
        names.remove(index);
    }
    Ok(())
}

impl Desktop {
    pub(super) fn persist_rules(
        &mut self,
        mut names: Vec<String>,
        verified: Option<device::preflight::Verified>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sharing = matches!(self.connect.stage, Step::Consent { .. });
        let preview = self.host.borrow().preview();
        let window = guard::Foreground::read(w);
        let epoch = self.connect.epoch;
        if !preview && (epoch != guard::generation() || !window.valid()) {
            self.connect.fail("请重新核对排除名单。");
            cx.notify();
            return;
        }
        let changed = names != self.profile.rules || self.profile.rules_pending();
        if changed && !preview {
            // A failed or abandoned save must still block optional sharing
            // in this resident, including after the tray reopens the window.
            self.profile.mark_rules_pending();
        }
        let focus = if sharing { Privacy } else { EditRules };
        self.keys[focus as usize].focus(w, cx);
        if !privacy::valid_rules(&names)
            || (sharing
                && !preview
                && !verified
                    .as_ref()
                    .is_some_and(|v| v.current(&self.host.borrow(), epoch)))
        {
            self.connect.fail("请重新核对排除名单。未开始上报。");
            cx.notify();
            return;
        }
        if preview {
            self.transfer.edit_sample(&self.profile.rules, &mut names);
            self.profile.rules = names;
            if sharing {
                self.checked_action(StartShare, verified, None, w, cx);
            } else {
                self.connect.error = None;
            }
            cx.notify();
            return;
        }
        let source = verified.as_ref().map(|v| (epoch, v.deadline()));
        self.with_settings_edit(
            changed,
            focus,
            source,
            w,
            cx,
            move |profile, live| {
                if changed {
                    profile.save_rules(names, live)
                } else if profile.current() && live() {
                    Ok(())
                } else {
                    Err("本机名单已变化。请重新核对。")
                }
            },
            move |s, result, w, cx| {
                if result.is_err()
                    || !window.valid()
                    || epoch != guard::generation()
                    || (sharing
                        && !verified
                            .as_ref()
                            .is_some_and(|v| v.current(&s.host.borrow(), epoch)))
                {
                    s.connect
                        .fail(if result.is_err() && s.automatic.configured() {
                            "请先核对并清除本机启动授权，再保存排除名单。未开始上报。"
                        } else if sharing {
                            "无法确认名单已保存。未开始上报，请重新核对。"
                        } else {
                            "保存未完成。请重开窗口核对本机名单，补全后重新保存。"
                        });
                    return;
                }
                if changed {
                    s.profile.confirm_rules();
                }
                if sharing {
                    s.checked_action(StartShare, verified, None, w, cx);
                } else {
                    s.connect.error = None;
                }
            },
        );
    }

    pub(crate) fn rule_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Privacy
            || self.storage_unavailable()
            || self.rehearse
            || !self.connect.can_edit_rules()
            || !w.is_window_active()
            || !w.is_visible()
            || self.host.borrow().snapshot().active
        {
            return;
        }
        let epoch = guard::generation();
        if self.connect.busy() && self.connect.epoch != epoch {
            self.connect.fail("系统会话已改变，请重新操作。");
            self.keys[Privacy as usize].focus(w, cx);
            cx.notify();
            return;
        }
        if id == EditRules && !self.connect.editing() {
            let input = field(
                "输入文件名试算，例如 Notes.exe",
                false,
                String::new(),
                w,
                cx,
            );
            cx.subscribe_in(&input, w, |s, field, event: &InputEvent, w, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(editor) = s.connect.editor.as_mut().filter(|e| e.input == *field) {
                        editor.trial.take();
                        editor.warning = None;
                        cx.notify();
                    }
                    return;
                }
                if matches!(event, InputEvent::PressEnter { .. })
                    && s.connect
                        .editor
                        .as_ref()
                        .is_some_and(|e| e.picker.is_none() && e.input == *field)
                    && !field.read(cx).value().is_empty()
                {
                    s.rule_action(AddRule, w, cx);
                }
            })
            .detach();
            input.update(cx, |v, cx| v.focus(w, cx));
            self.connect.epoch = epoch;
            let names = self
                .connect
                .reviewed
                .as_ref()
                .unwrap_or(&self.profile.rules)
                .clone();
            self.connect.editor = Some(Editor {
                picker: None,
                initial: names.clone(),
                trial: Default::default(),
                page: 0,
                save_delay: None,
                handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
                input,
                names,
                warning: None,
            });
            self.watch_form(w, cx);
            cx.notify();
            return;
        }
        if matches!(
            id,
            PickApps | PickPresets | PickProgram | CancelPicker | AddSelected | PrevApps | NextApps
        ) {
            self.pick_action(id, w, cx);
            return;
        }
        if self.connect.picking()
            || (id == SaveRules
                && self
                    .connect
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.save_delay.is_some()))
        {
            return;
        }
        let Some(mut editor) = self.connect.editor.take() else {
            return;
        };
        let value = editor.input.read(cx).value().to_string();
        match id {
            PrevRules | NextRules => {
                editor.page = if id == NextRules {
                    (editor.page + 1).min(editor.last_page())
                } else {
                    editor.page.saturating_sub(1)
                };
                editor.handles[0].focus(w, cx);
                self.connect.editor = Some(editor);
            }
            AddRule | DropRule => {
                editor.warning = edit(&mut editor.names, value, id == AddRule).err();
                if editor.warning.is_none() {
                    editor.retain_originals();
                    editor.page = editor.last_page();
                }
                editor.input.update(cx, |v, cx| {
                    if editor.warning.is_none() {
                        v.set_value("", w, cx);
                    }
                    v.focus(w, cx);
                });
                self.connect.editor = Some(editor);
            }
            SaveRules if !value.is_empty() => {
                editor.warning = Some("输入尚未处理。请先添加、移除或清空后重新核对。");
                editor.input.update(cx, |v, cx| v.focus(w, cx));
                self.connect.editor = Some(editor);
            }
            SaveRules | CloseRules => {
                if id == SaveRules {
                    if let Step::Consent { since, .. } = &mut self.connect.stage {
                        self.connect.reviewed = Some(editor.names);
                        *since = Some(Instant::now());
                    } else {
                        return self.persist_rules(editor.names, None, w, cx);
                    }
                }
                self.keys[EditRules as usize].focus(w, cx);
            }
            _ => self.connect.editor = Some(editor),
        }
        cx.notify();
    }

    fn toggle_rule(&mut self, name: &str, restore: bool, w: &mut Window, cx: &mut Context<Self>) {
        if !w.is_visible()
            || !w.is_window_active()
            || self.page != Page::Privacy
            || self.host.borrow().snapshot().active
            || self.storage_unavailable()
            || self.connect.epoch != guard::generation()
            || self.connect.picking()
        {
            return;
        }
        let Some(editor) = &mut self.connect.editor else {
            return;
        };
        if restore && !editor.initial.iter().any(|n| n == name) {
            return;
        }
        editor.warning = if restore {
            restore_saved(&mut editor.names, name).err()
        } else {
            edit(&mut editor.names, name.to_owned(), false).err()
        };
        if !restore
            && editor.warning.is_none()
            && !editor.initial.iter().any(|original| original == name)
            && editor.handles.iter().any(|key| key.is_focused(w))
        {
            self.keys[AddRule as usize].focus(w, cx);
        }
        editor.retain_originals();
        editor.page = editor.page.min(editor.last_page());
        if editor.input.read(cx).value().to_lowercase() == name.to_lowercase()
            && editor.warning.is_none()
        {
            editor.input.update(cx, |v, cx| v.set_value("", w, cx));
        }
        cx.notify();
    }

    pub(crate) fn rule_panel(&self, panel: Div, cx: &Context<Self>) -> Div {
        let Some(editor) = &self.connect.editor else {
            return panel;
        };
        let panel = panel
            .capture_any_mouse_up(cx.listener(Self::finish_target))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_target));
        if let Some(picker) = &editor.picker {
            return self.picker_panel(panel, picker, &editor.handles, cx);
        }
        let p = self.ink;
        let consent = matches!(self.connect.stage, Step::Consent { .. });
        let button = |id, name: &'static str| {
            self.button(id, name, false, cx)
                .when(id == AddRule, |e| e.border_color(rgb(p.muted)))
                .when(id == DropRule, |e| e.text_color(rgb(p.danger)))
                .child(name)
                .a11y_disabled(false)
        };
        let mut panel = panel
            .child(
                row()
                    .gap(dp(8.))
                    .child(Icon::Shield.draw(p.accent, 20.))
                    .child(bold("隐私规则", 17., p.text)),
            )
            .child(text(
                "按文件名排除同名程序。前台应用被排除时，不分享应用名、标题或截图。主屏上有它的其他窗口时也会跳过截图。",
                14.,
                p.quiet,
            ))
            .child(text(
                if self.host.borrow().preview() {
                    "演示仅在当前窗口生效，请使用示例文件名。"
                } else if consent && self.automatic.configured() {
                    "开始上报时才保存名单。若已开启「启动后上报」，修改名单后需重新授权。"
                } else if consent {
                    "确认名单只更新草稿，开始上报可选内容时才保存。"
                } else if self.automatic.configured() {
                    "若已开启「启动后上报」，保存更改时会先关闭。核对名单后可重新授权。"
                } else {
                    "保存在本机，设置不会开启上报。"
                },
                13.,
                p.quiet,
            ))
            .child(Input::new(&editor.input).aria_label("程序文件名，输入完整文件名即可试算"))
            .when_some(editor.trial(&self.profile.rules, cx), |e, result| {
                e.child(text(result, 14., p.text))
            })
            .child(
                row()
                    .flex_wrap()
                    .gap(dp(6.))
                    .child(button(AddRule, "添加"))
                    .when(editor.names.iter().any(|n|n.to_lowercase()==editor.input.read(cx).value().to_lowercase()), |e|e.child(button(DropRule, "移除")))
                    .child(button(PickPresets, "快捷添加"))
                    .when(program::supported(self.host.borrow().preview()), |e| {
                        e.child(button(PickProgram, "选择程序"))
                    })
                    .when(!self.host.borrow().preview() || flag("--demo"), |e| {
                        e.child(button(PickApps, "从窗口选择"))
                    })
                    .when(program::supported(self.host.borrow().preview()), |e| {
                        e.child(self.target_handle(cx))
                    }),
            )
            .when_some(editor.warning, |e, s| e.child(text(s, 14., p.danger)))
            .child(div().h(px(1.)).bg(rgb(p.line)))
            .child(bold(
                format!("排除名单 · {} / 64", editor.names.len()),
                14.,
                p.text,
            ));
        if editor.initial.is_empty() && editor.names.is_empty() {
            panel = panel.child(text("当前没有排除项。", 14., p.quiet));
        }
        for (i, name) in editor
            .rows()
            .skip(editor.page * PAGE)
            .take(PAGE)
            .enumerate()
        {
            let restore = !editor.names.contains(name);
            let action = if restore { "撤销移除" } else { "移除" };
            let key = name.clone();
            let control = row()
                .id(("rule-action", i))
                .flex_none()
                .h(dp(32.))
                .px(dp(9.))
                .rounded(dp(6.))
                .role(Role::Button)
                .aria_label(format!("{action} {name}"))
                .track_focus(&editor.handles[i])
                .cursor_pointer()
                .hover(move |e| e.bg(rgb(p.selected)))
                .focus_visible(move |e| {
                    e.shadow(vec![
                        BoxShadow::new(px(0.), px(0.), rgb(p.focus).into()).spread_radius(px(2.)),
                    ])
                })
                .child(text(action, 14., if restore { p.accent } else { p.danger }))
                .on_click(cx.listener(move |s, _, w, cx| s.toggle_rule(&key, restore, w, cx)))
                .a11y_disabled(false);
            panel = panel.child(
                row()
                    .w_full()
                    .p(dp(5.))
                    .pl(dp(10.))
                    .gap(dp(6.))
                    .rounded(dp(8.))
                    .bg(rgb(p.base))
                    .child(
                        col()
                            .flex_1()
                            .when(restore, |e| e.opacity(0.65))
                            .child(destination(name, p)),
                    )
                    .child(control),
            );
        }
        let last = editor.last_page();
        if last > 0 {
            panel = panel.child(
                row()
                    .gap(dp(6.))
                    .flex_wrap()
                    .when(editor.page > 0, |e| e.child(button(PrevRules, "上一页")))
                    .child(text(
                        format!("{} / {}", editor.page + 1, last + 1),
                        14.,
                        p.quiet,
                    ))
                    .when(editor.page < last, |e| e.child(button(NextRules, "下一页"))),
            );
        }
        let label = if consent {
            "确认名单并返回"
        } else {
            "保存名单"
        };
        panel.child(
            row()
                .gap(dp(8.))
                .flex_wrap()
                .child(button(CloseRules, "放弃修改"))
                .when_else(
                    editor.save_delay.is_none(),
                    |e| e.child(button(SaveRules, label)),
                    |e| {
                        e.child(
                            row()
                                .h(dp(36.))
                                .px(dp(12.))
                                .rounded(dp(8.))
                                .bg(rgb(p.base))
                                .id("rules-wait")
                                .role(Role::Button)
                                .aria_label(label)
                                .child(text(label, 14., p.quiet))
                                .a11y_disabled(true),
                        )
                    },
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Form, Step, edit, privacy, restore_saved};
    #[test]
    fn startup_uses_only_the_already_saved_exclusions() {
        for startup in [true, false] {
            let form = Form {
                stage: Step::Consent {
                    startup,
                    base: true,
                    optional: privacy::Scope::default(),
                    minutes: 15,
                    since: None,
                },
                ..Default::default()
            };
            assert_eq!(form.can_edit_rules(), !startup);
        }
    }

    #[test]
    fn can_restore_the_original_spelling_next_to_a_legacy_alias() {
        let mut names = vec!["Cafe\u{301}.exe".into()];
        restore_saved(&mut names, "Café.exe").unwrap();
        assert_eq!(names, ["Cafe\u{301}.exe", "Café.exe"]);
        assert!(restore_saved(&mut names, "CAFÉ.exe").is_err());
        assert_eq!(names.len(), 2);
        let mut full: Vec<_> = (0..64).map(|i| format!("{i}.exe")).collect();
        assert!(restore_saved(&mut full, "last.exe").is_err());
        assert_eq!(full.len(), 64);
    }
    #[test]
    fn never_replace_or_remove_similar_exclusions_implicitly() {
        let mut names = vec!["Café.exe".to_string()];
        for input in [
            "Cafe\u{301}.exe",
            "CAFÉ.exe",
            "C:\\test.exe",
            "solo",
            "\u{202e}edit.exe",
        ] {
            assert!(edit(&mut names, input.into(), true).is_err());
        }
        assert!(edit(&mut names, "Cafe\u{301}.exe".into(), false).is_err());
        assert_eq!(names, ["Café.exe"]);
        edit(&mut names, "CAFÉ.EXE".into(), false).unwrap();
        assert!(names.is_empty());
    }
}
