use super::{Access, Error, Request, visible};
use serde::{
    Deserialize,
    de::{self, Deserializer, SeqAccess, Visitor},
};
use serde_json::value::RawValue as Raw;
use std::{collections::HashSet, sync::atomic::AtomicBool};
use zeroize::Zeroizing;

pub mod manage;

// Up to 100 embedded legacy avatars. Ignore them without allocating a JSON tree.
pub(in crate::protocol) const MAX_BYTES: usize = 40 * 1024 * 1024;

pub enum Activity {
    Private,
    NoRules,
    Muted,
    Watching(Vec<Zeroizing<String>>),
}

pub struct Follow {
    pub relation: Option<manage::Id>,
    pub uid: i32,
    pub name: Zeroizing<String>,
    pub activity: Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Expired,
    Forbidden,
    Disabled,
    Unsupported,
    TooLarge,
    Invalid,
    Changed,
    Conflict,
    Missing,
    Unconfirmed,
    UnconfirmedExpired,
    Transport(Error),
}

pub type Listing = Result<Vec<Follow>, Problem>;

impl Access {
    pub fn follows(&self, stop: &AtomicBool, dispatch: impl FnOnce() -> bool) -> Listing {
        let rows = Request::follows(&self.secret, &self.origin, stop, dispatch)?;
        if rows.iter().any(|row| row.uid == self.uid) {
            return Err(Problem::Invalid);
        }
        Ok(rows)
    }
}

fn object<'a, T: Deserialize<'a>>(raw: &'a Raw) -> Result<T, Problem> {
    // Serde also accepts positional arrays for structs.
    if !raw.get().starts_with('{') {
        return Err(Problem::Invalid);
    }
    serde_json::from_str(raw.get()).map_err(|_| Problem::Invalid)
}

fn array(raw: &Raw, limit: usize) -> Result<Vec<&Raw>, Problem> {
    struct Bound(usize);
    impl<'de> Visitor<'de> for Bound {
        type Value = Vec<&'de Raw>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a bounded array")
        }
        fn visit_seq<S: SeqAccess<'de>>(self, mut s: S) -> Result<Self::Value, S::Error> {
            let mut out = Vec::new();
            while let Some(item) = s.next_element()? {
                if out.len() >= self.0 {
                    return Err(de::Error::custom("limit"));
                }
                out.push(item);
            }
            Ok(out)
        }
    }
    if !raw.get().starts_with('[') {
        return Err(Problem::Invalid);
    }
    serde_json::Deserializer::from_str(raw.get())
        .deserialize_seq(Bound(limit))
        .map_err(|_| Problem::TooLarge)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry<'a> {
    id: Option<&'a str>,
    #[serde(borrow)]
    user: &'a Raw,
    allowed: bool,
    visibility: &'a str,
    #[serde(borrow)]
    rules: &'a Raw,
    #[serde(borrow)]
    active_sessions: &'a Raw,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rule<'a> {
    app_key: &'a str,
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session<'a> {
    app_key: &'a str,
    #[serde(borrow)]
    display_name: &'a Raw,
    #[serde(borrow)]
    devices: &'a Raw,
}

fn app_key(value: &str) -> bool {
    value
        .strip_prefix("win32:")
        .and_then(|s| s.strip_suffix(".exe"))
        .is_some_and(|stem| {
            (1..=124).contains(&stem.len())
                && stem
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._+-".contains(&b))
        })
}

fn label(raw: &Raw) -> Result<Zeroizing<String>, Problem> {
    if raw.get().len() > 128 * 6 + 2 {
        return Err(Problem::Invalid);
    }
    let value =
        Zeroizing::new(serde_json::from_str::<String>(raw.get()).map_err(|_| Problem::Invalid)?);
    visible(&value, 128)
        .then_some(value)
        .ok_or(Problem::Invalid)
}

fn activity(row: &Entry<'_>) -> Result<Activity, Problem> {
    #[derive(Deserialize)]
    struct Device {
        id: i32,
    }
    if !row.allowed || !matches!(row.visibility, "followers" | "admins") {
        return Ok(Activity::Private);
    }
    let rules = array(row.rules, 20)?;
    if rules.is_empty() {
        return Ok(Activity::NoRules);
    }
    let mut enabled = HashSet::new();
    let mut seen = HashSet::new();
    for raw in rules {
        let rule: Rule = object(raw)?;
        if !app_key(rule.app_key) || !seen.insert(rule.app_key) {
            return Err(Problem::Invalid);
        }
        if rule.enabled {
            enabled.insert(rule.app_key);
        }
    }
    if enabled.is_empty() {
        return Ok(Activity::Muted);
    }
    let mut online = Vec::new();
    for raw in array(row.active_sessions, 20)? {
        let session: Session = object(raw)?;
        if !enabled.remove(session.app_key) {
            continue;
        }
        let sources = array(session.devices, 1024)?;
        if sources
            .iter()
            .any(|raw| object::<Device>(raw).is_ok_and(|d| d.id > 0))
        {
            online.push(label(session.display_name)?);
        }
    }
    Ok(Activity::Watching(online))
}

pub(in crate::protocol) fn decode(status: u16, body: &[u8]) -> Listing {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Success<'a> {
        success: bool,
        #[serde(borrow)]
        data: &'a Raw,
    }
    #[derive(Deserialize)]
    struct Data<'a> {
        #[serde(borrow)]
        follows: &'a Raw,
    }
    #[derive(Deserialize)]
    struct User<'a> {
        id: i32,
        #[serde(borrow)]
        username: &'a Raw,
    }
    #[derive(Deserialize)]
    struct Failure<'a> {
        success: bool,
        #[serde(borrow)]
        error: &'a Raw,
    }
    #[derive(Deserialize)]
    struct Reason<'a> {
        code: &'a str,
    }

    let raw = serde_json::from_slice::<&Raw>(body).map_err(|_| Problem::Invalid)?;
    if status != 200 {
        let error: Failure = object(raw)?;
        let reason: Reason = object(error.error)?;
        return Err(match (status, error.success, reason.code) {
            (401, false, "UNAUTHORIZED") => Problem::Expired,
            (503, false, "ACTIVITY_FEATURE_DISABLED") => Problem::Disabled,
            _ => Problem::Invalid,
        });
    }
    let reply: Success = object(raw)?;
    if !reply.success {
        return Err(Problem::Invalid);
    }
    let data: Data = object(reply.data)?;
    let mut ids = HashSet::new();
    let mut rows = Vec::new();
    for raw in array(data.follows, 100)? {
        let row: Entry = object(raw)?;
        let user: User = object(row.user)?;
        if user.id <= 0 || !ids.insert(user.id) {
            return Err(Problem::Invalid);
        }
        rows.push(Follow {
            relation: row.id.map(manage::Id::parse).transpose()?,
            uid: user.id,
            name: label(user.username)?,
            activity: activity(&row)?,
        });
    }
    Ok(rows)
}
