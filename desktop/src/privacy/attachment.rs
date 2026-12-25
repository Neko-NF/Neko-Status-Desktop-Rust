//! The UI only sees Scope and Inclusion. A report can contain a title only
//! from the guarded reader, and a picture only from the quantizing encoder.
use super::Protected;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Scope {
    pub title: bool,
    pub screen: bool,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match (self.title, self.screen) {
            (false, false) => "仅设备状态",
            (true, false) => "状态与标题",
            (false, true) => "状态与保护图",
            (true, true) => "状态、标题与保护图",
        }
    }
}

pub struct Caption {
    pub name: Zeroizing<String>,
    pub title: Zeroizing<String>,
}

#[derive(Default)]
pub struct Attachment {
    pub caption: Option<Caption>,
    pub screen: Option<Protected>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Inclusion {
    pub title: bool,
    pub screen: bool,
    pub title_reason: Option<&'static str>,
    pub screen_reason: Option<&'static str>,
}

#[cfg(test)]
impl Attachment {
    pub fn fixture(title: bool, screen: bool) -> Self {
        Self {
            caption: title.then(|| Caption {
                name: Zeroizing::new("Editor.exe".to_owned()),
                title: Zeroizing::new("夜航计划.txt · 编辑器".to_owned()),
            }),
            screen: screen.then(|| {
                super::mosaic::protect(96, 60, &mut super::mosaic::sample_desktop(0)).unwrap()
            }),
        }
    }
}

/// None cancels this whole operation. A privacy omission instead permits a
/// base-only report, always subject to a final independent preflight.
pub fn collect(
    scope: Scope,
    retry: bool,
    rules: &[String],
    current: impl Fn() -> bool,
) -> Option<(Attachment, Inclusion)> {
    if !current() {
        return None;
    }
    if !scope.title && !scope.screen {
        return Some((Attachment::default(), Inclusion::default()));
    }
    if retry {
        return Some((
            Attachment::default(),
            Inclusion {
                title_reason: scope.title.then_some("重连首轮仅发状态"),
                screen_reason: scope.screen.then_some("重连首轮仅发状态"),
                ..Default::default()
            },
        ));
    }
    #[cfg(all(windows, not(test)))]
    {
        use super::native::{self, Omitted};
        let result = native::collect(
            native::Scope {
                title: scope.title,
                screen: scope.screen,
                retry,
                rules,
            },
            &current,
        )
        .ok()?;
        if !current() {
            return None;
        }
        let reason = |why: &Omitted| match why {
            Omitted::Off => None,
            Omitted::Excluded => Some("前台程序已排除"),
            Omitted::Retry => Some("重连首轮仅发状态"),
            Omitted::Locked => Some("桌面受保护"),
            Omitted::Unavailable => Some("采集条件不足"),
            Omitted::NoCaption => Some("没有可用标题"),
        };
        let sent = Inclusion {
            title: result.title.is_ok(),
            screen: result.screen.is_ok(),
            title_reason: result.title.as_ref().err().and_then(reason),
            screen_reason: result.screen.as_ref().err().and_then(reason),
        };
        let extra = Attachment {
            caption: result.title.ok().map(|c| Caption {
                name: c.name,
                title: c.title,
            }),
            screen: result.screen.ok(),
        };
        Some((extra, sent))
    }
    #[cfg(any(not(windows), test))]
    {
        let _ = rules;
        Some((
            Attachment::default(),
            Inclusion {
                title_reason: scope.title.then_some("当前环境不采集"),
                screen_reason: scope.screen.then_some("当前环境不采集"),
                ..Default::default()
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_protected_input_before_validation_or_during_retry() {
        let scope = Scope {
            title: true,
            screen: true,
        };
        assert!(collect(scope, false, &[], || false).is_none());
        let (extra, included) = collect(scope, true, &[], || true).unwrap();
        assert!(extra.caption.is_none() && extra.screen.is_none());
        assert_eq!(included.title_reason, included.screen_reason);
        assert_eq!(included.title_reason, Some("重连首轮仅发状态"));
    }
}
