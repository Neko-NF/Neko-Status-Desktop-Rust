//! Worker-only protocol. Only the resident handles account sessions and
//! device keys. No transport error, raw reply or credential goes to the UI.
pub(crate) mod account;
pub(crate) mod bound;
mod cooldown;
mod identity;
mod transport;

use crate::privacy::{Attachment, manual::ApprovedPng};
use identity::Identity;
use reqwest::Url;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use transport::{Reply, Request};
use zeroize::Zeroize;

pub(crate) use cooldown::Cooldown;
pub(crate) static READINESS: Cooldown = Cooldown::new();
pub(crate) static REGISTRATION: Cooldown = Cooldown::new();
pub(crate) fn pairing_delay(account: bool) -> &'static Cooldown {
    static KEY: Cooldown = Cooldown::new();
    static ACCOUNT: Cooldown = Cooldown::new();
    if account { &ACCOUNT } else { &KEY }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Network,
    Limited(u64),
    Unavailable(u64),
    Rejected,
    Conflict,
    Unconfirmed,
    Identity,
    Cancelled,
}

pub enum Credentials {
    Key(String),
    Account { username: String, password: String },
}

impl Drop for Credentials {
    fn drop(&mut self) {
        match self {
            Self::Key(key) => key.zeroize(),
            Self::Account { username, password } => {
                username.zeroize();
                password.zeroize();
            }
        }
    }
}

/// Mirror Electron's endpoint check. Compare the original authority with the
/// URL parser's serialization to reject aliases such as 127.1, hex IPv4,
/// empty userinfo, implicit paths, and ports with leading zeroes.
pub fn origin(input: &str) -> Option<String> {
    if input.len() > 255 || !input.is_ascii() {
        return None;
    }
    let raw = input.strip_suffix('/').unwrap_or(input);
    let (scheme, authority) = raw.split_once("://")?;
    if !matches!(scheme, "http" | "https")
        || !authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':'))
    {
        return None;
    }
    let parsed = Url::parse(raw).ok()?;
    let host = parsed.host_str()?;
    if parsed.port() == Some(0)
        || (scheme == "http" && !matches!(host, "127.0.0.1" | "[::1]" | "localhost"))
    {
        return None;
    }
    let canonical = parsed.origin().ascii_serialization();
    let default = if scheme == "https" { 443 } else { 80 };
    (raw.eq_ignore_ascii_case(&canonical)
        || (parsed.port().is_none() && raw.eq_ignore_ascii_case(&format!("{canonical}:{default}"))))
    .then_some(canonical)
}

fn token(value: &str, max: usize) -> bool {
    (1..=max).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_graphic())
}

pub fn valid_key(key: &str) -> bool {
    token(key, 2048)
}

fn text(value: &str, max: usize) -> bool {
    !value.is_empty() && value.encode_utf16().count() <= max && !value.chars().any(char::is_control)
}

fn active(stop: &AtomicBool) -> Result<(), Error> {
    if stop.load(Ordering::Acquire) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// Explicit, anonymous readiness check. A positive reply confirms neither
/// the identity of the user nor a device binding or a successful report.
pub fn health(
    origin: &str,
    stop: &AtomicBool,
    current: impl FnOnce() -> bool,
) -> Result<(), Error> {
    let reply = Request::Health.dispatch(origin, stop, current)?;
    if !reply.positive() || !reply["error"].is_null() || conflict(&reply) || !reply.ready {
        return Err(Error::Unconfirmed);
    }
    active(stop)
}

fn conflict(reply: &Reply) -> bool {
    ["warning", "takeoverRequired"].iter().any(|field| {
        let value = &reply[field];
        !value.is_null() && value != false
    }) || (!reply["takeover"].is_null() && reply["takeover"]["occurred"] != false)
}

fn binding(reply: &Reply) -> Result<(), Error> {
    if conflict(reply)
        || (reply["fingerprintMatch"] == false
            && reply.get("boundFingerprint").is_some_and(|v| !v.is_null()))
    {
        return Err(Error::Conflict);
    }
    if reply["valid"] == false {
        return Err(Error::Rejected);
    }
    // Missing boundFingerprint is NOT an explicit unbound result.
    if reply.positive()
        && reply["valid"] == true
        && (reply["fingerprintMatch"] == true
            || (reply["fingerprintMatch"] == false
                && reply.get("boundFingerprint") == Some(&Value::Null)))
    {
        Ok(())
    } else {
        Err(Error::Unconfirmed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Registration {
    Created,
    LogoutUnconfirmed,
    NameTaken,
}

pub fn valid_registration_name(name: &str) -> bool {
    (2..=32).contains(&name.encode_utf16().count())
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '\u{4e00}'..='\u{9fa5}'))
}

pub fn valid_registration_password(password: &str) -> bool {
    // The service counts UTF-16 units but bcryptjs truncates after 72 UTF-8 bytes.
    // Never trim or shorten a new password. Existing login rules are separate.
    password.len() <= 72
        && password.encode_utf16().count() >= 6
        && !password.chars().any(char::is_control)
}

fn session_access(reply: &Reply) -> Option<&str> {
    let token_field = &reply["token"];
    let access = &reply["accessToken"];
    let chosen = if access.is_null() {
        token_field
    } else {
        access
    };
    if !reply.positive()
        || !reply["error"].is_null()
        || conflict(reply)
        || reply.user.is_none()
        || (!token_field.is_null() && token_field != chosen)
    {
        return None;
    }
    chosen.as_str().filter(|s| token(s, 8192))
}

fn logout(
    reply: &Reply,
    target: &str,
    stop: &AtomicBool,
    foreground: impl FnOnce() -> bool,
) -> bool {
    let Some(refresh) = reply["refreshToken"].as_str().filter(|s| token(s, 8192)) else {
        return false;
    };
    Request::Logout(refresh)
        .dispatch(target, stop, foreground)
        .is_ok_and(|ack| ack.positive() && ack["error"].is_null() && !conflict(&ack))
}

/// Only after an explicit user confirmation. This creates an account without
/// collecting a fingerprint, provisioning a device or retaining a session.
/// A lost response cannot establish whether creation took place. Never replay.
pub fn register(
    target: &str,
    username: &str,
    password: &str,
    stop: &AtomicBool,
    on_dispatch: impl Fn() -> bool,
) -> Result<Registration, Error> {
    active(stop)?;
    if !valid_registration_name(username) || !valid_registration_password(password) {
        return Err(Error::Invalid);
    }
    transport::check_origin(target)?;
    REGISTRATION.run(target, || {
        let reply =
            match (Request::Register { username, password }).dispatch(target, stop, &on_dispatch) {
                Err(Error::Conflict) => return Ok(Registration::NameTaken),
                result => result?,
            };
        let created = session_access(&reply).is_some()
            && reply
                .user
                .as_ref()
                .and_then(|user| user.username.as_deref())
                == Some(username);
        let revoked = logout(&reply, target, stop, on_dispatch);
        if !created {
            Err(Error::Unconfirmed)
        } else if revoked {
            Ok(Registration::Created)
        } else {
            Ok(Registration::LogoutUnconfirmed)
        }
    })
}

fn exchange(
    target: &str,
    username: &mut String,
    password: &mut String,
    identity: &Identity,
    stop: &AtomicBool,
    foreground: impl Fn() -> bool,
) -> Result<String, Error> {
    let login = Request::Login { username, password }.dispatch(target, stop, &foreground)?;
    password.zeroize();
    let consistent = login
        .user
        .as_ref()
        .and_then(|v| v.username.as_deref())
        .is_none_or(|returned| returned.eq_ignore_ascii_case(username));
    username.zeroize();
    let mut result = (|| {
        let access = session_access(&login)
            .filter(|_| consistent)
            .ok_or(Error::Unconfirmed)?;
        let device = Request::DeviceKey { access, identity }.dispatch(target, stop, &foreground)?;
        if conflict(&device) {
            return Err(Error::Conflict);
        }
        if !device.positive() {
            return Err(Error::Unconfirmed);
        }
        device["deviceKey"]
            .as_str()
            .filter(|s| valid_key(s))
            .map(str::to_owned)
            .ok_or(Error::Unconfirmed)
    })();
    // Even a failed exchange can leave a valid login. Never start another
    // request after cancellation. A failed logout can't confirm or undo a key.
    logout(&login, target, stop, foreground);
    if let Err(cancelled) = active(stop) {
        if let Ok(key) = &mut result {
            key.zeroize();
        }
        return Err(cancelled);
    }
    result
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PairingNote {
    Matched,
    Unbound,
    Issued,
}

#[cfg(test)]
pub fn pair(
    target: &str,
    credentials: Credentials,
    stop: &AtomicBool,
    foreground: impl Fn() -> bool,
) -> Result<String, Error> {
    pair_for_confirmation(target, credentials, stop, foreground).map(|(key, _)| key)
}

/// Call on the dedicated worker only. Before collecting an identity or
/// connecting, require the same normalized origin the user reviewed.
pub(crate) fn pair_for_confirmation(
    target: &str,
    mut credentials: Credentials,
    stop: &AtomicBool,
    foreground: impl Fn() -> bool,
) -> Result<(String, PairingNote), Error> {
    active(stop)?;
    transport::check_origin(target)?;
    let cooldown = pairing_delay(matches!(&credentials, Credentials::Account { .. }));
    cooldown.run(target, || match &mut credentials {
        Credentials::Key(key) if valid_key(key) => {
            let reply = binding_reply(target, key, stop, foreground)?;
            let note = if reply["fingerprintMatch"] == true {
                PairingNote::Matched
            } else {
                PairingNote::Unbound
            };
            Ok((std::mem::take(key), note))
        }
        Credentials::Account { username, password }
            if text(username, 128) && text(password, 2048) =>
        {
            exchange(
                target,
                username,
                password,
                &Identity::read()?,
                stop,
                foreground,
            )
            .map(|key| (key, PairingNote::Issued))
        }
        _ => Err(Error::Invalid),
    })
}

// A key can be paired using an explicit binding decision. Sharing also
// requires the identity of the device the server has just checked.
fn binding_reply(
    target: &str,
    key: &str,
    stop: &AtomicBool,
    on_dispatch: impl FnOnce() -> bool,
) -> Result<Reply, Error> {
    active(stop)?;
    transport::check_origin(target)?;
    if !valid_key(key) {
        return Err(Error::Invalid);
    }
    let identity = Identity::read()?;
    let reply = Request::Validate {
        key,
        identity: &identity,
    }
    .dispatch(target, stop, on_dispatch)?;
    binding(&reply)?;
    if reply.http_status != Some(200)
        || ["error", "errorCode", "code", "warningMessage"]
            .iter()
            .any(|name| !reply[*name].is_null())
    {
        return Err(Error::Unconfirmed);
    }
    active(stop)?;
    Ok(reply)
}

pub fn validate(
    target: &str,
    key: &str,
    stop: &AtomicBool,
    on_dispatch: impl FnOnce() -> bool,
) -> Result<i32, Error> {
    let reply = binding_reply(target, key, stop, on_dispatch)?;
    reply["deviceId"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|&id| id > 0)
        .ok_or(Error::Unconfirmed)
}

/// The basic grant never includes foreground or image data.
pub struct Basic {
    pub away: bool,
    pub battery: Option<u8>,
    pub charging: Option<bool>,
    pub screen: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageStatus {
    #[default]
    None,
    Stored,
    Failed,
    Unknown,
}

// Keep the two authorizations disjoint through multipart construction.
// In particular a manual image cannot travel alongside app information.
enum ReportContent {
    Scheduled(Attachment),
    Manual(ApprovedPng),
}

/// Consume one privacy-checked snapshot. A positive status acknowledgement
/// is independent of a missing or unsuccessful image receipt.
pub fn report(
    target: &str,
    key: &str,
    device_id: i32,
    basic: Basic,
    extra: Attachment,
    stop: &AtomicBool,
    on_dispatch: impl FnOnce() -> bool,
) -> Result<ImageStatus, Error> {
    send_report(
        target,
        key,
        basic,
        ReportContent::Scheduled(extra),
        device_id,
        stop,
        on_dispatch,
    )
}

/// A single user-confirmed image, after validating this device. The caller
/// must recheck the same grant at dispatch and never replay a lost reply.
pub fn report_once(
    target: &str,
    key: &str,
    device_id: i32,
    basic: Basic,
    image: ApprovedPng,
    stop: &AtomicBool,
    on_dispatch: impl FnOnce() -> bool,
) -> Result<ImageStatus, Error> {
    send_report(
        target,
        key,
        basic,
        ReportContent::Manual(image),
        device_id,
        stop,
        on_dispatch,
    )
}

fn send_report(
    target: &str,
    key: &str,
    basic: Basic,
    extra: ReportContent,
    device_id: i32,
    stop: &AtomicBool,
    on_dispatch: impl FnOnce() -> bool,
) -> Result<ImageStatus, Error> {
    if !valid_key(key)
        || device_id <= 0
        || basic.battery.is_some_and(|level| level > 100)
        || !matches!(basic.screen, None | Some("on" | "off"))
    {
        return Err(Error::Invalid);
    }
    let image_size = match &extra {
        ReportContent::Scheduled(fields) => {
            fields.screen.as_ref().map(|image| image.as_ref().len())
        }
        ReportContent::Manual(image) => Some(image.as_ref().len()),
    };
    let reply = Request::Report { key, basic, extra }.dispatch(target, stop, on_dispatch)?;
    // A takeover can be reported AFTER processing. The caller must treat
    // delivery as unknown and stop this binding, not mark the report rejected.
    if conflict(&reply) {
        return Err(Error::Conflict);
    }
    if reply.http_status != Some(200)
        || !reply.positive()
        || ["error", "errorCode", "code", "warningMessage"]
            .iter()
            .any(|name| !reply[*name].is_null())
        || reply.get("valid").is_some_and(|v| v != true)
        || reply.get("fingerprintMatch").is_some_and(|v| v != true)
    {
        return Err(Error::Unconfirmed);
    }
    // A receipt for another device cannot confirm delivery or prove that
    // our stored key was taken over. Only an explicit rejection can do that.
    if reply["deviceId"].as_i64() != Some(i64::from(device_id)) {
        return Err(Error::Unconfirmed);
    }
    active(stop)?;
    Ok(match image_size {
        None => ImageStatus::None,
        Some(n)
            if reply.image == ImageStatus::Stored
                && reply.stored_image != Some((device_id, n as u64)) =>
        {
            ImageStatus::Unknown
        }
        Some(_) => reply.image,
    })
}

pub fn exit(
    target: &str,
    key: &str,
    tray: bool,
    stop: &AtomicBool,
    on_dispatch: impl FnOnce() -> bool,
) -> Result<(), Error> {
    if !valid_key(key) {
        return Err(Error::Invalid);
    }
    let event = uuid::Uuid::new_v4().to_string();
    let reply = Request::Exit {
        key,
        tray,
        event: &event,
    }
    .dispatch(target, stop, on_dispatch)?;
    if !reply.positive() || reply["eventId"] != event {
        return Err(Error::Unconfirmed);
    }
    active(stop)
}

#[cfg(test)]
pub(crate) mod tests;
