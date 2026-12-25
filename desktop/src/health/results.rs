use super::*;
use conflict::Conflict;
use device::State;
use privacy::AppMode;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tone {
    Quiet,
    Good,
    Warn,
    Error,
}
use Tone::*;

// Only fixed names and fixed diagnostic outcomes are eligible for export.
// Display details, including the report receipt and latency, stay in the UI.
pub(super) struct Line {
    pub name: &'static str,
    pub value: &'static str,
    pub tone: Tone,
    pub note: Option<String>,
}

impl Line {
    fn new(name: &'static str, value: &'static str, tone: Tone) -> Self {
        Self {
            name,
            value,
            tone,
            note: None,
        }
    }

    fn note(mut self, message: impl Into<String>) -> Self {
        self.note = Some(message.into());
        self
    }
}

pub(super) struct Results {
    pub local: [Line; 5],
    pub pairing: Line,
    pub activity: Line,
    pub scope: [Line; 2],
    pub legacy: Line,
    pub probe: Line,
}

impl Results {
    pub fn summary(&self) -> String {
        let mut out = String::from("Neko Status · 服务体检");
        // Activity and scope include the user's privacy choices. Only include
        // the state of pairing, legacy compatibility and the anonymous test.
        for row in self
            .local
            .iter()
            .chain([&self.pairing, &self.legacy, &self.probe])
        {
            out.push_str("\r\n");
            out.push_str(row.name);
            out.push_str(" · ");
            out.push_str(row.value);
        }
        out
    }
}

fn sample(history: &History, now: u64) -> Line {
    let row = |value, tone| Line::new("系统采样", value, tone);
    let Some(s) = history.current(now) else {
        return row("暂无有效读数", Warn).note("等待下一次采样。休眠前的读数不会继续使用。");
    };
    let power = s
        .power
        .is_some_and(|p| p.plugged.is_some() || p.battery.is_some() || p.absent);
    match (s.cpu, s.memory, power) {
        (Some(_), Some(_), true) => row("正常", Good),
        (None, Some(_), true) if history.warming_up() => row("正在计算 CPU", Quiet),
        (None, None, false) => row("采样失败", Error).note("稍后会自动重试。"),
        _ => {
            let mut missing = vec![];
            if s.cpu.is_none() {
                missing.push("CPU");
            }
            if s.memory.is_none() {
                missing.push("内存");
            }
            if !power {
                missing.push("电源");
            }
            row("部分读数缺失", Warn)
                .note(format!("{}暂不可用，稍后会自动重试。", missing.join("、")))
        }
    }
}

fn pairing(state: State) -> Line {
    let row = |value, tone| Line::new("设备配对", value, tone);
    match state {
        State::Local => row("未配对", Quiet),
        State::Paired { remembered: true } => row("已记住", Quiet),
        State::Paired { remembered: false } => row("仅本次运行", Quiet),
        State::Locked => {
            row("凭据待核对", Error).note("请用原 Windows 账户重新打开，或移除本机配对。")
        }
        State::RemovalFailed => row("未完全移除", Error).note("请在上报与隐私中重试移除。"),
    }
}

fn legacy(block: Option<Conflict>) -> Line {
    let row = |value, tone| Line::new("旧版兼容", value, tone);
    match block {
        Some(Conflict::Running) => row("上次发现旧版运行", Warn),
        Some(Conflict::Configured) => row("上次发现旧版启动项", Warn),
        Some(Conflict::Unknown) => row("上次无法确认", Warn),
        _ => row("暂无结果", Quiet),
    }
}

fn scope(report: &sharing::Snapshot) -> [Line; 2] {
    let app = match (report.active, report.scope.app) {
        (true, AppMode::Name) => "仅应用名",
        (true, AppMode::WithTitle) => "应用与窗口标题",
        _ => "已关闭",
    };
    let screen = if report.active && report.scope.screen {
        "本次已授权"
    } else {
        "已关闭"
    };
    [
        Line::new("应用授权", app, Quiet),
        Line::new("截图上报", screen, Quiet),
    ]
}

impl Desktop {
    fn settings_check(&self) -> Line {
        let row = |value, tone| Line::new("本机设置", value, tone);
        let panel = &self.health;
        match &panel.local {
            None if panel.task.is_some() => row("检测中…", Quiet),
            None => row("未检测", Quiet),
            Some(check) if !check.source.matches(&self.profile) => row("请重新检测", Quiet),
            Some(check) => match check.file {
                FileStatus::Changed => {
                    row("已变化", Warn).note("请重新打开窗口核对设置，再授权上报。")
                }
                FileStatus::Unreadable => {
                    row("无法读取", Error).note("请恢复本机设置后重新打开窗口。")
                }
                _ if self.save_failed => row("保存失败", Error).note("请检查本机目录的写入权限。"),
                _ if self.profile.rules_pending() => {
                    row("排除名单未确认", Warn).note("请在上报与隐私中重新核对排除名单。")
                }
                FileStatus::Saved => row("已读取", Good),
                FileStatus::Initial => row("尚未保存", Quiet),
            },
        }
    }

    fn startup_check(&self) -> Line {
        let row = |value, tone| Line::new("开机自启动", value, tone);
        #[cfg(windows)]
        if let Some(check) = &self.health.local {
            use startup::State;
            return match check.startup {
                State::Off => row("已关闭", Quiet),
                State::Registered => row("已登记", Good),
                State::DisabledByWindows => {
                    row("系统已禁用", Warn).note("可从设置打开 Windows 启动应用并恢复。")
                }
                State::Unconfirmed => {
                    row("已登记，待确认", Warn).note("请在 Windows 启动应用中确认是否启用。")
                }
                State::Other => row("同名启动项", Warn).note("请先在原位置关闭同名启动项。"),
                State::Unavailable => {
                    row("无法读取", Error).note("请核对程序位置及启动项后重新检测。")
                }
            };
        }
        if self.health.task.is_some() {
            row("检测中…", Quiet)
        } else {
            row("未检测", Quiet)
        }
    }

    pub(super) fn results(&self) -> Results {
        let local = self.local_available();
        let registered = desktop_guard::monitor_ready();
        let tray = match (local, self.tray) {
            (false, _) => Line::new("系统托盘", "未检测", Quiet),
            (true, true) => Line::new("系统托盘", "可用", Good),
            _ => Line::new("系统托盘", "不可用", Warn).note("请保持窗口打开，或最小化到任务栏。"),
        };
        let session = match (local, registered) {
            (false, _) => Line::new("会话通知", "未检测", Quiet),
            (true, true) => Line::new("会话通知", "已登记", Good),
            _ => Line::new("会话通知", "等待 Windows", Warn)
                .note("会自动重试。恢复后即可测试连接和上报。"),
        };
        let host = self.host.borrow();
        let report = host.snapshot();
        let state = host.state();
        let probe = |value, tone| Line::new("服务器连接", value, tone);
        let probe = if !local || !registered {
            probe("未测试", Quiet)
        } else if let Some(check) = self.connect.paired_test(&host) {
            let (status, note, failed) = check.diagnostic();
            let mut line = probe(status, if failed { Warn } else { Quiet });
            line.note = note;
            line
        } else if state == State::Local && !self.storage_unavailable() {
            probe("未测试", Quiet).note("可在上报与隐私中先测试地址，再配对。")
        } else {
            probe("未测试", Quiet)
        };
        let mut activity = Line::new("上报状态", report.status, Quiet);
        if report.start_issue.is_some() || report.can_retry || report.legacy_block.is_some() {
            activity.tone = Warn;
        }
        if report.has_session {
            activity.note = Some(report.detail.clone());
        }
        Results {
            local: [
                sample(&self.history, self.now()),
                self.settings_check(),
                tray,
                session,
                self.startup_check(),
            ],
            pairing: if local {
                pairing(state)
            } else {
                Line::new("设备配对", self.pairing_text(), Quiet)
            },
            activity,
            scope: scope(&report),
            legacy: legacy(report.legacy_block),
            probe,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AppMode, Conflict, History, Line, Results, State, Tone::*, legacy, pairing, sample, scope,
    };
    use crate::{monitor, privacy, sharing};
    use monitor::{Power, Times};

    #[test]
    fn unavailable_and_disabled_are_never_successes() {
        assert_eq!(pairing(State::Local).tone, Quiet);
        assert_eq!(pairing(State::Locked).tone, Error);
        assert_eq!(legacy(None).tone, Quiet);
        assert_eq!(legacy(Some(Conflict::Unknown)).tone, Warn);
        assert!(
            scope(&sharing::Snapshot::default())
                .iter()
                .all(|s| s.tone == Quiet && s.value == "已关闭")
        );

        let mut history = History::default();
        let now = history.demo(false, false);
        assert_eq!(sample(&history, now).tone, Good);
        assert_eq!(sample(&history, now + 15_000).tone, Warn);
        let now = history.demo(false, true);
        assert_eq!(sample(&history, now).tone, Error);

        let mut history = History::default();
        for at in [1, 2] {
            history.observe(
                at,
                String::new(),
                Some(Times {
                    idle: at,
                    kernel: at * 2,
                    user: 0,
                    processors: 1,
                }),
                Some((50, 30)),
                Some(Power::default()),
            );
        }
        assert_eq!(sample(&history, 2).tone, Warn);
    }

    #[test]
    fn summary_excludes_addresses_receipts_notes_and_authorization_choices() {
        let private = "https://example.invalid/ SyntheticAccount editor.exe synthetic-key";
        let report = sharing::Snapshot {
            active: true,
            scope: privacy::Scope {
                app: AppMode::WithTitle,
                screen: true,
            },
            ..Default::default()
        };
        let results = Results {
            local: std::array::from_fn(|_| Line::new("本机", "未检测", Quiet).note(private)),
            pairing: pairing(State::Local).note(private),
            activity: Line::new("上报状态", private, Error).note(private),
            scope: scope(&report),
            legacy: legacy(None),
            probe: Line::new("服务器连接", "未测试", Quiet).note(private),
        };
        let text = results.summary();
        assert!(text.contains("服务器连接 · 未测试"));
        for hidden in [
            "SyntheticAccount",
            "example.invalid",
            "editor.exe",
            "synthetic-key",
            "标题",
            "截图",
        ] {
            assert!(!text.contains(hidden));
        }
    }
}
