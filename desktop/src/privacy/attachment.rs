//! A scope is a grant, not evidence of what actually left this process.
//! Only the guarded reader can create app details for a live report.
use super::Protected;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum AppMode {
    #[default]
    Off,
    Name,
    WithTitle,
}

#[derive(Clone, Copy)]
pub enum Withdrawal {
    App,
    Title,
    Screen,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Scope {
    pub app: AppMode,
    pub screen: bool,
}

impl Scope {
    pub fn any(self) -> bool {
        self.app != AppMode::Off || self.screen
    }

    // A second activation always clears the same choice. It must never
    // promote the less invasive option to a title grant.
    pub fn toggle_app(&mut self, mode: AppMode) {
        self.app = if self.app == mode { AppMode::Off } else { mode };
    }

    pub fn without(mut self, remove: Withdrawal) -> Self {
        match remove {
            Withdrawal::App => self.app = AppMode::Off,
            Withdrawal::Title if self.app == AppMode::WithTitle => self.app = AppMode::Name,
            Withdrawal::Title => (),
            Withdrawal::Screen => self.screen = false,
        }
        self
    }

    pub fn label(self) -> &'static str {
        match (self.app, self.screen) {
            (AppMode::Off, false) => "仅设备状态",
            (AppMode::Name, false) => "状态与应用名",
            (AppMode::WithTitle, false) => "状态、应用与标题",
            (AppMode::Off, true) => "状态与截图",
            (AppMode::Name, true) => "状态、应用名与截图",
            (AppMode::WithTitle, true) => "状态、应用、标题与截图",
        }
    }
}

pub(super) struct AppInfo {
    pub(super) name: Zeroizing<String>,
    pub(super) title: Option<Zeroizing<String>>,
}

#[derive(Default)]
pub struct Attachment {
    app: Option<AppInfo>,
    pub screen: Option<Protected>,
}

impl Attachment {
    /// V2 groups consecutive activity by appName. A name-only report must
    /// identify the executable in both fields, never a shared placeholder.
    pub fn app_fields(&self) -> (&str, &str) {
        self.app.as_ref().map_or(("隐身模式", ""), |app| {
            let name = app.name.as_str();
            (
                app.title.as_ref().map_or(name, |title| title.as_str()),
                name,
            )
        })
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Inclusion {
    pub app: AppMode,
    pub screen: bool,
    pub app_reason: Option<&'static str>,
    pub screen_reason: Option<&'static str>,
    pub waiting_for_hide: bool,
    pub clear: bool,
}

#[cfg(test)]
impl Attachment {
    pub fn fixture(app: AppMode, screen: bool) -> Self {
        Self {
            app: (app != AppMode::Off).then(|| AppInfo {
                name: Zeroizing::new("Editor.exe".to_owned()),
                title: (app == AppMode::WithTitle)
                    .then(|| Zeroizing::new("夜航计划.txt · 编辑器".to_owned())),
            }),
            screen: screen.then(|| {
                super::mosaic::protect(96, 60, &mut super::mosaic::sample_desktop(0)).unwrap()
            }),
        }
    }
}

#[cfg(any(windows, test))]
pub(super) fn from_observation(result: super::native::Collection) -> (Attachment, Inclusion) {
    use super::native::Omitted;
    let reason = |why: &Omitted| match why {
        Omitted::Off => None,
        Omitted::Excluded => Some("前台程序已排除"),
        Omitted::UnknownOwner => Some("无法识别窗口所属应用"),
        Omitted::Screen(reason) => Some(reason.message()),
        Omitted::Retry => Some("重连首轮仅发状态"),
        Omitted::Locked => Some("桌面受保护"),
        Omitted::Unavailable => Some("采集条件不足"),
        Omitted::NoCaption => Some("没有可用标题"),
    };
    let sent = Inclusion {
        app: match &result.app {
            Ok(info) if info.title.is_some() => AppMode::WithTitle,
            Ok(_) => AppMode::Name,
            Err(_) => AppMode::Off,
        },
        screen: result.screen.is_ok(),
        clear: false,
        waiting_for_hide: matches!(
            &result.screen,
            Err(Omitted::Screen(super::native::ScreenBlock::OwnWindow))
        ),
        app_reason: result.app.as_ref().err().and_then(reason),
        screen_reason: result.screen.as_ref().err().and_then(reason),
    };
    let extra = Attachment {
        app: result.app.ok(),
        screen: result.screen.ok(),
    };
    (extra, sent)
}

/// None cancels this whole operation. A privacy omission instead permits a
/// base-only report, always subject to a final independent preflight.
pub fn collect(
    scope: Scope,
    retry: bool,
    rules: &[String],
    current: impl Fn() -> bool,
    recheck: impl Fn() -> bool,
) -> Option<(Attachment, Inclusion)> {
    if !current() {
        return None;
    }
    if !scope.any() {
        return Some((Attachment::default(), Inclusion::default()));
    }
    let omit = |why| {
        Some((
            Attachment::default(),
            Inclusion {
                app_reason: (scope.app != AppMode::Off).then_some(why),
                screen_reason: scope.screen.then_some(why),
                ..Default::default()
            },
        ))
    };
    if retry {
        return omit("重连首轮仅发状态");
    }
    #[cfg(all(windows, not(test)))]
    {
        use super::native;
        let result = native::collect(
            native::Scope {
                app: scope.app,
                screen: scope.screen,
                retry,
                rules,
            },
            &current,
            recheck,
        )
        .ok()?;
        current().then(|| from_observation(result))
    }
    #[cfg(any(not(windows), test))]
    {
        let _ = (rules, recheck);
        omit("当前环境不采集")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selecting_the_same_mode_twice_never_enables_more_data() {
        let mut scope = Scope {
            screen: true,
            ..Default::default()
        };
        scope.toggle_app(AppMode::Name);
        assert_eq!(scope.app, AppMode::Name);
        scope.toggle_app(AppMode::Name);
        assert_eq!(scope.app, AppMode::Off);
        scope.toggle_app(AppMode::WithTitle);
        scope.toggle_app(AppMode::Name);
        assert_eq!(scope.app, AppMode::Name);
        assert!(scope.screen);
    }

    #[test]
    fn no_protected_input_before_validation_or_during_retry() {
        for app in [AppMode::Name, AppMode::WithTitle] {
            let scope = Scope { app, screen: true };
            assert!(collect(scope, false, &[], || false, || true).is_none());
            let (extra, included) = collect(scope, true, &[], || true, || true).unwrap();
            assert!(extra.app.is_none() && extra.screen.is_none());
            assert_eq!(included.app, AppMode::Off);
            assert_eq!(included.app_reason, included.screen_reason);
            assert_eq!(included.app_reason, Some("重连首轮仅发状态"));
        }
    }
}
