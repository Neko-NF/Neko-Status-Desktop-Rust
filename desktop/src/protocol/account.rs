//! One account request per call. Only the resident may retain a session.
//! Access is memory-only. A renewal belongs to one account, origin and UUID.
use super::{
    Cooldown, Error, Reply, Request, conflict, origin, pairing_delay, session_access, text, token,
    valid_registration_password,
};
use icu_properties::{CodePointSetData, props::DefaultIgnorableCodePoint};
use sha2::{Digest, Sha256};
use std::sync::atomic::AtomicBool;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::{Uuid, Variant, Version};
use zeroize::{Zeroize, Zeroizing};

pub mod alerts;
mod edit;
pub mod follows;
pub use edit::{Edit, EditError, SaveError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    NotSent(Error),
    Rejected(Refusal),
    Unconfirmed(Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Credentials,
    NameTaken,
    EmailTaken,
    CurrentPassword,
    AccessInvalid,
    AccessExpired,
    RefreshInvalid,
    RefreshExpired,
    Revoked,
    Limited(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Login,
    Me,
    Follows,
    FollowLookup,
    FollowChange,
    Edit,
    Refresh,
    Password,
    Logout,
}

impl Operation {
    pub(super) fn cooldown(self) -> &'static Cooldown {
        static ME: Cooldown = Cooldown::new();
        static FOLLOWS: Cooldown = Cooldown::new();
        static REFRESH: Cooldown = Cooldown::new();
        static PASSWORD: Cooldown = Cooldown::new();
        static LOGOUT: Cooldown = Cooldown::new();
        match self {
            Self::Login => pairing_delay(true),
            Self::Me => &ME,
            Self::Follows | Self::FollowLookup | Self::FollowChange => &FOLLOWS,
            Self::Refresh => &REFRESH,
            Self::Password | Self::Edit => &PASSWORD,
            Self::Logout => &LOGOUT,
        }
    }

    pub fn seconds(self, origin: &str) -> u64 {
        self.cooldown().seconds(origin)
    }

    pub(super) fn refusal(self, status: u16, reply: &Reply) -> Option<Refusal> {
        let message = reply["message"].as_str()?;
        let fields = reply.as_object()?;
        if reply["success"] != false || !text(message, 256) {
            return None;
        }
        if status != 401 {
            return match (self, status, fields.len(), message) {
                (Self::Edit, 409, 2, "该用户名已被使用") => Some(Refusal::NameTaken),
                (Self::Edit, 409, 2, "该邮箱已被使用") => Some(Refusal::EmailTaken),
                _ => None,
            };
        }
        match (self, fields.len(), fields.get("code")) {
            (Self::Login, 2, None) if message == "用户名或密码错误" => {
                Some(Refusal::Credentials)
            }
            (Self::Password, 2, None) if message == "当前密码错误" => {
                Some(Refusal::CurrentPassword)
            }
            (Self::Me | Self::Password | Self::Edit, 3, Some(code)) => match code.as_str()? {
                "AUTH_TOKEN_INVALID" => Some(Refusal::AccessInvalid),
                "AUTH_TOKEN_EXPIRED" => Some(Refusal::AccessExpired),
                _ => None,
            },
            (Self::Refresh, 3, Some(code)) => match code.as_str()? {
                "AUTH_REFRESH_INVALID" => Some(Refusal::RefreshInvalid),
                "AUTH_REFRESH_EXPIRED" => Some(Refusal::RefreshExpired),
                "AUTH_SESSION_REVOKED" => Some(Refusal::Revoked),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct Profile {
    pub id: i32,
    pub username: String,
    pub email: Option<String>,
    pub email_known: bool,
    pub avatar: crate::avatar::Current,
    pub admin: bool,
}

impl Drop for Profile {
    fn drop(&mut self) {
        self.username.zeroize();
        self.email.zeroize();
    }
}

pub struct Session {
    pub profile: Profile,
    pub access: Access,
    pub renewal: Renewal,
}

pub struct Access {
    renewal_stamp: [u8; 32],
    origin: String,
    uid: i32,
    instance: Uuid,
    expires: i64,
    secret: std::sync::Arc<Zeroizing<String>>,
}

pub struct Renewal {
    origin: String,
    uid: i32,
    instance: Uuid,
    expires: i64,
    secret: Zeroizing<String>,
}

const UNKNOWN: Fault = Fault::Unconfirmed(Error::Unconfirmed);

fn request(
    route: Request<'_>,
    target: &str,
    stop: &AtomicBool,
    dispatch: impl FnOnce() -> bool,
) -> Result<Reply, Fault> {
    let mut sent = false;
    let answer = route.dispatch(target, stop, || {
        // From this point cancellation cannot prove a write did not occur.
        sent = dispatch();
        sent
    });
    match answer {
        Err(e) if !sent => Err(Fault::NotSent(e)),
        Err(Error::Limited(seconds)) => Err(Fault::Rejected(Refusal::Limited(seconds))),
        Err(e) => Err(Fault::Unconfirmed(e)),
        Ok(reply) => {
            if let Some(why) = reply.refusal {
                return Err(Fault::Rejected(why));
            }
            if !reply.positive()
                || !reply["error"].is_null()
                || !reply["code"].is_null()
                || conflict(&reply)
            {
                return Err(UNKNOWN);
            }
            Ok(reply)
        }
    }
}

fn visible(value: &str, units: usize) -> bool {
    let hidden = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    text(value, units)
        && !value.trim().is_empty()
        && !value
            .chars()
            .any(|c| hidden.contains(c) || matches!(c, '\u{2028}' | '\u{2029}'))
}

pub fn valid_name(username: &str) -> bool {
    visible(username, 128)
}

fn profile(reply: &mut Reply, expected: Option<i32>) -> Result<Profile, Fault> {
    let user = reply.user.as_mut().ok_or(UNKNOWN)?;
    if expected.is_some_and(|uid| uid != user.id)
        || !user.username.as_deref().is_some_and(|s| visible(s, 128))
    {
        return Err(UNKNOWN);
    }
    let email_known = user
        .email
        .as_ref()
        .is_some_and(|v| v.as_deref().is_none_or(|s| visible(s, 320)));
    Ok(Profile {
        id: user.id,
        username: user.username.take().ok_or(UNKNOWN)?,
        email: if email_known {
            user.email.take().flatten()
        } else {
            None
        },
        email_known,
        avatar: crate::avatar::Current::read(user.avatar.as_ref().map(|s| s.as_deref())),
        admin: user.role.as_deref() == Some("admin"),
    })
}

fn expiry(reply: &Reply, field: &str) -> Result<i64, Fault> {
    let iso = reply[field]
        .as_str()
        .filter(|s| s.len() <= 40)
        .ok_or(UNKNOWN)?;
    let value = OffsetDateTime::parse(iso, &Rfc3339).map_err(|_| UNKNOWN)?;
    if value <= OffsetDateTime::now_utc() {
        return Err(UNKNOWN);
    }
    Ok(value.unix_timestamp())
}

fn session(
    mut reply: Reply,
    target: &str,
    instance: Uuid,
    expected: Option<i32>,
) -> Result<Session, Fault> {
    let access = session_access(&reply).ok_or(UNKNOWN)?;
    let refresh = reply["refreshToken"]
        .as_str()
        .filter(|s| *s != access && s.len() <= 2048)
        .ok_or(UNKNOWN)?;
    let renewal = Renewal::restore(
        target,
        reply.user.as_ref().ok_or(UNKNOWN)?.id,
        instance,
        expiry(&reply, "refreshTokenExpiresAt")?,
        Zeroizing::new(refresh.to_owned()),
    )
    .ok_or(UNKNOWN)?;
    let access = Access {
        renewal_stamp: Sha256::digest(refresh.as_bytes()).into(),
        origin: target.to_owned(),
        uid: renewal.uid,
        instance,
        expires: expiry(&reply, "accessTokenExpiresAt")?,
        secret: std::sync::Arc::new(Zeroizing::new(access.to_owned())),
    };
    Ok(Session {
        profile: profile(&mut reply, expected)?,
        access,
        renewal,
    })
}

pub fn login(
    target: &str,
    username: &str,
    password: &str,
    stop: &AtomicBool,
    dispatch: impl FnOnce() -> bool,
) -> Result<Session, Fault> {
    if !valid_name(username) || !text(password, 2048) {
        return Err(Fault::NotSent(Error::Invalid));
    }
    let instance = Uuid::new_v4();
    let route = Request::SignIn {
        username,
        password,
        client_id: &instance.to_string(),
    };
    let reply = request(route, target, stop, dispatch)?;
    let signed = session(reply, target, instance, None)?;
    if !signed.profile.username.eq_ignore_ascii_case(username) {
        return Err(UNKNOWN);
    }
    Ok(signed)
}

impl Access {
    pub fn expires(&self) -> i64 {
        self.expires
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn me(&self, stop: &AtomicBool, dispatch: impl FnOnce() -> bool) -> Result<Profile, Fault> {
        let mut reply = request(Request::Me(&self.secret), &self.origin, stop, dispatch)?;
        profile(&mut reply, Some(self.uid))
    }

    pub fn change_password(
        &self,
        current: &str,
        new: &str,
        stop: &AtomicBool,
        dispatch: impl FnOnce() -> bool,
    ) -> Result<Session, Fault> {
        if !text(current, 2048) || !valid_registration_password(new) {
            return Err(Fault::NotSent(Error::Invalid));
        }
        let route = Request::ChangePassword {
            access: &self.secret,
            current,
            new,
            client_id: &self.instance.to_string(),
        };
        let reply = request(route, &self.origin, stop, dispatch)?;
        let changed = session(reply, &self.origin, self.instance, Some(self.uid))?;
        // Two JWTs issued within one second can legitimately be identical.
        // The one-use renewal must always rotate into a new family.
        let old_as_access: [u8; 32] = Sha256::digest(changed.access.secret.as_bytes()).into();
        if self.renewal_stamp == changed.access.renewal_stamp
            || self.renewal_stamp == old_as_access
            || changed.renewal.token() == self.secret.as_str()
        {
            return Err(UNKNOWN);
        }
        Ok(changed)
    }
}

impl Renewal {
    // Only for a verified WinCred record or a newly issued session.
    pub(crate) fn restore(
        site: &str,
        uid: i32,
        instance: Uuid,
        expires: i64,
        secret: Zeroizing<String>,
    ) -> Option<Self> {
        if origin(site).as_deref() != Some(site)
            || uid <= 0
            || instance.get_variant() != Variant::RFC4122
            || instance.get_version() != Some(Version::Random)
            || expires <= 0
            || OffsetDateTime::from_unix_timestamp(expires).is_err()
            || !token(&secret, 2048)
        {
            return None;
        }
        Some(Self {
            origin: site.to_owned(),
            uid,
            instance,
            expires,
            secret,
        })
    }

    pub(crate) fn origin(&self) -> &str {
        &self.origin
    }

    pub(crate) fn uid(&self) -> i32 {
        self.uid
    }

    pub(crate) fn instance(&self) -> Uuid {
        self.instance
    }

    pub(crate) fn expires(&self) -> i64 {
        self.expires
    }

    pub(crate) fn token(&self) -> &str {
        &self.secret
    }

    // A rotation consumes the old credential even if the reply is lost.
    pub fn refresh(
        self,
        stop: &AtomicBool,
        dispatch: impl FnOnce() -> bool,
    ) -> Result<Session, Fault> {
        let route = Request::Refresh {
            refresh: self.token(),
            client_id: &self.instance.to_string(),
        };
        let reply = request(route, &self.origin, stop, dispatch)?;
        let renewed = session(reply, &self.origin, self.instance, Some(self.uid))?;
        if renewed.renewal.token() == self.token() || renewed.access.secret.as_str() == self.token()
        {
            return Err(UNKNOWN);
        }
        Ok(renewed)
    }

    // A positive result acknowledges the server request only. Existing
    // access tokens can live until expiry.
    pub fn logout(self, stop: &AtomicBool, dispatch: impl FnOnce() -> bool) -> Result<(), Fault> {
        let reply = request(Request::Logout(self.token()), &self.origin, stop, dispatch)?;
        if reply.as_object().is_some_and(|fields| fields.len() == 1) {
            Ok(())
        } else {
            Err(UNKNOWN)
        }
    }
}

#[cfg(test)]
mod tests;
