use super::*;

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Section {
    #[default]
    Appearance,
    Reporting,
    Background,
    Backups,
}

const SECTIONS: [(Section, Intent, &str); 4] = [
    (Section::Appearance, AppearanceTab, "外观与布局"),
    (Section::Reporting, ReportingTab, "上报与截图"),
    (Section::Background, BackgroundTab, "后台与启动"),
    (Section::Backups, BackupsTab, "备份与迁移"),
];

impl Section {
    pub(crate) fn label(self) -> &'static str {
        SECTIONS[self as usize].2
    }
}

impl Desktop {
    fn section_navigation(&self) -> bool {
        self.page == Page::Settings
            && !self.ask_close
            && !self.automatic.editing()
            && self.recovering.is_none()
            && !self.transfer.busy()
            && self.maintenance_section() != Some(MaintenanceLogin)
    }

    pub(crate) fn show_section(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if !self.section_navigation() || !w.is_window_active() || !w.is_visible() {
            return;
        }
        let Some(&(section, _, _)) = SECTIONS.iter().find(|(_, action, _)| *action == id) else {
            return;
        };
        if self.settings_section != section {
            #[cfg(windows)]
            if self.settings_section == Section::Background {
                self.stop_startup_edit();
            }
            self.settings_section = section;
            #[cfg(windows)]
            if section == Section::Background {
                self.refresh_startup(w, cx);
            }
        }
        self.keys[id as usize].focus(w, cx);
        cx.notify();
    }

    pub(crate) fn section_key(
        &self,
        control: bool,
        key: &str,
        w: &Window,
        cx: &App,
    ) -> Option<Intent> {
        if !self.section_navigation() {
            return None;
        }
        let focus = self.keys.iter().position(|f| f.is_focused(w));
        if focus.is_none() && w.focused(cx).is_some() {
            return None;
        }
        let current = self.settings_section as usize;
        if !control && focus != Some(SECTIONS[current].1 as usize) {
            return None;
        }
        let count = SECTIONS.len();
        let target = match (control, key) {
            (false, "left") | (true, "pageup") => (current + count - 1) % count,
            (false, "right") | (true, "pagedown") => (current + 1) % count,
            (false, "home") => 0,
            (false, "end") => count - 1,
            _ => return None,
        };
        Some(SECTIONS[target].1)
    }

    pub(super) fn section_list(&self, narrow: bool, cx: &Context<Self>) -> Stateful<Div> {
        let mut list = row()
            .w_full()
            .gap(dp(5.))
            .flex_wrap()
            .id("settings-sections")
            .role(Role::TabList)
            .aria_label("设置分类");
        for (section, id, title) in SECTIONS {
            let selected = section == self.settings_section;
            list = list.child(
                self.button(id, title, selected, cx)
                    .track_focus(&self.keys[id as usize].clone().tab_stop(selected))
                    .role(Role::Tab)
                    .aria_selected(selected)
                    .px(dp(if narrow { 8. } else { 13. }))
                    .child(title)
                    .a11y_disabled(false),
            );
        }
        list
    }
}
