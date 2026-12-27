use super::*;
use gpui_kit::component::live_region::LiveRegion;

pub(super) fn announcement(id: &'static str, message: &'static str) -> LiveRegion {
    LiveRegion::new(id, message)
        .absolute()
        .size_0()
        .overflow_hidden()
}

impl Desktop {
    pub(super) fn save_status(&self, has_notice: bool) -> &'static str {
        if has_notice || !self.persist || self.automatic.editing() || self.profile.saving() {
            return "";
        }
        if self.page == Page::Settings && self.storage_unavailable() {
            return "无法读取本机设置，请核对文件权限或从备份恢复。";
        }
        if self.profile.preferences_pending() {
            return if self.slow_preferences {
                "正在保存偏好。"
            } else {
                ""
            };
        }
        if self.save_failed {
            return "设置未保存，请核对本机设置后重试。";
        }
        match self.save_result {
            Some(true) => "设置已保存。",
            Some(false) => "未能确认设置已保存，请核对后重试。",
            None => "",
        }
    }

    pub(super) fn describe_action(
        &self,
        button: Stateful<Div>,
        id: Intent,
        selected: bool,
    ) -> Stateful<Div> {
        match id {
            AllowBase | AllowApp | AllowTitle | AllowScreen => {
                button.role(Role::CheckBox).aria_toggled(selected.into())
            }
            Timed15 | Timed30 | Timed60 | UntilStop => button
                .role(Role::RadioButton)
                .aria_toggled(selected.into())
                .aria_description("上报时长"),
            Pause => button
                .aria_description("暂停后，继续上报需重新授权。")
                .when(!self.picture.open() && !self.automatic.busy(), |b| {
                    b.aria_keyshortcuts("Control+.")
                }),
            RetryNow => button.aria_description("上报暂未获得确认。"),
            WithdrawApp | WithdrawTitle | WithdrawScreen => {
                button.aria_description("当前已授权。停发不会删除已上传的内容。")
            }
            CancelStartup => button.aria_keyshortcuts("Escape"),
            SaveStartup => button.aria_description("记住所选范围，下次启动时可取消本次上报。"),
            _ if selected => button.aria_selected(true),
            _ => button,
        }
    }
}
