//! Account creation is a single, explicit operation. Never carry its password
//! into device pairing or assume cancellation undoes an account on the server.
use super::*;
use protocol::Registration;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use zeroize::Zeroizing;

pub(super) const UNKNOWN: &str = "未确认注册结果，账号可能已创建。请先尝试登录。";

pub(super) struct Draft {
    pub site: String,
    pub name: Entity<InputState>,
    pub password: Entity<InputState>,
    pub confirm: Entity<InputState>,
    pub remaining: u64,
    invalid: Option<(Part, &'static str)>,
}

pub(super) struct Pending {
    stop: Arc<AtomicBool>,
    receiver: mpsc::Receiver<Result<Registration, Error>>,
    pub site: String,
    pub username: Zeroizing<String>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Pending {
    pub fn poll(&self) -> Option<Result<Registration, Error>> {
        match self.receiver.try_recv() {
            Ok(reply) => Some(reply),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(Error::Unconfirmed)),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Name,
    Password,
    Confirm,
}

impl Draft {
    pub fn new(site: String, name: String, w: &mut Window, cx: &mut Context<Desktop>) -> Self {
        let name = field("2–32 个字符", false, name, w, cx);
        let password = field("至少 6 位", true, String::new(), w, cx);
        let confirm = field("再输入一次密码", true, String::new(), w, cx);
        for (part, input) in [
            (Part::Name, &name),
            (Part::Password, &password),
            (Part::Confirm, &confirm),
        ] {
            cx.subscribe_in(input, w, move |s, field, event: &InputEvent, w, cx| {
                let Step::Register(draft) = &mut s.connect.stage else {
                    return;
                };
                if draft.input(part) != field {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        if draft.invalid.is_some_and(|(at, _)| {
                            at == part || (at == Part::Confirm && part == Part::Password)
                        }) {
                            draft.invalid = None;
                        }
                        s.connect.error = None;
                    }
                    InputEvent::PressEnter { .. } => {
                        if draft.validate(part, w, cx) {
                            let next = match part {
                                Part::Name => Part::Password,
                                Part::Password => Part::Confirm,
                                Part::Confirm => return,
                            };
                            draft.input(next).update(cx, |v, cx| v.focus(w, cx));
                        }
                    }
                    _ => return,
                }
                cx.notify();
            })
            .detach();
        }
        name.update(cx, |v, cx| v.focus(w, cx));
        Self {
            invalid: None,
            remaining: protocol::REGISTRATION.seconds(&site),
            site,
            name,
            password,
            confirm,
        }
    }

    fn input(&self, part: Part) -> &Entity<InputState> {
        match part {
            Part::Name => &self.name,
            Part::Password => &self.password,
            Part::Confirm => &self.confirm,
        }
    }

    pub fn validate_all(&mut self, w: &mut Window, cx: &mut Context<Desktop>) -> bool {
        self.validate(Part::Confirm, w, cx)
    }

    fn validate(&mut self, through: Part, w: &mut Window, cx: &mut Context<Desktop>) -> bool {
        let name = self.name.read(cx).value();
        let password = self.password.read(cx).value();
        self.invalid = if !protocol::valid_registration_name(&name) {
            Some((
                Part::Name,
                "请输入 2–32 个字符，可用中文、英文字母、数字和下划线。",
            ))
        } else if through == Part::Name {
            None
        } else if password.len() > 72 {
            Some((Part::Password, "密码过长，最多 72 字节（约 24 个汉字）。"))
        } else if !protocol::valid_registration_password(&password) {
            Some((Part::Password, "密码至少 6 位，不能包含控制字符。"))
        } else if through == Part::Confirm && password != self.confirm.read(cx).value() {
            Some((Part::Confirm, "两次输入的密码不一致。"))
        } else {
            None
        };
        if let Some((part, _)) = self.invalid {
            self.input(part).update(cx, |v, cx| v.focus(w, cx));
            return false;
        }
        true
    }

    pub fn begin(
        &self,
        epoch: u64,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<Pending, &'static str> {
        let name = self.name.read(cx).value();
        let password = self.password.read(cx).value();
        let window = guard::Foreground::read(w);
        let stop = Arc::new(AtomicBool::new(false));
        if protocol::origin(&self.site).as_deref() != Some(self.site.as_str())
            || !window.valid()
            || !guard::watch(&stop, epoch)
        {
            return Err("未提交，请重新核对服务器和桌面状态。");
        }
        let username = Zeroizing::new(name.to_string());
        let worker_name = username.clone();
        let password = Zeroizing::new(password.to_string());
        let signal = stop.clone();
        let site = self.site.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("account-create".into())
            .spawn(move || {
                let response = protocol::register(&site, &worker_name, &password, &signal, || {
                    window.valid() && epoch == guard::generation()
                });
                let _ = sender.send(response);
            })
            .map_err(|_| "注册未提交，请稍后重试。")?;
        Ok(Pending {
            stop,
            receiver,
            site: self.site.clone(),
            username,
        })
    }
}

pub(super) struct Received {
    pub site: String,
    pub username: Zeroizing<String>,
    pub answer: Result<Registration, Error>,
}

impl Received {
    pub fn title(&self) -> &'static str {
        match self.answer {
            Ok(Registration::Created | Registration::LogoutUnconfirmed) => "注册成功",
            Ok(Registration::NameTaken) => "用户名已被注册",
            Err(Error::Limited(_)) => "注册过于频繁",
            Err(Error::Rejected) => "服务器拒绝注册",
            _ => "注册结果未确认",
        }
    }

    fn detail(&self) -> &'static str {
        match self.answer {
            Ok(Registration::Created) => "可用新账号登录并配对这台电脑。尚未开始上报。",
            Ok(Registration::LogoutUnconfirmed) => {
                "账号已创建，但未收到本次会话的退出确认。请在服务器核对登录记录。"
            }
            Ok(Registration::NameTaken) => "换一个用户名，或用已有账号登录。",
            Err(Error::Limited(_)) => "请稍后重试。已有账号可以直接登录。",
            Err(Error::Rejected) => "请核对服务器是否开放注册。",
            _ => UNKNOWN,
        }
    }
}

impl Desktop {
    pub(super) fn register_form(
        &self,
        panel: Div,
        draft: &Draft,
        preview: bool,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let entry = |label: &'static str, part| {
            let error = draft.invalid.filter(|(at, _)| *at == part);
            col()
                .gap(px(5.))
                .w_full()
                .child(bold(label, 14., p.text))
                .child(Input::new(draft.input(part)).aria_label(label))
                .when_some(error, |e, (_, reason)| e.child(text(reason, 14., p.danger)))
        };
        let action = |id, label| {
            self.button(id, label, false, cx)
                .child(label)
                .a11y_disabled(false)
        };
        let notice = if preview {
            "演示模式下不会创建账号。"
        } else {
            "将向此服务器发送用户名、密码、客户端标识和版本。注册后会尝试退出本次登录，不会配对设备。"
        };
        let actions = row()
            .flex_wrap()
            .gap(px(8.))
            .when(!preview && draft.remaining == 0, |e| {
                e.child(action(SubmitRegistration, "确认注册"))
            })
            .child(action(EditSite, "更改地址"))
            .child(action(CancelDevice, "取消"));
        panel
            .child(destination(&draft.site, p))
            .child(entry("用户名", Part::Name))
            .child(entry("密码", Part::Password))
            .child(entry("确认密码", Part::Confirm))
            .child(text(notice, 13., p.quiet))
            .when(draft.remaining > 0, |e| {
                e.child(text(
                    format!("{} 秒后可再次注册。", draft.remaining),
                    14.,
                    p.warning,
                ))
            })
            .child(actions)
    }

    pub(super) fn registration_result(
        &self,
        panel: Div,
        result: &Received,
        cx: &Context<Self>,
    ) -> Div {
        let p = self.ink;
        let action = |id, label| {
            self.button(id, label, false, cx)
                .child(label)
                .a11y_disabled(false)
        };
        let edit = matches!(
            result.answer,
            Ok(Registration::NameTaken) | Err(Error::Limited(_))
        );
        panel
            .child(destination(&result.site, p))
            .child(
                bold(result.username.to_string(), 14., p.text)
                    .w_full()
                    .truncate(),
            )
            .child(text(
                result.detail(),
                14.,
                if matches!(result.answer, Ok(Registration::Created)) {
                    p.text
                } else {
                    p.warning
                },
            ))
            .child(
                row()
                    .gap(px(8.))
                    .flex_wrap()
                    .child(action(LoginExisting, "去登录"))
                    .when(edit, |e| e.child(action(ChooseName, "更改用户名")))
                    .child(action(CancelDevice, "完成")),
            )
    }
}
