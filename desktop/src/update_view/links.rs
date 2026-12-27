//! Only explicit actions may open one of these public pages. No response
//! fields, update assets, server settings or local text reach the shell.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

const PROJECT: &str = "https://github.com/Neko-NF/Neko-Status-Desktop-Rust";
static OPENING: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
pub(super) enum Browser {
    #[default]
    Idle,
    Pending {
        _task: Task<()>,
        view: Option<Arc<()>>,
    },
    Slow,
    Inactive,
    Failed,
}

impl Browser {
    pub(super) fn stop_handoff(&mut self) {
        if let Self::Pending { view, .. } = self {
            view.take();
        }
    }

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
        self.open_destination("ms-settings:appsfeatures", w, cx);
    }

    fn open_destination(&mut self, url: &'static str, w: &Window, cx: &mut Context<Self>) {
        if self.updates.checking() || matches!(self.updates.browser, Browser::Pending { .. }) {
            return;
        }
        if OPENING.swap(true, Ordering::AcqRel) {
            self.updates.browser = Browser::Slow;
            cx.notify();
            return;
        }
        let owner = guard::Foreground::read(w);
        let epoch = guard::generation();
        let view = Arc::new(());
        let pending = Arc::downgrade(&view);
        let (send, receive) = mpsc::sync_channel(1);
        let started = Instant::now();
        let run = thread::Builder::new()
            .name("project-link".into())
            .spawn(move || {
                let mut active = true;
                let ok = launch(url, || {
                    active = owner.valid()
                        && pending.upgrade().is_some()
                        && epoch == guard::generation()
                        && started.elapsed() < Duration::from_secs(8);
                    active
                });
                OPENING.store(false, Ordering::Release);
                let _ = send.send(active.then_some(ok));
            });
        if run.is_err() {
            OPENING.store(false, Ordering::Release);
            self.updates.browser = Browser::Failed;
        } else {
            let task = cx.spawn(async move |weak, cx| {
                let status = loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(80))
                        .await;
                    match receive.try_recv() {
                        Ok(Some(true)) => break Browser::Idle,
                        Ok(None) => break Browser::Inactive,
                        Err(mpsc::TryRecvError::Empty)
                            if started.elapsed() < Duration::from_secs(8) =>
                        {
                            continue;
                        }
                        Err(mpsc::TryRecvError::Empty) => break Browser::Slow,
                        _ => break Browser::Failed,
                    }
                };
                let _ = weak.update(cx, |s, cx| {
                    s.updates.browser = status;
                    cx.notify();
                });
            });
            self.updates.browser = Browser::Pending {
                _task: task,
                view: Some(view),
            };
        }
        cx.notify();
    }
}

#[cfg(windows)]
fn launch(url: &'static str, current: impl FnOnce() -> bool) -> bool {
    crate::system_link::open(url, current)
}

#[cfg(not(windows))]
fn launch(_: &'static str, _: impl FnOnce() -> bool) -> bool {
    false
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
