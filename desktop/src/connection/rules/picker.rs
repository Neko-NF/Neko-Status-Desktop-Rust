//! One snapshot, only after a user request. The selection is part of the
//! unsaved rule draft, never an authorization or a feed of running programs.
use super::*;
use privacy::{PickerError, RunningApps};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use zeroize::Zeroize;

const UNAVAILABLE: &str = "无法读取窗口列表。请重试，或手动填写程序名。";

pub(super) struct Pending {
    stop: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Result<RunningApps, PickerError>>,
    window: guard::Foreground,
    started: Instant,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(super) struct Selection {
    apps: Vec<String>,
    chosen: Vec<bool>,
    page: usize,
    limited: bool,
    capacity: usize,
}

impl Drop for Selection {
    fn drop(&mut self) {
        self.apps.zeroize();
    }
}

impl Selection {
    fn new(mut list: RunningApps, draft: &[String]) -> Self {
        let mut seen: std::collections::HashSet<_> = draft
            .iter()
            .map(|name| privacy::exclusion_key(name))
            .collect();
        list.names.retain(|name| {
            privacy::valid_rules(std::slice::from_ref(name))
                && seen.insert(privacy::exclusion_key(name))
        });
        Self {
            chosen: vec![false; list.names.len()],
            apps: list.names,
            limited: list.limited,
            capacity: 64usize.saturating_sub(draft.len()),
            page: 0,
        }
    }

    fn count(&self) -> usize {
        self.chosen.iter().filter(|v| **v).count()
    }

    fn toggle(&mut self, i: usize) {
        if let Some(&selected) = self.chosen.get(i)
            && (selected || self.count() < self.capacity)
        {
            self.chosen[i] = !selected;
        }
    }

    fn add_to(&self, draft: &mut Vec<String>) -> Result<(), &'static str> {
        if self.count() == 0 {
            return Err("请先选择要保护的应用。");
        }
        let mut changes = draft.clone();
        for (name, selected) in self.apps.iter().zip(&self.chosen) {
            if *selected {
                edit(&mut changes, name.clone(), true)?;
            }
        }
        *draft = changes;
        Ok(())
    }
}

pub(super) enum Picker {
    Program(program::Program),
    Target(target::Drag),
    Loading(Pending),
    Ready(Selection),
    Failed(&'static str),
}

impl Picker {
    pub(super) fn open(draft: &[String], preview: bool, w: &Window, epoch: u64) -> Self {
        if preview {
            return if flag("--demo") {
                let list = RunningApps {
                    names: ["Editor.exe", "Notes.exe", "Player.exe", "Terminal.exe"]
                        .map(str::to_string)
                        .into(),
                    limited: false,
                };
                Self::Ready(Selection::new(list, draft))
            } else {
                Self::Failed(UNAVAILABLE)
            };
        }
        let window = guard::Foreground::read(w);
        if !window.valid() || !guard::monitor_ready() || epoch != guard::generation() {
            return Self::Failed(UNAVAILABLE);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let token = stop.clone();
        if std::thread::Builder::new()
            .name("privacy-picker".into())
            .spawn(move || {
                let result = privacy::running_apps(window, epoch, &token);
                let _ = sender.send(result);
            })
            .is_err()
        {
            return Self::Failed(UNAVAILABLE);
        }
        Self::Loading(Pending {
            stop,
            receiver,
            window,
            started: Instant::now(),
        })
    }

    pub(super) fn page(&self) -> usize {
        match self {
            Self::Ready(data) => data.page,
            _ => 0,
        }
    }

    pub(super) fn poll(&mut self, draft: &[String]) -> bool {
        let Self::Loading(op) = self else {
            return false;
        };
        let result = op.receiver.try_recv();
        if op.started.elapsed() >= Duration::from_secs(5) {
            *self = Self::Failed("读取窗口超时。请重试，或手动填写程序名。");
        } else if !op.window.valid() {
            *self = Self::Failed("选择已取消。请重新打开窗口列表。");
        } else {
            *self = match result {
                Err(mpsc::TryRecvError::Empty) => return false,
                Ok(Ok(list)) => Self::Ready(Selection::new(list, draft)),
                _ => Self::Failed(UNAVAILABLE),
            };
        }
        true
    }
}

impl Desktop {
    pub(super) fn pick_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.connect.editor else {
            return;
        };
        let program_open = matches!(editor.picker, Some(Picker::Program(_)));
        let targeting = matches!(editor.picker, Some(Picker::Target(_)));
        if ((program_open || targeting) && id != CancelPicker)
            || (id == PickProgram && editor.picker.is_some())
        {
            return;
        }
        let mut focus = CancelPicker;
        match id {
            PickApps | PickProgram => {
                if editor.names.len() >= 64 {
                    editor.warning = Some("名单已满。请先移除不再需要的程序。");
                    cx.notify();
                    return;
                }
                editor.warning = None;
                let preview = self.host.borrow().preview();
                if id == PickProgram {
                    if !program::supported(preview) {
                        return;
                    }
                    match program::Program::open(w, self.connect.epoch) {
                        Ok(op) => editor.picker = Some(Picker::Program(op)),
                        Err(message) => {
                            editor.warning = Some(message);
                            cx.notify();
                            return;
                        }
                    }
                } else {
                    editor.picker =
                        Some(Picker::open(&editor.names, preview, w, self.connect.epoch));
                }
            }
            CancelPicker => {
                editor.picker = None;
                focus = if program_open { PickProgram } else { PickApps };
            }
            AddSelected | PrevApps | NextApps => {
                let Some(Picker::Ready(data)) = &mut editor.picker else {
                    return;
                };
                match id {
                    PrevApps if data.page > 0 => data.page -= 1,
                    NextApps if (data.page + 1) * PAGE < data.apps.len() => data.page += 1,
                    AddSelected if data.count() > 0 => {
                        editor.warning = data.add_to(&mut editor.names).err();
                        editor.retain_originals();
                        editor.page = editor.last_page();
                        editor.picker = None;
                        focus = PickApps;
                    }
                    _ => return,
                }
            }
            _ => return,
        }
        // The new Save control may sit under Add Selected or Back.
        // The second click must never confirm a newly displayed draft.
        if editor.picker.is_none() {
            editor.save_delay = Some(Instant::now());
        }
        self.keys[focus as usize].focus(w, cx);
        cx.notify();
    }

    fn toggle_choice(&mut self, i: usize, w: &Window, cx: &mut Context<Self>) {
        if self.page != Page::Privacy
            || !w.is_visible()
            || !w.is_window_active()
            || self.connect.epoch != guard::generation()
            || self.host.borrow().snapshot().active
            || !(self.host.borrow().preview() || guard::Foreground::read(w).valid())
        {
            return;
        }
        if let Some(Picker::Ready(data)) =
            self.connect.editor.as_mut().and_then(|e| e.picker.as_mut())
            && i / PAGE == data.page
        {
            data.toggle(i);
            cx.notify();
        }
    }

    pub(super) fn picker_panel(
        &self,
        panel: Div,
        picker: &Picker,
        handles: &[FocusHandle],
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let button = |id, label: &'static str| {
            self.button(id, label, false, cx)
                .child(label)
                .a11y_disabled(false)
        };
        let cancel = button(CancelPicker, "返回名单");
        let title = match picker {
            Picker::Program(_) => "选择程序",
            Picker::Target(_) => "点选屏幕窗口",
            _ => "选择要保护的窗口",
        };
        let panel = panel.child(
            row()
                .gap(dp(8.))
                .child(Icon::Shield.draw(p.accent, 20.))
                .child(bold(title, 17., p.text)),
        );
        let data = match picker {
            Picker::Target(drag) => {
                return panel
                    .cursor(CursorStyle::Crosshair)
                    .child(text(drag.prompt(), 14., p.quiet))
                    .child(row().child(cancel));
            }
            Picker::Program(_) => {
                return panel
                    .child(text("请在弹出的窗口中选择一个 .exe 程序。", 14., p.quiet))
                    .child(row().child(cancel));
            }
            Picker::Loading(_) => {
                return panel
                    .child(text("正在读取可见窗口的程序名…", 14., p.quiet))
                    .child(row().child(cancel));
            }
            Picker::Failed(message) => {
                return panel.child(text(*message, 14., p.warning)).child(
                    row()
                        .gap(dp(8.))
                        .child(cancel)
                        .child(button(PickApps, "重试")),
                );
            }
            Picker::Ready(data) => data,
        };
        let note = if self.host.borrow().preview() {
            "以下为示例应用。"
        } else {
            "只列出当前桌面的程序名。同名程序会一起排除。"
        };
        let mut panel = panel.child(text(note, 14., p.quiet));
        if data.apps.is_empty() {
            return panel
                .child(text(
                    "没有可添加的应用。可先打开窗口后重试，或手动填写程序名。",
                    14.,
                    p.text,
                ))
                .child(
                    row()
                        .gap(dp(8.))
                        .child(cancel)
                        .child(button(PickApps, "刷新")),
                );
        }
        let count = data.count();
        let pages = data.apps.len().div_ceil(PAGE);
        let range = data.page * PAGE..((data.page + 1) * PAGE).min(data.apps.len());
        for i in range {
            let name = &data.apps[i];
            let selected = data.chosen[i];
            let disabled = !selected && count == data.capacity;
            let handle = &handles[i % PAGE];
            let check = div()
                .size(dp(18.))
                .rounded(dp(4.))
                .flex_none()
                .border_1()
                .border_color(rgb(if selected { p.accent } else { p.muted }))
                .when(selected, |e| {
                    e.bg(rgb(p.accent))
                        .child(Icon::Check.draw(p.on_accent, 16.))
                });
            panel = panel.child(
                row()
                    .w_full()
                    .gap(dp(10.))
                    .p(dp(10.))
                    .rounded(dp(8.))
                    .bg(rgb(if selected { p.selected } else { p.base }))
                    .id(("available-app", i))
                    .role(Role::Button)
                    .aria_label(format!("选择 {name}"))
                    .aria_selected(selected)
                    .when(!disabled, |e| {
                        e.track_focus(handle)
                            .cursor_pointer()
                            .hover(move |e| e.bg(rgb(p.selected)))
                            .focus_visible(move |e| {
                                e.shadow(vec![
                                    BoxShadow::new(px(0.), px(0.), rgb(p.focus).into())
                                        .spread_radius(px(2.)),
                                ])
                            })
                            .on_click(cx.listener(move |s, _, w, cx| s.toggle_choice(i, w, cx)))
                    })
                    .child(check)
                    .child(col().flex_1().child(destination(name, p)))
                    .a11y_disabled(disabled),
            );
        }
        if pages > 1 {
            panel = panel.child(
                row()
                    .flex_wrap()
                    .gap(dp(6.))
                    .when(data.page > 0, |e| e.child(button(PrevApps, "上一页")))
                    .child(text(format!("{} / {}", data.page + 1, pages), 14., p.quiet))
                    .when(data.page + 1 < pages, |e| {
                        e.child(button(NextApps, "下一页"))
                    }),
            );
        }
        panel
            .when(data.limited, |e| {
                e.child(text("仅列出部分应用，其余可手动填写。", 13., p.quiet))
            })
            .child(text(
                if count == data.capacity {
                    format!("已选 {count} 个，名单已满。")
                } else {
                    format!("已选 {count} 个，还可添加 {} 个", data.capacity - count)
                },
                14.,
                p.text,
            ))
            .child(row().flex_wrap().gap(dp(8.)).child(cancel).when_else(
                count > 0,
                |e| e.child(button(AddSelected, "添加到名单")),
                |e| {
                    e.child(
                        text("添加到名单", 14., p.quiet)
                            .px(dp(11.))
                            .a11y_disabled(true),
                    )
                },
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::{RunningApps, Selection};
    fn available(names: &[&str], draft: &[String]) -> Selection {
        Selection::new(
            RunningApps {
                names: names.iter().map(|s| s.to_string()).collect(),
                limited: false,
            },
            draft,
        )
    }
    #[test]
    fn a_selection_only_appends_explicit_new_names_to_the_draft() {
        let mut draft = vec!["Café.exe".into()];
        let mut list = available(
            &["CAFE\u{301}.exe", "a.exe", "A.exe", "B.exe", "wrong"],
            &draft,
        );
        assert_eq!(list.apps, ["a.exe", "B.exe"]);
        list.toggle(0);
        list.toggle(1);
        list.toggle(0);
        assert_eq!(draft, ["Café.exe"]);
        list.add_to(&mut draft).unwrap();
        assert_eq!(draft, ["Café.exe", "B.exe"]);
    }
    #[test]
    fn at_capacity_never_replace_the_last_rule_or_append_a_partial_batch() {
        let mut draft: Vec<_> = (0..63).map(|i| format!("{i}.exe")).collect();
        let mut list = available(&["first.exe", "other.exe"], &draft);
        list.toggle(0);
        list.toggle(1);
        assert_eq!(list.count(), 1);
        draft.push("last.exe".into());
        let before = draft.clone();
        assert!(list.add_to(&mut draft).is_err());
        assert_eq!(before, draft);
    }
}
