use super::*;

#[derive(Clone, Copy)]
pub(crate) struct Maintenance {
    purpose: Intent,
    section: Option<Intent>,
}

impl Desktop {
    pub(crate) fn maintaining(&self) -> bool {
        self.page == Page::Updates && self.maintenance.is_some_and(|m| m.section.is_none())
    }

    pub(crate) fn maintenance_section(&self) -> Option<Intent> {
        let section = self.maintenance?.section?;
        matches!(
            (self.page, section),
            (
                Page::Settings,
                MaintenanceBackups | MaintenanceCleanup | MaintenanceLogin
            ) | (Page::Privacy, MaintenanceReporting | MaintenancePairing)
                | (Page::Account, MaintenanceAccount)
        )
        .then_some(section)
    }

    pub(crate) fn maintenance_reporting(&self) -> bool {
        if self.maintenance_section() != Some(MaintenanceReporting)
            || self.automatic.busy()
            || self.connect.busy()
            || self.picture.open()
        {
            return false;
        }
        let host = self.host.borrow();
        !host.awaiting_pairing()
            && (self.automatic.configured()
                || host.state() == (device::State::Paired { remembered: true }))
    }

    pub(crate) fn can_return_maintenance(&self) -> bool {
        self.maintenance_section().is_some()
            && !self.ask_close
            && !self.picture.open()
            && !self.automatic.busy()
            && !self.connect.busy()
            && !self.user.editing()
            && !self.user.testing()
    }

    pub(crate) fn maintenance_navigation(
        &mut self,
        id: Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(current) = self.maintenance else {
            return false;
        };
        if self.ask_close {
            return false;
        }
        if id == Back && self.maintaining() {
            self.maintenance = None;
            self.updates.browser = Default::default();
            self.keys[VersionMaintenance as usize].focus(w, cx);
            cx.notify();
            return true;
        }
        if id == Back && self.can_return_maintenance() {
            self.leave_lab(cx);
            self.transfer.dismiss();
            self.page = Page::Updates;
            self.maintenance = Some(Maintenance {
                section: None,
                ..current
            });
            self.keys[current.purpose as usize].focus(w, cx);
            cx.notify();
            return true;
        }
        if matches!(
            id,
            Home | Back
                | Settings
                | AccountPage
                | Privacy
                | Notices
                | Details
                | RecoverSettings
                | UpdateCenter
                | KeyboardHelp
                | QuickStart
                | SystemInfo
        ) || (id == Pause && !self.maintaining())
        {
            self.maintenance = None;
        }
        false
    }

    pub(crate) fn maintenance_action(
        &mut self,
        id: Intent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.page != Page::Updates
            || self.ask_close
            || self.updates.reading()
            || self.updates.checking()
            || !self.updates_enabled()
            || !w.is_visible()
            || !w.is_window_active()
        {
            return;
        }
        if id == VersionMaintenance && self.maintenance.is_none() {
            self.updates.browser = Default::default();
            self.maintenance = Some(Maintenance {
                purpose: if self.updates.archive == Some(Archive::Previous) {
                    PrepareRollback
                } else {
                    PrepareUpgrade
                },
                section: None,
            });
            self.keys[PrepareUpgrade as usize].focus(w, cx);
            cx.notify();
            return;
        }
        let Some(current) = self.maintenance.filter(|m| m.section.is_none()) else {
            return;
        };
        let target = match id {
            PrepareUpgrade | PrepareRollback | PrepareUninstall => {
                self.updates.browser = Default::default();
                self.maintenance = Some(Maintenance {
                    purpose: id,
                    section: None,
                });
                self.keys[id as usize].focus(w, cx);
                cx.notify();
                return;
            }
            FindArchive if update::remaining() == 0 => {
                let kind = match current.purpose {
                    PrepareUpgrade if env!("CARGO_PKG_VERSION_PRE").is_empty() => Archive::Current,
                    PrepareRollback => Archive::Previous,
                    _ => return,
                };
                self.updates.browser = Default::default();
                self.maintenance = None;
                self.updates
                    .start(Step::Find(kind), guard::Foreground::read(w));
                self.keys[CheckUpdate as usize].focus(w, cx);
                cx.notify();
                return;
            }
            InstalledApps if current.purpose != PrepareUpgrade => {
                self.open_installed_apps(w, cx);
                return;
            }
            MaintenanceBackups if self.backup_blocker().is_none() => Settings,
            MaintenanceCleanup
                if current.purpose == PrepareUninstall
                    && self.backup_blocker().is_none()
                    && !self.storage_unavailable() =>
            {
                Settings
            }
            MaintenanceLogin => Settings,
            MaintenanceReporting => Privacy,
            MaintenancePairing if current.purpose != PrepareUpgrade => Privacy,
            MaintenanceAccount if current.purpose == PrepareUninstall => AccountPage,
            _ => return,
        };
        let mut updates = std::mem::take(&mut self.updates);
        updates.browser = Default::default();
        updates.task = None;
        self.maintenance = None;
        self.act(target, w, cx);
        self.maintenance = Some(Maintenance {
            section: Some(id),
            ..current
        });
        if self.maintenance_section().is_none() {
            self.maintenance = None;
            return;
        }
        self.updates = updates;
        self.keys[Back as usize].focus(w, cx);
        if matches!(id, MaintenanceBackups | MaintenanceCleanup) {
            self.settings_section = settings::Section::Backups;
        }
        if id == MaintenanceBackups {
            self.act(LocalBackups, w, cx);
        } else if id == MaintenanceCleanup {
            self.act(OpenCleanup, w, cx);
        }
        cx.notify();
    }

    fn backup_blocker(&self) -> Option<&'static str> {
        if self.host.borrow().snapshot().active {
            Some("先暂停上报，再备份设置和排除名单。")
        } else if self.profile.saving()
            || self.profile.preferences_pending()
            || self.recovering.is_some()
        {
            Some("请等待本机设置保存完成。")
        } else if self.profile.rules_pending() {
            Some("请先在上报与隐私中核对排除名单。")
        } else if !self.storage_unavailable()
            && (self.save_failed || self.prefs != self.profile.prefs)
        {
            Some("请先在设置中处理未保存的更改。")
        } else {
            None
        }
    }

    fn login_note(&self) -> &'static str {
        #[cfg(windows)]
        {
            use crate::startup::State;
            if self.startup_request.is_some() {
                return "正在核对启动项。";
            }
            if self.startup_error.is_some() {
                return "启动项操作未确认，请重新检查。";
            }
            match self.startup.map(|entry| entry.state) {
                Some(State::Off) => "上次检查时，此版本未登记启动项。",
                Some(State::Registered) => "已登记，请先关闭开机自启动。",
                Some(State::DisabledByWindows) => "Windows 已禁用，仍需取消登记。",
                Some(State::Unconfirmed) => "已登记，启用状态待核对。请先取消登记。",
                Some(State::Other) => "存在同名启动项，请在原版本中关闭。",
                _ => "请在原版本中核对并取消登记。",
            }
        }
        #[cfg(not(windows))]
        "请在 Windows 中核对启动项。"
    }

    fn reporting_note(&self, purpose: Intent) -> &'static str {
        if self.automatic.reading_status() {
            "正在核对本机授权。"
        } else if self.automatic.ticket().is_some() {
            match purpose {
                PrepareUpgrade => "已记住启动授权。更换版本后需要重新确认。",
                PrepareRollback => "已记住启动授权。请在回退前关闭。",
                _ => "已记住启动授权。卸载程序不会清除此记录。",
            }
        } else if self.automatic.configured() || self.host.borrow().startup_close_unconfirmed {
            "无法确认是否已关闭，请重新核对。"
        } else {
            "请在上报与隐私中核对启动授权。"
        }
    }

    fn pairing_note(&self, purpose: Intent) -> &'static str {
        use device::State;
        let host = self.host.borrow();
        if host.awaiting_pairing() || host.pending_pair() {
            return "配对仍在处理中，请等待结果。";
        }
        match host.state() {
            State::Reading => "正在读取配对信息。",
            State::Removing => "正在移除本机配对，请等待结果。",
            State::Local => "当前未配对。",
            State::Paired { remembered: false } => "仅本次运行有效，退出后需重新配对。",
            State::Paired { remembered: true } if purpose == PrepareRollback => {
                "请先移除本机配对，回退后重新配对。"
            }
            State::Paired { remembered: true } => "如不保留，请先移除本机配对。",
            _ => "本机配对状态待核对。",
        }
    }

    fn account_note(&self) -> &'static str {
        use account::Status;
        match self.host.borrow().account.status() {
            Status::Known(info) if info.saved => "有本机登录记录，如不保留请先退出登录。",
            Status::Pending(_) => "账号操作正在进行，请等待结果。",
            Status::Empty => "上次检查时未发现本机登录记录。",
            _ => "请核对本机登录记录，必要时退出登录。",
        }
    }

    pub(super) fn maintenance_view(
        &self,
        body: Div,
        card: Div,
        narrow: bool,
        cx: &Context<Self>,
    ) -> Div {
        let Some(current) = self.maintenance else {
            return body;
        };
        let p = self.ink;
        let purpose = current.purpose;
        let mut choices = row().w_full().flex_wrap().gap(dp(6.));
        for (id, label) in [
            (PrepareUpgrade, "升级前"),
            (PrepareRollback, "回退前"),
            (PrepareUninstall, "卸载前"),
        ] {
            choices = choices.child(
                self.button(id, label, id == purpose, cx)
                    .child(label)
                    .a11y_disabled(false),
            );
        }
        let intro = match purpose {
            PrepareRollback => "请保留旧版能读取的设置和排除名单，不要用旧版覆盖新版。",
            PrepareUninstall => "卸载不会清除本机设置和授权。如不再使用，请先处理本机记录。",
            _ => "保留上次核验过的安装包。升级前从托盘退出 Neko。",
        };
        let item = |id, name: &'static str, note: &'static str, action: &'static str, enabled| {
            let line = if narrow { col() } else { row() };
            line.w_full()
                .gap(dp(8.))
                .pt(dp(10.))
                .border_t_1()
                .border_color(rgb(p.line))
                .child(
                    col()
                        .when(!narrow, |e| e.flex_1())
                        .gap(dp(3.))
                        .child(bold(name, 14., p.text))
                        .child(text(note, 13., if enabled { p.quiet } else { p.warning })),
                )
                .when(enabled, |e| {
                    e.child(
                        row().child(
                            self.button(id, action, false, cx)
                                .child(text(action, 14., p.accent))
                                .a11y_disabled(false),
                        ),
                    )
                })
        };
        let block = self.backup_blocker();
        let backup = block.unwrap_or(if self.storage_unavailable() {
            "本机设置不可读，请核对是否有可恢复的备份。"
        } else if purpose == PrepareRollback {
            "核对副本和排除名单。备份不会恢复分享授权。"
        } else {
            "备份当前设置和排除名单，或查看已有副本。"
        });
        let mut card = card
            .gap(dp(12.))
            .child(choices)
            .child(text(intro, 14., p.text))
            .when(purpose == PrepareRollback || (purpose == PrepareUpgrade && env!("CARGO_PKG_VERSION_PRE").is_empty()), |card| {
                let current = purpose == PrepareUpgrade;
                let ready = self.updates.seconds == 0;
                card.child(item(FindArchive,
                    if current { "保留本版便携包" } else { "旧版便携包" },
                    if !ready { "GitHub 暂时限制了请求，请稍后再试。" }
                    else if current { "在 GitHub 上查找与当前版本号相同的稳定版。下载前可核对版本和大小。" }
                    else { "从 GitHub 最近 10 条发布记录中查找低于当前版本的最高稳定版。仅查找，不会安装。" },
                    if current { "查找当前版" } else { "查找旧版" },
                    ready,
                ))
            })
            .child(item(
                MaintenanceBackups,
                "设置与排除名单",
                backup,
                "本机备份",
                block.is_none(),
            ))
            .child(item(
                MaintenanceLogin,
                "开机自启动",
                self.login_note(),
                "管理启动项",
                true,
            ))
            .child(item(
                MaintenanceReporting,
                "启动后上报",
                self.reporting_note(purpose),
                "核对启动授权",
                true,
            ));
        if purpose == PrepareUpgrade {
            return body.child(card.child(text(
                "便携版请解压到新目录。不要同时运行两个版本。",
                13.,
                p.quiet,
            )));
        }
        card = card.child(item(
            MaintenancePairing,
            "本机配对",
            self.pairing_note(purpose),
            "查看配对",
            true,
        ));
        if purpose == PrepareUninstall {
            card = card
                .child(item(
                    MaintenanceAccount,
                    "账号",
                    self.account_note(),
                    "查看账号",
                    true,
                ))
                .child(item(
                    MaintenanceCleanup,
                    "本机偏好",
                    if self.storage_unavailable() {
                        "请先恢复本机设置。"
                    } else {
                        block.unwrap_or("按需重置偏好或清除导入前记录。会保留排除名单和备份。")
                    },
                    "选择清理项",
                    block.is_none() && !self.storage_unavailable(),
                ));
        }
        let installed = if purpose == PrepareRollback {
            "从托盘退出后，先卸载新版，再安装已核验的旧版。"
        } else {
            "先从托盘退出，再到 Windows 中选择要卸载的版本。"
        };
        let portable = if purpose == PrepareRollback {
            "便携版请完全退出后，再从独立目录运行已核验的旧版。"
        } else {
            "便携版请完全退出后再移除程序目录。服务端设备和已上传的内容会保留。"
        };
        let status = match &self.updates.browser {
            links::Browser::Idle => None,
            links::Browser::Pending { .. } => Some("正在打开 Windows 设置…"),
            links::Browser::Slow => Some("Windows 设置暂未响应，请稍后查看。"),
            links::Browser::Inactive => Some("打开已取消，请回到主窗口重试。"),
            links::Browser::Failed => Some("未能打开，请前往 Windows 设置中的「应用」。"),
        };
        body.child(
            card.child(item(
                InstalledApps,
                "安装版",
                installed,
                "已安装的应用",
                true,
            ))
            .when_some(status, |e, message| {
                e.child(
                    LiveRegion::new("installed-apps-status", message)
                        .text_size(dp(13.))
                        .line_height(dp(19.))
                        .text_color(rgb(p.quiet)),
                )
            })
            .child(text(portable, 13., p.quiet)),
        )
    }
}
