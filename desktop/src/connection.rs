//! A new input entity per step prevents undo or autofill from carrying a
//! password across destinations. The destination is frozen before secret entry.
use super::*;
use crate::{
    desktop_guard as guard,
    device::{Attempt, Failure, State},
    protocol::{Credentials, Error},
};
use gpui_kit::component::input::InputEvent;

#[derive(Default)]
pub(super) struct Form {
    stage: Step,
    epoch: u64,
    task: Option<Task<()>>,
    error: Option<&'static str>,
    animated: Option<Instant>,
}

#[derive(Default)]
enum Step {
    #[default]
    Closed,
    Site {
        address: Entity<InputState>,
        login: bool,
    },
    Account {
        site: String,
        user: Entity<InputState>,
    },
    Secret {
        site: String,
        user: Option<String>,
        input: Entity<InputState>,
        remember: bool,
    },
    Checking(Attempt, Option<Instant>),
    Removing(Option<Instant>),
    Consent {
        base: bool,
        minutes: u32,
        since: Option<Instant>,
    },
}

impl Form {
    pub fn busy(&self) -> bool {
        !matches!(self.stage, Step::Closed)
    }
    fn poll(&mut self) -> bool {
        if !self.busy() {
            return false;
        }
        if self.epoch != guard::generation() {
            self.fail("系统会话已改变，请重新操作。");
            return true;
        }
        if let Step::Removing(since) | Step::Consent { since, .. } = &mut self.stage
            && since.is_some_and(|t| t.elapsed() >= Duration::from_millis(550))
        {
            *since = None;
            return true;
        }
        if let Step::Checking(op, seen) = &mut self.stage {
            match op.poll() {
                Ok(true) => {
                    *seen = Some(Instant::now());
                    self.animated = *seen;
                    return true;
                }
                Ok(false) if seen.is_some_and(|t| t.elapsed() >= Duration::from_millis(600)) => {
                    *seen = None;
                    return true;
                }
                Ok(false) => (),
                Err(e) => {
                    self.fail(match e {
                        Error::Cancelled => "验证已取消或确认已过期，请重新配对。",
                        Error::Conflict => "绑定冲突。请在服务端核对设备，本机不会接管。",
                        Error::Invalid => "输入格式有误，请核对配对信息。",
                        Error::Identity => "无法读取设备身份。请检查 Windows 后重试。",
                        Error::Rejected => "服务已拒绝，请核对账号或设备密钥。",
                        Error::Network => "连接失败或超时，请检查网络与服务地址。",
                        Error::Unconfirmed => "没有收到可信答复。请核对服务版本与地址。",
                        Error::Limited(_) => "服务正在限流，请稍后再配对。",
                        Error::Unavailable(_) => "服务暂不可用，请稍后再配对。",
                    });
                    return true;
                }
            }
        }
        false
    }

    fn fail(&mut self, message: &'static str) {
        self.stage = Step::Closed;
        self.error = Some(message);
    }

    fn storage_error(&mut self, why: Failure) {
        self.fail(match why {
            Failure::Changed => "凭据已更改或不可读。请退出并重新核对。",
            Failure::Storage => "无法保存，尚未配对。可重试并选择仅本次运行。",
            Failure::Interrupted => "桌面状态或操作已改变，配对已取消。",
        });
    }
}

fn field(
    label: &'static str,
    mask: bool,
    value: String,
    w: &mut Window,
    cx: &mut Context<Desktop>,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(w, cx)
            .placeholder(label)
            .masked(mask)
            .default_value(value)
            .validate(move |s, _| {
                s.encode_utf16().count() <= if mask { 2048 } else { 255 }
                    && !s.chars().any(char::is_control)
            })
    })
}

// Long ASCII origins must always be readable, including the end of the host.
// Allow reliable wrapping even when a single label is wider than the panel.
pub(super) fn destination(site: &str, p: Ink) -> Div {
    let mut visible = String::new();
    for (i, c) in site.chars().enumerate() {
        if i != 0 && i % 22 == 0 {
            visible.push('\u{200b}');
        }
        visible.push(c);
    }
    bold(visible, 14., p.text).w_full()
}

impl Desktop {
    fn watch_form(&mut self, cx: &mut Context<Self>) {
        self.connect.task = Some(cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if !weak
                    .update(cx, |s, cx| {
                        if s.connect.poll() {
                            cx.notify();
                        }
                        s.connect.busy()
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        }));
    }

    fn next_on_enter(
        &self,
        input: &Entity<InputState>,
        id: Intent,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(input, w, move |s, field, evt: &InputEvent, w, cx| {
            if !matches!(evt, InputEvent::PressEnter { .. }) {
                return;
            }
            match &s.connect.stage {
                Step::Site { address, .. } if address == field => (),
                Step::Account { user, .. } if user == field => (),
                _ => return,
            }
            s.connection_action(id, w, cx);
        })
        .detach();
    }

    pub(super) fn connection_action(&mut self, id: Intent, w: &mut Window, cx: &mut Context<Self>) {
        if self.page != Page::Privacy || self.rehearse || !w.is_visible() || !w.is_window_active() {
            return;
        }
        let preview = self.host.borrow().preview();
        let window = guard::Foreground::read(w);
        let epoch = guard::generation();
        self.connect.error = None;
        if self.connect.busy() && epoch != self.connect.epoch {
            self.connect = Default::default();
            cx.notify();
            return;
        }
        let state = self.host.borrow().state();
        let mut focus = Back;
        match id {
            ReviewShare
                if matches!(state, State::Paired { .. })
                    && !self.host.borrow().snapshot().active
                    && !self.connect.busy() =>
            {
                self.connect.epoch = epoch;
                self.connect.stage = Step::Consent {
                    base: false,
                    minutes: 30,
                    since: Some(Instant::now()),
                };
                self.watch_form(cx);
                focus = AllowBase;
            }
            AllowBase | Timed15 | Timed30 | Timed60 | UntilStop => {
                let Step::Consent {
                    base,
                    minutes,
                    since,
                } = &mut self.connect.stage
                else {
                    return;
                };
                match id {
                    AllowBase => *base = !*base,
                    Timed15 => *minutes = 15,
                    Timed30 => *minutes = 30,
                    Timed60 => *minutes = 60,
                    _ => *minutes = 0,
                }
                *since = Some(Instant::now());
                focus = id;
            }
            StartShare => {
                let Step::Consent {
                    base: true,
                    minutes,
                    since,
                } = self.connect.stage
                else {
                    return;
                };
                if since.is_some() {
                    return;
                }
                self.connect = Default::default();
                if !preview
                    && (self.interval != self.profile.interval
                        || !self
                            .profile
                            .prepare_grant(|| epoch == guard::generation() && window.valid()))
                {
                    self.connect
                        .fail("设置已更改或不可读，请重开窗口核对后再授权。");
                    cx.notify();
                    return;
                }
                if self
                    .host
                    .borrow_mut()
                    .start(minutes, epoch, window, &self.profile)
                {
                    Self::observe_reports(cx);
                    focus = Pause;
                } else {
                    self.connect
                        .fail("无法开始分享。请核对凭据与桌面状态，必要时重新配对。");
                }
            }
            KeyMethod | LoginMethod | EditSite if state == State::Local => {
                let (login, value) = match (&self.connect.stage, id) {
                    (Step::Account { site, .. }, EditSite) => (true, site.clone()),
                    (Step::Secret { site, user, .. }, EditSite) => (user.is_some(), site.clone()),
                    (Step::Site { address, .. }, KeyMethod | LoginMethod) => {
                        (id == LoginMethod, address.read(cx).value().to_string())
                    }
                    (Step::Closed, KeyMethod | LoginMethod) => (
                        id == LoginMethod,
                        if preview {
                            "https://demo.example".into()
                        } else {
                            String::new()
                        },
                    ),
                    _ => return,
                };
                let address = field("https://", false, value, w, cx);
                self.next_on_enter(&address, Continue, w, cx);
                address.update(cx, |v, cx| v.focus(w, cx));
                self.connect.epoch = epoch;
                self.connect.stage = Step::Site { address, login };
                self.watch_form(cx);
                cx.notify();
                return;
            }
            Continue => {
                let (site, user) = match &self.connect.stage {
                    Step::Site { address, login } => {
                        let Some(site) = protocol::origin(&address.read(cx).value()) else {
                            self.connect.error =
                                Some("请核对服务地址。只填写源站与端口，不含路径或用户信息。");
                            cx.notify();
                            return;
                        };
                        if *login {
                            let user = field(
                                "用户名",
                                false,
                                if preview {
                                    "Fixture".into()
                                } else {
                                    String::new()
                                },
                                w,
                                cx,
                            );
                            self.next_on_enter(&user, Continue, w, cx);
                            user.update(cx, |v, cx| v.focus(w, cx));
                            self.connect.stage = Step::Account { site, user };
                            cx.notify();
                            return;
                        }
                        (site, None)
                    }
                    Step::Account { site, user } => {
                        let user = user.read(cx).value();
                        if user.trim().is_empty() || user.encode_utf16().count() > 128 {
                            self.connect.error = Some("请输入用户名，最多 128 个字符。");
                            cx.notify();
                            return;
                        }
                        (site.clone(), Some(user.to_string()))
                    }
                    _ => return,
                };
                let input = field(
                    if user.is_some() {
                        "输入密码"
                    } else {
                        "输入设备密钥"
                    },
                    true,
                    if preview {
                        "fixture-only".into()
                    } else {
                        String::new()
                    },
                    w,
                    cx,
                );
                // Enter auto-repeat must never cross from a secret field
                // into a network dispatch. Verification needs explicit focus.
                input.update(cx, |v, cx| v.focus(w, cx));
                self.connect.stage = Step::Secret {
                    site,
                    user,
                    input,
                    remember: false,
                };
                cx.notify();
                return;
            }
            Verify => {
                let Step::Secret {
                    site,
                    user,
                    input,
                    remember,
                } = &self.connect.stage
                else {
                    return;
                };
                let secret = input.read(cx).value();
                let credentials = match user {
                    Some(username) if !secret.is_empty() => Credentials::Account {
                        username: username.clone(),
                        password: secret.to_string(),
                    },
                    None if protocol::valid_key(&secret) => Credentials::Key(secret.to_string()),
                    _ => {
                        self.connect.error =
                            Some("请填写密码或有效的设备密钥。密钥限可见 ASCII 字符，不含空格。");
                        cx.notify();
                        return;
                    }
                };
                match self
                    .host
                    .borrow_mut()
                    .begin(site, credentials, *remember, epoch, window)
                {
                    Ok(op) => {
                        self.connect.stage = Step::Checking(op, None);
                        focus = CancelDevice;
                    }
                    Err(e) => self.connect.storage_error(e),
                }
            }
            AcceptDevice if matches!(&self.connect.stage,Step::Checking(op,None) if op.ready()) => {
                let Step::Checking(op, _) = std::mem::take(&mut self.connect.stage) else {
                    return;
                };
                let valid =
                    || w.is_visible() && w.is_window_active() && (preview || window.valid());
                match self.host.borrow_mut().accept(op, valid) {
                    Ok(()) => self.connect.animated = Some(Instant::now()),
                    Err(e) => self.connect.storage_error(e),
                }
            }
            ForgetDevice if !self.connect.busy() && state != State::Local => {
                self.connect.stage = Step::Removing(Some(Instant::now()));
                self.connect.epoch = epoch;
                self.watch_form(cx);
                focus = CancelDevice;
            }
            RemoveDevice if matches!(self.connect.stage, Step::Removing(None)) => {
                self.host.borrow_mut().forget();
                self.connect = Default::default();
            }
            CancelDevice => self.connect = Default::default(),
            _ => return,
        }
        self.keys[focus as usize].focus(w, cx);
        cx.notify();
    }

    pub(super) fn device_panel(&self, mut panel: Div, w: &mut Window, cx: &Context<Self>) -> Div {
        let p = self.ink;
        let host = self.host.borrow();
        let state = host.state();
        let preview = host.preview();
        let option = |id, label: &'static str, selected| {
            self.button(id, label, selected, cx)
                .when(
                    !selected && matches!(id, KeyMethod | LoginMethod | AllowBase | ForgetDevice),
                    |b| b.border_color(rgb(p.muted)),
                )
                .when(id == RemoveDevice, |b| {
                    b.text_color(rgb(p.danger)).border_color(rgb(p.danger))
                })
                .child(label)
                .a11y_disabled(false)
        };
        let button = |id, label| option(id, label, false);
        let pending = |label: &'static str| {
            row()
                .h(px(36.))
                .px(px(11.))
                .rounded(px(8.))
                .bg(rgb(p.base))
                .text_size(px(14.))
                .text_color(rgb(p.quiet))
                .id("confirm-wait")
                .role(Role::Button)
                .aria_label(label)
                .child(label)
                .a11y_disabled(true)
        };
        let note = |s: &'static str| text(s, 13., p.quiet);
        let actions = || row().flex_wrap().gap(px(8.));
        let label = |s: &'static str| bold(s, 14., p.text);
        let modes = |login| {
            actions()
                .child(option(KeyMethod, "设备密钥", login == Some(false)))
                .child(option(LoginMethod, "账号登录", login == Some(true)))
        };
        let report = host.snapshot();
        let title = match self.connect.stage {
            Step::Consent { .. } => "核对本轮分享",
            Step::Removing(_) => "解除本机配对",
            Step::Checking(ref op, _) if op.ready() => "确认配对来源",
            Step::Checking(..) => "正在验证",
            _ if state == State::Locked => "凭据待核对",
            _ if state == State::RemovalFailed => "凭据未完全移除",
            _ if state != State::Local => {
                if preview {
                    "已模拟配对"
                } else {
                    "设备已配对"
                }
            }
            _ => "连接设备",
        };
        let done = matches!(state, State::Paired { .. });
        let icon = motion::lock(self.connect.animated, done, p.accent, w, cx);
        panel = panel.child(
            row()
                .gap(px(10.))
                .child(icon)
                .child(bold(title, 18., p.text)),
        );
        if preview {
            panel = panel.child(text("离线示例 · 请勿输入真实凭据", 13., p.accent));
        }
        if let Some(error) = self.connect.error {
            panel = panel.child(text(error, 14., p.danger));
        }
        if let Some(site) = host.origin()
            && !matches!(self.connect.stage, Step::Consent { .. })
        {
            panel = panel.child(destination(site, p));
        }
        match &self.connect.stage {
            Step::Consent {
                base,
                minutes,
                since,
            } => {
                let mut choices = actions();
                for (id, name, m) in [
                    (Timed15, "15 分钟", 15),
                    (Timed30, "30 分钟", 30),
                    (Timed60, "60 分钟", 60),
                    (UntilStop, "直到暂停", 0),
                ] {
                    choices = choices.child(option(id, name, *minutes == m));
                }
                let action = if preview {
                    "开始模拟"
                } else {
                    "确认开始分享"
                };
                let notice = format!(
                    "每 {} 秒发送在线或离开状态、电量、供电、屏幕状态、版本和会话标识。每轮先用指纹核对绑定。",
                    self.interval
                );
                let scope = if *minutes == 0 {
                    "仅设备状态 · 直到暂停或退出".into()
                } else {
                    format!("仅设备状态 · {minutes} 分钟")
                };
                panel
                    .child(text(notice, 13., p.quiet))
                    .child(note(
                        "不发送 CPU、内存、标题或图片。收起后继续，主动退出时会尝试通知服务。",
                    ))
                    .child(actions().child(option(
                        AllowBase,
                        if *base {
                            "已选择设备状态"
                        } else {
                            "选择设备状态"
                        },
                        *base,
                    )))
                    .child(label("自动停止"))
                    .child(choices)
                    .child(note("分享至"))
                    .child(destination(host.origin().unwrap_or_default(), p))
                    .child(if *base {
                        text(scope, 14., p.text)
                    } else {
                        note("请先选择设备状态，确认后才会开始。")
                    })
                    .child(actions().child(button(CancelDevice, "取消")).child(
                        if *base && since.is_none() {
                            button(StartShare, action).into_any_element()
                        } else {
                            pending(action).into_any_element()
                        },
                    ))
            }
            Step::Closed if state == State::Local => panel
                .child(note(
                    "选择配对方式。验证会发送设备指纹，配对后仍需单独授权才能分享。",
                ))
                .child(modes(None)),
            Step::Closed => {
                let status = match state {
                    State::Locked => {
                        "凭据不可读或已更换。请用原 Windows 账户重开核对，或移除本机配对。"
                    }
                    State::RemovalFailed => {
                        "已停用内存密钥。Windows 可能仍有凭据，请重试移除或重开核对。"
                    }
                    State::Paired { remembered: true } => {
                        "密钥保存在当前用户的 Windows 凭据管理器。重启后不会恢复分享。"
                    }
                    _ => "仅本次运行有效。退出后需要重新配对。",
                };
                panel.child(note(status)).child(
                    actions()
                        .when(done && !report.active, |e| {
                            e.child(button(ReviewShare, "核对分享范围"))
                        })
                        .child(button(
                            ForgetDevice,
                            if state == State::RemovalFailed {
                                "重试移除"
                            } else {
                                "解除配对"
                            },
                        )),
                )
            }
            Step::Account { site, user } => panel
                .child(destination(site, p))
                .child(label("用户名"))
                .child(Input::new(user).aria_label("用户名"))
                .child(
                    actions()
                        .child(button(Continue, "下一步"))
                        .child(button(EditSite, "重填地址"))
                        .child(button(CancelDevice, "取消")),
                ),
            Step::Site { address, login } => panel
                .child(modes(Some(*login)))
                .child(label("服务地址"))
                .child(Input::new(address).aria_label("服务地址"))
                .child(note("只填写 HTTPS 源站，可带端口。仅本机回环允许 HTTP。"))
                .child(
                    actions()
                        .child(button(Continue, "下一步"))
                        .child(button(CancelDevice, "取消")),
                ),
            Step::Secret {
                site,
                user,
                input,
                remember,
            } => {
                let name = if user.is_some() {
                    "密码"
                } else {
                    "设备密钥"
                };
                panel.when_some(user.as_ref(),|e,user|e.child(text(format!("账号  {user}"),14.,p.text).w_full().truncate())).child(label(name)).child(Input::new(input).aria_label(name))
                    .when(!preview, |e|e.child(row().justify_between().child(text("记住设备密钥",14.,p.text))
                        .child(Switch::new("remember-device").accessibility_label("使用 Windows 凭据管理器记住设备密钥")
                         .checked(*remember).color(rgb(p.accent)).on_change(cx.listener(|s,v:&bool,_,cx|{
                            if let Step::Secret{remember,..}=&mut s.connect.stage {*remember = *v; cx.notify();}
                         })))))
                    .child(note(if user.is_some(){"会向服务发送账号、密码、电脑名和设备指纹。换钥可能创建设备，密码与登录令牌不保存。"}else{"仅发送设备密钥和本机指纹以核对绑定。不会接管其他设备。"}))
                    .child(note("核对下方地址后，点击验证或按 Tab 选择验证按钮。"))
                    .child(destination(site,p))
                    .child(actions().child(button(Verify,if preview {"模拟验证"}else{"验证设备"})).child(button(EditSite,"重填")).child(button(CancelDevice,"取消")))
            }
            Step::Checking(op, seen) => panel
                .child(destination(op.origin(), p))
                .child(note(if !op.ready() {
                    "正在等待服务答复，尚未配对。"
                } else if op.remember() {
                    "请在 20 秒内确认。将密钥保存到 Windows 凭据管理器，不会开始分享。"
                } else {
                    "请在 20 秒内确认。仅本次运行有效，不会开始分享。"
                }))
                .child(actions().child(button(CancelDevice, "取消")).when(
                    op.ready() && seen.is_none(),
                    |b| {
                        b.child(button(
                            AcceptDevice,
                            if preview {
                                "确认模拟配对"
                            } else {
                                "确认配对"
                            },
                        ))
                    },
                )),
            Step::Removing(since) => panel
                .child(note(
                    "将停止本机分享，清除本机密钥和回执。服务端设备、密钥与已上传内容仍会保留。",
                ))
                .child(
                    actions()
                        .child(button(CancelDevice, "取消"))
                        .child(if since.is_none() {
                            button(RemoveDevice, "确认解除").into_any_element()
                        } else {
                            pending("确认解除").into_any_element()
                        }),
                ),
        }
    }
}
