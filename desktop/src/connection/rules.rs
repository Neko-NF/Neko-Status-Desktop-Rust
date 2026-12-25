//! Editable only in a visible, idle window. Reviewing during consent does
//! not write anything until the user starts a grant with optional content.
use super::*;
use crate::preferences::Profile;

pub(super) struct Editor {
    names: Vec<String>,
    handles: [FocusHandle; 64],
    input: Entity<InputState>,
    warning: Option<&'static str>,
}

impl Form {
    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }
    pub fn can_edit_rules(&self) -> bool {
        matches!(self.stage, Step::Closed | Step::Consent { .. })
    }
    pub fn rule_count(&self, profile: &Profile) -> String {
        if let Some(names) = &self.reviewed {
            format!("待保存排除项 · {} 个", names.len())
        } else if profile.rules_pending() {
            "名单保存失败 · 请核对".into()
        } else {
            format!("已排除 {} 个应用", profile.rules.len())
        }
    }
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
    fn persist_rules(&mut self, names: Vec<String>, w: &Window) -> bool {
        if !w.is_window_active()
            || !w.is_visible()
            || self.host.borrow().snapshot().active
            || !privacy::valid_rules(&names)
            || self.connect.epoch != guard::generation()
        {
            return false;
        }
        if self.host.borrow().preview() {
            let mut names = names;
            self.transfer.edit_sample(&self.profile.rules, &mut names);
            self.profile.rules = names;
            return true;
        }
        let window = guard::Foreground::read(w);
        let epoch = self.connect.epoch;
        self.profile
            .save_rules(names, || epoch == guard::generation() && window.valid())
            .is_ok()
    }

    pub(super) fn commit_reviewed_rules(&mut self, w: &Window) -> bool {
        match self.connect.reviewed.take() {
            Some(names) => self.persist_rules(names, w),
            None => !self.profile.rules_pending(),
        }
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
            self.connect = Default::default();
            cx.notify();
            return;
        }
        if id == EditRules && !self.connect.editing() {
            let input = field("例如 Notes.exe", false, String::new(), w, cx);
            input.update(cx, |v, cx| v.focus(w, cx));
            self.connect.epoch = epoch;
            self.connect.editor = Some(Editor {
                handles: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
                input,
                names: self
                    .connect
                    .reviewed
                    .as_ref()
                    .unwrap_or(&self.profile.rules)
                    .clone(),
                warning: None,
            });
            self.watch_form(w, cx);
            cx.notify();
            return;
        }
        let Some(mut editor) = self.connect.editor.take() else {
            return;
        };
        let value = editor.input.read(cx).value().to_string();
        match id {
            AddRule | DropRule => {
                editor.warning = edit(&mut editor.names, value, id == AddRule).err();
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
                    } else if !self.persist_rules(editor.names, w) {
                        self.connect
                            .fail("保存未完成。请重开窗口核对本机名单，补全后重新保存。");
                    } else {
                        self.connect.error = None;
                    }
                }
                self.keys[EditRules as usize].focus(w, cx);
            }
            _ => self.connect.editor = Some(editor),
        }
        cx.notify();
    }

    pub(crate) fn rule_panel(&self, panel: Div, cx: &Context<Self>) -> Div {
        let Some(editor) = &self.connect.editor else {
            return panel;
        };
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
                    .gap(px(8.))
                    .child(Icon::Shield.draw(p.accent, 20.))
                    .child(bold("前台程序排除名单", 17., p.text)),
            )
            .child(text(
                "前台命中时跳过应用、标题和截图。后台窗口仍可能出现在色块中。",
                14.,
                p.quiet,
            ))
            .child(text(
                if self.host.borrow().preview() {
                    "演示仅在当前窗口生效，请使用示例文件名。"
                } else if consent {
                    "确认名单只更新草稿，开始上报可选内容时才保存。"
                } else {
                    "保存在本机，设置不会开启上报。"
                },
                13.,
                p.quiet,
            ))
            .child(Input::new(&editor.input).aria_label("程序文件名"))
            .child(
                row()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(button(AddRule, "添加"))
                    .child(button(DropRule, "移除")),
            )
            .when_some(editor.warning, |e, s| e.child(text(s, 14., p.danger)))
            .child(div().h(px(1.)).bg(rgb(p.line)))
            .child(bold(
                format!("本次名单 · {} / 64", editor.names.len()),
                14.,
                p.text,
            ));
        if editor.names.is_empty() {
            panel = panel.child(text("当前没有排除项。", 14., p.quiet));
        } else {
            panel = panel.child(text(
                "点文件名填入上方输入框，或直接键入名称后移除。",
                13.,
                p.quiet,
            ));
            for (i, name) in editor.names.iter().enumerate() {
                panel = panel.child(
                    col()
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(rgb(p.base))
                        .id(("rule", i))
                        .role(Role::Button)
                        .aria_label(format!("填入 {name}"))
                        .track_focus(&editor.handles[i])
                        .hover(move |e| e.bg(rgb(p.selected)))
                        .focus_visible(move |e| {
                            e.shadow(vec![
                                BoxShadow::new(px(0.), px(0.), rgb(p.focus).into())
                                    .spread_radius(px(2.)),
                            ])
                        })
                        .cursor_pointer()
                        .child(destination(name, p))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if let Some(editor) = s.connect.editor.as_mut()
                                && let Some(name) = editor.names.get(i)
                            {
                                if !editor.input.read(cx).value().is_empty() {
                                    editor.warning = Some("请先处理或清空输入框内的名称。");
                                } else {
                                    editor.warning = None;
                                    editor
                                        .input
                                        .update(cx, |v, cx| v.set_value(name.clone(), w, cx));
                                }
                                editor.input.update(cx, |v, cx| v.focus(w, cx));
                                cx.notify();
                            }
                        }))
                        .a11y_disabled(false),
                );
            }
        }
        panel.child(
            row()
                .gap(px(8.))
                .flex_wrap()
                .child(button(CloseRules, "放弃修改"))
                .child(button(
                    SaveRules,
                    if consent {
                        "确认名单并返回"
                    } else {
                        "保存名单"
                    },
                )),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::edit;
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
