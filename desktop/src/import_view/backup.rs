use super::*;
use preferences::{Backup, Backups};

pub(super) struct Shelf {
    slots: Box<Backups>,
    opened: Instant,
    epoch: u64,
    pending: Option<(usize, bool, Instant)>,
    error: Option<&'static str>,
}

impl Shelf {
    pub(super) fn new(slots: Box<Backups>, epoch: u64) -> Self {
        Self {
            slots,
            opened: Instant::now(),
            epoch,
            pending: None,
            error: None,
        }
    }
    pub(super) fn live(&self) -> bool {
        self.epoch == guard::generation() && self.opened.elapsed() < TIMEOUT
    }
    pub(super) fn phase(&self) -> usize {
        if self.pending.is_some() { 5 } else { 4 }
    }
    pub(super) fn ready(&self) -> bool {
        self.live()
            && self
                .pending
                .is_some_and(|(_, _, since)| since.elapsed() >= Duration::from_millis(600))
    }
    fn get(&self, index: usize) -> Option<&Backup> {
        self.slots.get(index)?.as_ref().ok()
    }
}

impl Desktop {
    pub(super) fn backup_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.persist
            || !cfg!(windows)
            || flag("--demo")
            || self.ask_close
            || self.profile.saving()
            || self.profile.preferences_pending()
            || (self.storage_unavailable() && !matches!(id, LocalBackups | RecallOne | RecallTwo))
            || self.profile.rules_pending()
            || (!self.storage_unavailable()
                && (self.save_failed || self.prefs != self.profile.prefs))
        {
            self.expire_import("请先保存设置并核对排除名单。", w, cx);
            return;
        }
        if id == LocalBackups && !self.transfer.busy() {
            self.start_backups(w, cx);
            return;
        }
        let Some(shelf) = self.transfer.shelf.as_ref().filter(|s| s.live()) else {
            return;
        };
        if id == BackupBack {
            let shelf = self.transfer.shelf.as_mut().unwrap();
            shelf.pending = None;
            shelf.error = None;
            self.keys[CancelImport as usize].focus(w, cx);
            cx.notify();
            return;
        }
        if id == ConfirmBackup && shelf.ready() {
            let Some((index, delete, _)) = shelf.pending else {
                return;
            };
            let Some(slot) = shelf.get(index).cloned() else {
                return;
            };
            let lifetime = (shelf.epoch, shelf.opened + TIMEOUT);
            self.transfer.dismiss();
            self.keys[Back as usize].focus(w, cx);
            self.with_settings_edit(
                false,
                Back,
                Some(lifetime),
                w,
                cx,
                move |profile, valid| profile.replace_backup(&slot, delete, valid),
                move |s, result, _, _| {
                    s.transfer.notice = Some(match result {
                        Ok(()) if delete => "已删除这份本机备份。",
                        Ok(()) => "当前设置和排除名单已备份到本机。",
                        Err(reason) => reason,
                    });
                },
            );
            return;
        }
        if shelf.pending.is_some() {
            return;
        }
        let index = match id {
            StoreOne | RecallOne | EraseOne => 0,
            StoreTwo | RecallTwo | EraseTwo => 1,
            _ => return,
        };
        let Some(slot) = shelf.get(index) else {
            return;
        };
        if matches!(id, RecallOne | RecallTwo) {
            let preview = slot
                .restore_values(&self.profile)
                .and_then(|(next, seconds, rules)| {
                    if !slot.repairs()
                        && next == self.prefs
                        && self.interval == seconds
                        && rules == self.profile.rules
                    {
                        return Err("这份备份与本机设置相同，无需恢复。");
                    }
                    Ok(Review {
                        label: slot.title(),
                        source: Source::Local(Box::new(slot.clone())),
                        backup: false,
                        next,
                        seconds,
                        rules,
                        selection: Default::default(),
                        changed: None,
                        rules_confirmed: false,
                        epoch: shelf.epoch,
                        since: Instant::now(),
                    })
                });
            match preview {
                Ok(review) => {
                    self.transfer.shelf = None;
                    self.transfer.review = Some(review);
                    self.keys[CancelImport as usize].focus(w, cx);
                }
                Err(error) => self.transfer.shelf.as_mut().unwrap().error = Some(error),
            }
        } else {
            let delete = matches!(id, EraseOne | EraseTwo);
            if !self.profile.saved() || (delete && slot.details().is_none()) {
                return;
            }
            let shelf = self.transfer.shelf.as_mut().unwrap();
            shelf.pending = Some((index, delete, Instant::now()));
            shelf.error = None;
            self.keys[BackupBack as usize].focus(w, cx);
        }
        cx.notify();
    }

    pub(super) fn backups_panel(&self, mut panel: Div, shelf: &Shelf, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let button = |id, description: &'static str, label: &'static str| {
            self.button(id, description, false, cx)
                .child(label)
                .a11y_disabled(false)
        };
        panel = panel.child(bold("本机备份", 18., p.text));
        if let Some((index, delete, _)) = shelf.pending
            && let Some(slot) = shelf.get(index)
        {
            let label = slot.title();
            let replace = slot.details().is_some();
            let action = if delete {
                "确认删除"
            } else if replace {
                "确认替换"
            } else {
                "确认备份"
            };
            let message = if delete {
                format!("删除「{label}」？删除后无法找回，当前设置不变。")
            } else if replace {
                format!(
                    "用当前设置和 {} 项排除规则替换「{label}」？旧备份将无法找回。",
                    self.profile.rules.len()
                )
            } else {
                format!(
                    "把当前设置和 {} 项排除规则存到「{label}」？",
                    self.profile.rules.len()
                )
            };
            return panel.child(text(message,15.,p.text))
            .when(!delete,|e| e.child(text("排除名单含应用文件名。登录信息、设备密钥、上报授权和导入前记录不会保存到备份。",14.,p.quiet)))
            .child(row().gap(dp(8.)).flex_wrap()
                .child(button(BackupBack,"返回备份列表","返回"))
                .when_else(shelf.ready(),|e| e.child(button(ConfirmBackup,action,action)),|e|e.child(text(action,14.,p.quiet).a11y_disabled(true))));
        }
        panel = panel.child(text(
            if shelf.slots.iter().flatten().any(Backup::missing_original) {
                "没有找到原设置。请先选一份备份，核对排除名单后再恢复。"
            } else if self.storage_unavailable() {
                "原设置已损坏。请选一份备份，核对排除名单后再修复。"
            } else if !self.profile.saved() {
                "还没有已保存的设置。保存偏好或排除名单后即可备份。"
            } else {
                "恢复时会保留现有排除项。想保留当前设置，可以先存到另一个位置。"
            },
            14.,
            p.quiet,
        ));
        for (index, entry) in shelf.slots.iter().enumerate() {
            let (store, recall, erase, save_name, restore_name, delete_name) = if index == 0 {
                (
                    StoreOne,
                    RecallOne,
                    EraseOne,
                    "保存到备份一",
                    "预览备份一",
                    "删除备份一",
                )
            } else {
                (
                    StoreTwo,
                    RecallTwo,
                    EraseTwo,
                    "保存到备份二",
                    "预览备份二",
                    "删除备份二",
                )
            };
            let mut line = col()
                .gap(dp(8.))
                .w_full()
                .py(dp(12.))
                .border_t_1()
                .border_color(rgb(p.line));
            match entry {
                Err(error) => {
                    line = line
                        .child(bold(
                            if index == 0 { "备份一" } else { "备份二" },
                            15.,
                            p.text,
                        ))
                        .child(text(*error, 14., p.warning))
                }
                Ok(slot) => {
                    line = line.child(bold(slot.title(), 15., p.text));
                    if let Some((date, rules, interval)) = slot.details() {
                        line = line
                            .child(text(chooser::modified(Some(date)), 13., p.quiet))
                            .child(text(
                                format!("已排除 {rules} 项 · 每 {interval} 秒上报"),
                                14.,
                                p.text,
                            ))
                            .child(
                                row()
                                    .gap(dp(8.))
                                    .flex_wrap()
                                    .child(button(recall, restore_name, "预览恢复"))
                                    .when(!slot.repairs(), |e| {
                                        e.child(button(store, save_name, "替换")).child(button(
                                            erase,
                                            delete_name,
                                            "删除",
                                        ))
                                    }),
                            );
                    } else if slot.repairs() || !self.profile.saved() {
                        line = line.child(text("尚无备份", 14., p.quiet));
                    } else {
                        line = line.child(row().child(button(store, save_name, "备份当前设置")));
                    }
                }
            }
            panel = panel.child(line);
        }
        panel
            .when_some(shelf.error, |e, err| e.child(text(err, 14., p.warning)))
            .child(row().child(button(CancelImport, "返回设置", "返回设置")))
    }
}
