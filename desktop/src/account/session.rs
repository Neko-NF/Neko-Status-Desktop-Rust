use super::*;
use crate::protocol::{
    self, Error,
    account::{self, Fault, Refusal, SaveError, Session},
};
use crate::vault::account::{AccountError, AccountLoad};
use Message::{Done, Problem};

const FOLLOW_UNKNOWN: &str = "未确认更改是否生效，请重新查看关注动态后再决定是否重试。";
const RECHECK: &str = "本机登录记录已变更或无法读取。请重新检查。";
const INTERRUPTED: &str = "操作已停止。请重新检查本机的登录状态。";
const PROFILE_UNKNOWN: &str = "未确认保存结果。请先刷新个人信息，再决定是否修改。";
const PASSWORD_UNKNOWN: &str = "未确认修改结果，密码可能已更改。请重新登录核实。";
const NO_LOGOUT: &str = "本机已退出，未收到服务器的退出确认。";

impl Outcome {
    pub(super) fn publish(mut self, job: Job, valid: bool) -> Self {
        // A cancelled refresh of profile data must keep the last confirmed
        // profile. Its previous access and renewal remain usable.
        match std::mem::replace(&mut self.delivery, Delivery::Existing) {
            Delivery::Managed(tx, result) if valid => {
                let _ = tx.send(result);
            }
            Delivery::Managed(_, _) if job == Job::Remote(Operation::FollowChange) => {
                self.message = Some(Problem(FOLLOW_UNKNOWN));
            }
            Delivery::Follows(tx, result) if valid => {
                // The receiver belongs to the foreground page, never the resident.
                let _ = tx.send(result);
            }
            Delivery::Profile(profile) if valid => {
                if let State::Known(user) = &mut self.state {
                    user.profile = Some(profile);
                }
            }
            Delivery::Profile(_) if job == Job::Remote(Operation::Edit) => {
                if let State::Known(user) = &mut self.state {
                    user.profile = None;
                }
                self.message = Some(Problem(PROFILE_UNKNOWN));
            }
            Delivery::Profile(_) => {
                self.message = Some(Problem("已取消刷新，保留上次的个人信息。"))
            }
            Delivery::NewSession if !valid => return Self::interrupted(job),
            Delivery::LocalRead if !valid && self.message.is_none() => {
                return Self::interrupted(job);
            }
            Delivery::LocalRead if !valid => self.state = State::Unopened,
            _ => {}
        }
        self
    }

    fn reread(permit: &Permit, message: Message) -> Self {
        Self {
            state: if permit.valid() {
                permit.storage(State::read)
            } else {
                State::Unopened
            },
            message: Some(message),
            delivery: Delivery::LocalRead,
        }
    }

    pub(super) fn stopped(job: Job, timed_out: bool) -> Self {
        let message = match job {
            Job::Read if timed_out => "读取本机登录记录超时，请重新检查。",
            Job::Read => "已停止检查本机登录记录。",
            Job::Remove => "未确认本机登录记录是否已移除，请重新检查。",
            Job::Remote(Operation::Login) => "未确认登录结果，请先检查本机登录记录。",
            _ => return Self::interrupted(job),
        };
        State::Unopened.finish(Problem(message))
    }

    pub(super) fn interrupted(job: Job) -> Self {
        let message = match job {
            Job::Remote(Operation::Password) => PASSWORD_UNKNOWN,
            Job::Remote(Operation::FollowChange) => FOLLOW_UNKNOWN,
            Job::Remote(Operation::Edit) => PROFILE_UNKNOWN,
            Job::Register => "未确认注册结果，账号可能已创建。请先尝试登录。",
            Job::Remote(Operation::Logout) => "未确认退出结果。请检查本机的登录记录。",
            Job::Remote(Operation::Refresh) => "未确认续期结果。请检查本机记录，必要时重新登录。",
            _ => INTERRUPTED,
        };
        State::Unopened.finish(Problem(message))
    }

    fn storage(error: AccountError) -> Self {
        let message = match error {
            AccountError::Interrupted => INTERRUPTED,
            AccountError::Busy => "本机登录记录暂时不可用。请稍后重新检查。",
            AccountError::Locked => RECHECK,
            AccountError::Removed => "已移除本机登录，操作未完成。请重新登录。",
            AccountError::Unverified => {
                "无法确认本机记录是否已更新，请检查 Windows 凭据管理器中的账号记录。"
            }
        };
        State::Unopened.finish(Problem(message))
    }
}

fn failure(fault: Fault) -> &'static str {
    match fault {
        Fault::Rejected(Refusal::NameTaken) => "用户名已被使用，请换一个。",
        Fault::Rejected(Refusal::EmailTaken) => "电子邮箱已被使用，请换一个。",
        Fault::Rejected(Refusal::Credentials) => "用户名或密码不正确，请重新输入。",
        Fault::Rejected(Refusal::CurrentPassword) => "当前密码不正确，请重新输入。",
        Fault::Rejected(Refusal::RefreshExpired | Refusal::Revoked | Refusal::RefreshInvalid) => {
            "登录已过期或被撤销，请重新登录。"
        }
        Fault::Rejected(Refusal::AccessExpired | Refusal::AccessInvalid) => {
            "登录已失效，请重新验证。"
        }
        Fault::NotSent(Error::Invalid) => "请检查账号和密码。",
        Fault::NotSent(Error::Limited(_) | Error::Unavailable(_))
        | Fault::Rejected(Refusal::Limited(_)) => "请求过于频繁，请稍后再试。",
        Fault::NotSent(Error::Cancelled) => "操作已取消，没有发送请求。",
        Fault::NotSent(_) => "未连接到服务器，请检查地址和网络。",
        Fault::Unconfirmed(_) => "未收到有效回复，请检查服务器和网络。",
    }
}

impl State {
    fn read() -> Self {
        let (vault, load) = AccountVault::open();
        match load {
            AccountLoad::Empty => Self::Empty(vault),
            AccountLoad::Locked => Self::Locked,
            AccountLoad::Remembered {
                origin,
                uid,
                expires,
            } => Self::Known(Box::new(Member {
                origin,
                uid,
                renewal_until: expires,
                material: Material::Saved(vault),
                profile: None,
                access: None,
                check_password: false,
            })),
        }
    }

    fn finish(self, message: Message) -> Outcome {
        Outcome {
            state: self,
            message: Some(message),
            delivery: Delivery::Existing,
        }
    }

    pub(super) fn run(self, action: Action, permit: &Permit) -> Outcome {
        if !permit.valid() {
            return self.finish(Problem("操作已取消。"));
        }
        match (self, action) {
            (State::Unopened | State::Locked | State::Empty(_), Action::Read) => Outcome {
                state: permit.storage(Self::read),
                message: None,
                delivery: Delivery::LocalRead,
            },
            (
                Self::Empty(vault),
                Action::Login {
                    site,
                    name,
                    password,
                    remember,
                },
            ) => {
                if protocol::origin(&site).as_deref() != Some(&site) {
                    return Self::Empty(vault).finish(Problem("请检查服务器地址。"));
                }
                match account::login(&site, &name, &password, &permit.stop, || permit.valid()) {
                    Ok(session) => {
                        install(session, remember.then_some(vault), permit, Operation::Login)
                    }
                    Err(fault) => Self::Empty(vault).finish(Problem(failure(fault))),
                }
            }
            (
                Self::Empty(vault),
                Action::Register {
                    site,
                    name,
                    password,
                },
            ) => {
                use protocol::Registration;
                let submitted = std::cell::Cell::new(false);
                let result = protocol::register(&site, &name, &password, &permit.stop, || {
                    if !permit.valid() {
                        return false;
                    }
                    submitted.set(true);
                    true
                });
                let message = match result {
                    Ok(Registration::Created) => Done("注册成功。请登录账号。"),
                    Ok(Registration::LogoutUnconfirmed) => {
                        Problem("注册成功，未确认服务器已退出临时登录。")
                    }
                    Ok(Registration::NameTaken) => Problem("用户名已被使用，请更换或直接登录。"),
                    Err(Error::Limited(_)) => Problem("注册过于频繁，请稍后再试。"),
                    Err(_) if submitted.get() => {
                        Problem("未确认注册结果，账号可能已创建。请先尝试登录。")
                    }
                    Err(error) => Problem(failure(Fault::NotSent(error))),
                };
                Self::Empty(vault).finish(message)
            }
            (Self::Known(m), request) => m.apply(request, permit),
            (state, _) => state.finish(Problem(RECHECK)),
        }
    }
}

fn install(
    session: Session,
    vault: Option<AccountVault>,
    permit: &Permit,
    operation: Operation,
) -> Outcome {
    let Session {
        access,
        renewal,
        profile,
    } = session;
    if !permit.valid() {
        return Outcome::interrupted(Job::Remote(operation));
    }
    let renewal_until = renewal.expires();
    let material = if let Some(mut vault) = vault {
        if let Err(error) =
            permit.storage(|| vault.save_while(&renewal, || permit.valid(), || permit.current()))
        {
            // Never keep another usable copy if a write might have succeeded.
            if operation == Operation::Password {
                return State::Unopened
                    .finish(Problem("密码已修改，未能确认本机保存。请检查登录记录。"));
            }
            if matches!(error, AccountError::Unverified | AccountError::Locked) {
                return Outcome::storage(error);
            }
            return State::Unopened
                .finish(Problem("未能记住登录。请检查本机记录，或改用本次登录。"));
        }
        drop(renewal);
        Material::Saved(vault)
    } else {
        Material::Temporary(renewal)
    };
    let user = Member {
        origin: access.origin().to_owned(),
        uid: profile.id,
        renewal_until,
        material,
        profile: Some(profile),
        access: Some(access),
        check_password: false,
    };
    Outcome {
        state: State::Known(Box::new(user)),
        message: Some(Done(match operation {
            Operation::Password => "密码已修改。",
            Operation::Refresh => "已重新验证登录。",
            _ => "登录成功。",
        })),
        delivery: Delivery::NewSession,
    }
}

impl Material {
    fn current(&self, permit: &Permit) -> bool {
        match self {
            Self::Temporary(_) => true,
            Self::Saved(vault) => permit.storage(|| vault.unchanged()),
        }
    }

    fn take(self, permit: &Permit) -> Result<(Renewal, Option<AccountVault>), AccountError> {
        match self {
            Self::Temporary(value) => Ok((value, None)),
            Self::Saved(mut vault) => {
                let value =
                    permit.storage(|| vault.take_while(|| permit.valid(), || permit.current()))?;
                Ok((value, Some(vault)))
            }
        }
    }
}

impl Member {
    fn apply(mut self: Box<Self>, action: Action, permit: &Permit) -> Outcome {
        let valid = || permit.valid();
        let stop = &permit.stop;
        let active = self.access.as_ref().filter(|a| a.expires() > now());
        if let Job::Remote(operation) = action.job()
            && operation.seconds(&self.origin) > 0
        {
            return State::Known(self).finish(Problem("操作太频繁，请稍后再试。"));
        }
        match action {
            Action::Manage(task, tx) => {
                use account::follows::Problem as Issue;
                let Some(access) = active else {
                    return State::Known(self).finish(Problem("请重新验证登录。"));
                };
                let changes = matches!(task, manage::Task::Confirm(_));
                let result = access.manage(task, stop, || {
                    valid() && self.material.current(permit) && valid() && access.expires() > now()
                });
                if valid() && !self.material.current(permit) {
                    let why = if changes {
                        "本机登录已变化，未确认更改。请重新检查账号和关注动态。"
                    } else {
                        RECHECK
                    };
                    return State::Unopened.finish(Problem(why));
                }
                if !valid() {
                    return Outcome {
                        state: State::Known(self),
                        message: changes.then_some(Problem(FOLLOW_UNKNOWN)),
                        delivery: Delivery::Existing,
                    };
                }
                if access.expires() <= now()
                    || matches!(result, Err(Issue::Expired | Issue::UnconfirmedExpired))
                {
                    self.access = None;
                    let why = if changes && !matches!(result, Err(Issue::Expired)) {
                        "登录已过期，更改结果未确认。请继续登录后查看关注动态。"
                    } else {
                        "登录已失效，请重新验证。"
                    };
                    return State::Known(self).finish(Problem(why));
                }
                Outcome {
                    state: State::Known(self),
                    message: None,
                    delivery: Delivery::Managed(tx, result),
                }
            }
            Action::Follows(tx) => {
                let Some(access) = active else {
                    return State::Known(self).finish(Problem("请重新验证登录。"));
                };
                let result = access.follows(stop, || {
                    valid() && self.material.current(permit) && valid() && access.expires() > now()
                });
                if valid() && !self.material.current(permit) {
                    return State::Unopened.finish(Problem(RECHECK));
                }
                if !valid() {
                    return Outcome {
                        state: State::Known(self),
                        message: None,
                        delivery: Delivery::Existing,
                    };
                }
                if access.expires() <= now()
                    || matches!(result, Err(account::follows::Problem::Expired))
                {
                    return self.failure(Fault::Rejected(Refusal::AccessExpired));
                }
                Outcome {
                    state: State::Known(self),
                    message: None,
                    delivery: Delivery::Follows(tx, result),
                }
            }
            Action::Profile => {
                let Some(access) = active else {
                    return State::Known(self).finish(Problem("请重新验证登录。"));
                };
                let result =
                    access.me(stop, || valid() && self.material.current(permit) && valid());
                if valid() && !self.material.current(permit) {
                    return State::Unopened.finish(Problem(RECHECK));
                }
                match result {
                    Ok(profile) if valid() => Outcome {
                        state: State::Known(self),
                        message: Some(Done("已从服务器刷新个人信息。")),
                        delivery: Delivery::Profile(profile),
                    },
                    Ok(_) | Err(Fault::Unconfirmed(Error::Cancelled)) => {
                        State::Known(self).finish(Problem("已取消刷新，保留上次的个人信息。"))
                    }
                    Err(Fault::Unconfirmed(_)) => {
                        State::Known(self).finish(Problem("刷新失败，显示的是上次获取的个人信息。"))
                    }
                    Err(fault) => self.failure(fault),
                }
            }
            Action::EditProfile { site, change } => {
                let Some(access) = active else {
                    return State::Known(self).finish(Problem("请重新验证登录。"));
                };
                if site != self.origin || self.profile.is_none() {
                    return State::Known(self).finish(Problem("请先刷新个人信息。"));
                }
                let avatar = change.avatar_result();
                let result = access.save_profile(&change, stop, || {
                    valid() && self.material.current(permit) && valid() && access.expires() > now()
                });
                if valid() && !self.material.current(permit) {
                    return State::Unopened
                        .finish(Problem("本机登录记录有变化。请重新检查账号和个人信息。"));
                }
                match result {
                    Ok(profile) => Outcome {
                        state: State::Known(self),
                        message: Some(avatar.map_or(Message::ProfileSaved, Done)),
                        delivery: Delivery::Profile(profile),
                    },
                    Err(SaveError::Write(
                        fault @ Fault::Rejected(why @ (Refusal::NameTaken | Refusal::EmailTaken)),
                    )) => {
                        let field = usize::from(why == Refusal::EmailTaken);
                        State::Known(self).finish(Message::ProfileField(field, failure(fault)))
                    }
                    Err(SaveError::Write(Fault::Unconfirmed(_)) | SaveError::Readback(_)) => {
                        if matches!(
                            result,
                            Err(SaveError::Readback(Fault::Rejected(
                                Refusal::AccessInvalid | Refusal::AccessExpired
                            )))
                        ) {
                            self.access = None;
                            self.profile = None;
                            return State::Known(self)
                                .finish(Problem("未确认保存结果。请继续登录后核对个人信息。"));
                        }
                        self.profile = None;
                        State::Known(self).finish(Problem(PROFILE_UNKNOWN))
                    }
                    Err(SaveError::Preflight(Fault::NotSent(Error::Conflict))) => {
                        self.profile = None;
                        State::Known(self).finish(Problem(if avatar.is_some() {
                            "头像已变化，尚未提交。请先刷新个人信息。"
                        } else {
                            "个人信息已变化，尚未提交。请先刷新资料并核对更改。"
                        }))
                    }
                    Err(SaveError::Preflight(Fault::Unconfirmed(_))) => {
                        State::Known(self).finish(Problem(if avatar.is_some() {
                            "无法核对当前头像，尚未提交更改。"
                        } else {
                            "无法核对个人信息，尚未提交更改。"
                        }))
                    }
                    Err(SaveError::Write(Fault::NotSent(Error::Cancelled))) => {
                        State::Known(self).finish(Problem("已取消，未提交更改。"))
                    }
                    Err(SaveError::Write(fault) | SaveError::Preflight(fault)) => {
                        self.failure(fault)
                    }
                }
            }
            Action::Password { current, next } => {
                let Some(access) = active else {
                    return State::Known(self).finish(Problem("请重新验证登录。"));
                };
                let result = access.change_password(&current, &next, stop, || {
                    valid() && self.material.current(permit) && valid()
                });
                drop((current, next));
                if valid() && !self.material.current(permit) {
                    let why = match result {
                        Ok(_) => "密码已修改。本机登录记录有变化，请重新检查。",
                        Err(Fault::Unconfirmed(_)) => PASSWORD_UNKNOWN,
                        Err(_) => RECHECK,
                    };
                    return State::Unopened.finish(Problem(why));
                }
                match result {
                    Ok(session) => {
                        // Only discard the previous login after a matching
                        // password change. A wrong password leaves it usable.
                        let vault =
                            match self.material.take(permit) {
                                Ok((old, vault)) => {
                                    drop(old);
                                    vault
                                }
                                Err(_) => return State::Unopened.finish(Problem(
                                    "密码已修改，未能替换本机的旧记录。请移除旧记录并重新登录。",
                                )),
                            };
                        install(session, vault, permit, Operation::Password)
                    }
                    Err(Fault::Rejected(Refusal::CurrentPassword)) => {
                        State::Known(self).finish(Message::CurrentPassword)
                    }
                    Err(Fault::Unconfirmed(_)) => {
                        self.access = None;
                        self.check_password = true;
                        State::Known(self).finish(Problem(PASSWORD_UNKNOWN))
                    }
                    Err(fault) => self.failure(fault),
                }
            }
            Action::Refresh => {
                if self.check_password || self.renewal_until <= now() {
                    return State::Known(self).finish(Problem("请退出后重新登录。"));
                }
                let (renewal, vault) = match self.material.take(permit) {
                    Ok(pair) => pair,
                    Err(error) => return Outcome::storage(error),
                };
                match renewal.refresh(stop, valid) {
                    Ok(session) => install(session, vault, permit, Operation::Refresh),
                    Err(Fault::Rejected(
                        Refusal::Revoked | Refusal::RefreshExpired | Refusal::RefreshInvalid,
                    )) => Outcome::reread(permit, Problem("登录已过期或被撤销，请重新登录。")),
                    Err(_) => Outcome::reread(
                        permit,
                        Problem("未确认续期结果。本机不再使用原登录，请检查网络后重新登录。"),
                    ),
                }
            }
            Action::Remove | Action::Logout => {
                // A local sign-out never depends on an HTTP response. The
                // short-lived bearer is gone before any logout is dispatched.
                drop(self.access);
                drop(self.profile);
                let (renewal, _) = match self.material.take(permit) {
                    Ok(pair) => pair,
                    Err(error) => return Outcome::storage(error),
                };
                let message = if matches!(action, Action::Remove) {
                    drop(renewal);
                    Done("本机已退出。没有通知服务器。")
                } else if renewal.logout(stop, valid).is_ok() {
                    Done("本机已退出，服务器已确认退出请求。")
                } else {
                    Problem(NO_LOGOUT)
                };
                Outcome::reread(permit, message)
            }
            _ => State::Known(self).finish(Problem("请先退出当前账号。")),
        }
    }

    fn failure(mut self: Box<Self>, fault: Fault) -> Outcome {
        if matches!(
            fault,
            Fault::Rejected(Refusal::AccessInvalid | Refusal::AccessExpired)
        ) {
            self.access = None;
        }
        State::Known(self).finish(Problem(failure(fault)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Profile {
        Profile {
            id: 7,
            username: name.into(),
            email: None,
            email_known: true,
            avatar: crate::avatar::Current::read(None),
            admin: false,
        }
    }

    fn pending(delivery: Delivery) -> Outcome {
        let site = "https://example.org";
        let until = 1_900_000_000;
        let secret = Renewal::restore(
            site,
            7,
            uuid::Uuid::new_v4(),
            until,
            Zeroizing::new("temporary-account-credential".into()),
        )
        .unwrap();
        Outcome {
            state: State::Known(Box::new(Member {
                origin: site.into(),
                uid: 7,
                renewal_until: until,
                material: Material::Temporary(secret),
                profile: Some(profile("before")),
                access: None,
                check_password: false,
            })),
            message: Some(Done("ok")),
            delivery,
        }
    }

    #[test]
    fn cancelled_follow_query_never_reaches_the_page_or_ends_a_temporary_login() {
        for valid in [false, true] {
            let (tx, rx) = mpsc::channel();
            let outcome = pending(Delivery::Follows(tx, Ok(Vec::new())))
                .publish(Job::Remote(Operation::Follows), valid);
            assert!(matches!(outcome.state, State::Known(_)));
            assert_eq!(rx.try_recv().is_ok(), valid);
        }
    }

    #[test]
    fn profile_is_published_only_while_the_request_is_current() {
        for valid in [false, true] {
            let result = pending(Delivery::Profile(profile("after")))
                .publish(Job::Remote(Operation::Me), valid);
            let State::Known(member) = result.state else {
                panic!("lost session")
            };
            assert_eq!(
                member.profile.as_ref().unwrap().username,
                if valid { "after" } else { "before" }
            );
            assert_eq!(matches!(result.message, Some(Done(_))), valid);
        }
    }

    #[test]
    fn stale_results_never_reopen_an_account() {
        for (delivery, job) in [
            (Delivery::NewSession, Job::Remote(Operation::Login)),
            (Delivery::LocalRead, Job::Read),
        ] {
            let result = pending(delivery).publish(job, false);
            assert!(matches!(result.state, State::Unopened));
        }
    }
}
