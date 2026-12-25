use super::*;
use gpui_kit::component::input::InputEvent;
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Address,
    Login,
    Register,
    Password,
    Profile,
}

pub(super) struct Editor {
    pub mode: Mode,
    pub readiness: Option<connection::Readiness>,
    pub baseline: Option<protocol::account::Profile>,
    pub conflicts: [bool; 2],
    pub inputs: Vec<(&'static str, Entity<InputState>)>,
    pub remember: bool,
    pub error: Option<(usize, &'static str)>,
}

impl Editor {
    pub fn new(
        mode: Mode,
        first: String,
        baseline: Option<&protocol::account::Profile>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Self {
        let readiness = (mode == Mode::Address).then(|| connection::Readiness::for_address(&first));
        let mut inputs = vec![];
        let mut entry = |label, hint, secret, value| {
            let index = inputs.len();
            let input = connection::field(hint, secret, value, w, cx);
            cx.subscribe_in(&input, w, move |s, field, event: &InputEvent, w, cx| {
                let Some(editor) = &mut s.user.editor else {
                    return;
                };
                if s.user.waiting
                    || editor.conflict().is_some()
                    || s.user.confirm.is_some()
                    || editor
                        .inputs
                        .get(index)
                        .is_none_or(|(_, input)| input != field)
                {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        if mode == Mode::Address {
                            editor.readiness =
                                Some(connection::Readiness::for_address(&field.read(cx).value()));
                        }
                        editor.error = None;
                        s.user.warning = None;
                    }
                    InputEvent::PressEnter { .. } => {
                        if !editor.validate(index, w, cx) {
                            cx.notify();
                            return;
                        }
                        if let Some((_, next)) = editor.inputs.get(index + 1) {
                            next.update(cx, |v, cx| v.focus(w, cx));
                        } else if mode == Mode::Address {
                            s.account_action(EnterServer, w, cx);
                        } else if mode == Mode::Login && !s.account_preview() {
                            s.account_action(SubmitAccount, w, cx);
                        }
                        // Do not move onto a submit button under a held key.
                        // Creation and password changes require Tab or a click.
                    }
                    _ => return,
                }
                cx.notify();
            })
            .detach();
            inputs.push((label, input));
        };
        match mode {
            Mode::Address => entry("服务器地址", "https://status.example.com", false, first),
            Mode::Login | Mode::Register => {
                entry(
                    "用户名",
                    if mode == Mode::Register {
                        "2–32 个字符"
                    } else {
                        "请输入用户名"
                    },
                    false,
                    first,
                );
                entry(
                    "密码",
                    if mode == Mode::Register {
                        "至少 6 位"
                    } else {
                        "请输入密码"
                    },
                    true,
                    String::new(),
                );
                if mode == Mode::Register {
                    entry("确认密码", "请再输入一次密码", true, String::new());
                }
            }
            Mode::Profile => {
                entry("用户名", "2–32 个字符", false, first);
                let email = baseline.and_then(|v| v.email.clone()).unwrap_or_default();
                entry("电子邮箱（选填）", "name@example.com", false, email);
            }
            Mode::Password => {
                entry("当前密码", "请输入当前密码", true, String::new());
                entry("新密码", "至少 6 位", true, String::new());
                entry("确认新密码", "请再输入一次新密码", true, String::new());
            }
        }
        inputs[0].1.update(cx, |v, cx| v.focus(w, cx));
        Self {
            mode,
            readiness,
            baseline: baseline.cloned(),
            conflicts: [false; 2],
            inputs,
            remember: false,
            error: None,
        }
    }

    pub fn seconds(&self, site: &str) -> u64 {
        match self.mode {
            Mode::Address => 0,
            Mode::Login => Operation::Login.seconds(site),
            Mode::Register => protocol::REGISTRATION.seconds(site),
            Mode::Password => Operation::Password.seconds(site),
            Mode::Profile => Operation::Edit
                .seconds(site)
                .max(Operation::Me.seconds(site)),
        }
    }

    pub(super) fn get(&self, i: usize, cx: &App) -> Zeroizing<String> {
        Zeroizing::new(self.inputs[i].1.read(cx).value().to_string())
    }

    fn validate(&mut self, through: usize, w: &mut Window, cx: &mut Context<Desktop>) -> bool {
        let first = self.get(0, cx);
        let message = match self.mode {
            Mode::Address if first.trim().is_empty() => Some("请输入服务器地址。"),
            Mode::Address if protocol::origin(&first).is_none() => Some(connection::INVALID_SERVER),
            Mode::Register if !protocol::valid_registration_name(&first) => {
                Some("用户名需 2–32 个字符，可用中文、英文、数字和下划线。")
            }
            Mode::Password if first.is_empty() => Some("请输入当前密码。"),
            Mode::Login if !protocol::account::valid_name(&first) => {
                Some("请输入有效用户名，最多 128 个字符。")
            }
            _ => None,
        };
        self.error = message.map(|reason| (0, reason));
        if self.error.is_none() && through >= 1 {
            let pass = self.get(1, cx);
            self.error = match self.mode {
                Mode::Login if pass.is_empty() => Some((1, "请输入密码。")),
                Mode::Register | Mode::Password if pass.len() > 72 => {
                    Some((1, "密码过长，最多 72 字节（约 24 个汉字）。"))
                }
                Mode::Register | Mode::Password
                    if !protocol::valid_registration_password(&pass) =>
                {
                    Some((1, "密码至少 6 位，不能包含控制字符。"))
                }
                Mode::Password if first == pass => Some((1, "请使用和当前密码不同的新密码。")),
                Mode::Register | Mode::Password if through == 2 && pass != self.get(2, cx) => {
                    Some((2, "两次输入的密码不一致。"))
                }
                _ => None,
            };
        }
        if let Some((idx, _)) = self.error {
            self.inputs[idx].1.update(cx, |v, cx| v.focus(w, cx));
            return false;
        }
        true
    }

    pub fn target(&mut self, w: &mut Window, cx: &mut Context<Desktop>) -> Option<String> {
        if self.mode != Mode::Address || !self.validate(0, w, cx) {
            return None;
        }
        protocol::origin(&self.get(0, cx))
    }

    pub fn submit(
        &mut self,
        site: &str,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Option<Action> {
        if self.mode == Mode::Address || !self.validate(self.inputs.len() - 1, w, cx) {
            return None;
        }
        let name = self.get(0, cx);
        let password = self.get(1, cx);
        Some(match self.mode {
            Mode::Login => Action::Login {
                site: site.to_owned(),
                name,
                password,
                remember: self.remember,
            },
            Mode::Register => Action::Register {
                site: site.to_owned(),
                name,
                password,
            },
            Mode::Password => Action::Password {
                current: name,
                next: password,
            },
            Mode::Address | Mode::Profile => return None,
        })
    }
}
