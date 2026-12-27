//! Only explicit actions may open one of these public pages. No response
//! fields, update assets, server settings or local text reach the shell.
use super::*;
pub(super) use crate::external_link::Handoff as Browser;
use crate::external_link::{INSTALLED_APPS, PROJECT};

impl Browser {
    pub(super) fn message(&self) -> Option<&'static str> {
        match self {
            Self::Idle => None,
            Self::Pending { .. } => Some("正在打开浏览器…"),
            Self::Slow => Some("浏览器暂未响应，请稍后查看。"),
            Self::Inactive => Some("未打开网页。请返回主窗口后重试。"),
            Self::Failed => Some("无法打开网页。请检查默认浏览器设置后重试。"),
        }
    }
}

fn address(id: Intent) -> Option<&'static str> {
    match id {
        ProjectHome => Some(PROJECT),
        ReleaseNotes => Some(update::WEB),
        _ => None,
    }
}

impl Desktop {
    pub(super) fn open_project(&mut self, id: Intent, w: &Window, cx: &mut Context<Self>) {
        let Some(url) = address(id) else { return };
        self.open_destination(url, w, cx);
    }

    pub(super) fn open_installed_apps(&mut self, w: &Window, cx: &mut Context<Self>) {
        self.open_destination(INSTALLED_APPS, w, cx);
    }

    fn open_destination(&mut self, url: &'static str, w: &Window, cx: &mut Context<Self>) {
        if !self.updates.checking() {
            self.open_external(url, |s| &mut s.updates.browser, w, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{PROJECT, address};
    use crate::Intent::*;

    #[test]
    fn links_only_open_the_official_project_and_release_list() {
        assert_eq!(
            address(ProjectHome),
            Some("https://github.com/Neko-NF/Neko-Status-Desktop-Rust")
        );
        assert_eq!(
            address(ReleaseNotes),
            Some(format!("{PROJECT}/releases").as_str())
        );
        for local in [
            CheckUpdate,
            DownloadUpdate,
            IconLicense,
            ThirdParty,
            FindLicense,
            Back,
        ] {
            assert_eq!(address(local), None);
        }
    }
}
