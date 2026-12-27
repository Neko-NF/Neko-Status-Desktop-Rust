//! Parse only the server fields needed for delivery. In particular, don't
//! allocate a JSON tree for avatars, devices, snapshot URLs or event payload.
use super::*;
use serde::{
    Deserialize,
    de::{self, Deserializer, SeqAccess, Visitor},
};
use serde_json::value::RawValue as Raw;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub const MAX_BODY: usize = 8 * 1024 * 1024;

fn object<'a, T: Deserialize<'a>>(raw: &'a Raw) -> Result<T> {
    // Serde can also decode positional arrays as structs.
    if !raw.get().starts_with('{') {
        return Err(Fault::Invalid);
    }
    serde_json::from_str(raw.get()).map_err(|_| Fault::Invalid)
}

fn list(raw: &Raw, limit: usize) -> Result<Vec<&Raw>> {
    struct Bounded(usize);
    impl<'de> Visitor<'de> for Bounded {
        type Value = Vec<&'de Raw>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a bounded array")
        }
        fn visit_seq<S: SeqAccess<'de>>(
            self,
            mut seq: S,
        ) -> std::result::Result<Self::Value, S::Error> {
            let mut out = vec![];
            while let Some(raw) = seq.next_element()? {
                if out.len() >= self.0 {
                    return Err(de::Error::custom("limit"));
                }
                out.push(raw);
            }
            Ok(out)
        }
    }
    if !raw.get().starts_with('[') {
        return Err(Fault::Invalid);
    }
    serde_json::Deserializer::from_str(raw.get())
        .deserialize_seq(Bounded(limit))
        .map_err(|_| Fault::Limit)
}

fn data(status: u16, body: &[u8]) -> Result<&Raw> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Envelope<'a> {
        success: bool,
        #[serde(borrow)]
        data: &'a Raw,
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
    if body.len() > MAX_BODY {
        return Err(Fault::Limit);
    }
    let parse = || serde_json::from_slice::<&Raw>(body).map_err(|_| Fault::Invalid);
    match status {
        200 => {
            let reply: Envelope<'_> = object(parse()?)?;
            reply.success.then_some(reply.data).ok_or(Fault::Invalid)
        }
        401 | 403 => Err(Fault::Unauthorized),
        404 | 405 | 410 => Err(Fault::Unsupported),
        429 => Err(Fault::Limited),
        503 => {
            if let Ok(failure) = parse().and_then(object::<Failure<'_>>)
                && !failure.success
                && object::<Reason<'_>>(failure.error)
                    .is_ok_and(|r| r.code == "ACTIVITY_FEATURE_DISABLED")
            {
                return Err(Fault::Disabled);
            }
            Err(Fault::Offline)
        }
        500..=599 => Err(Fault::Offline),
        _ => Err(Fault::Invalid),
    }
}

fn cursor(s: &str) -> Result<u64> {
    if !s.is_empty()
        && s.len() <= 19
        && (s.len() == 1 || !s.starts_with('0'))
        && s.bytes().all(|c| c.is_ascii_digit())
    {
        return s
            .parse::<i64>()
            .map(|n| n as u64)
            .map_err(|_| Fault::Invalid);
    }
    Err(Fault::Invalid)
}

fn uuid(s: &str) -> Result<Uuid> {
    Uuid::try_parse(s)
        .ok()
        .filter(|id| s.len() == 36 && !id.is_nil())
        .ok_or(Fault::Invalid)
}

fn millis(value: &str) -> Result<u64> {
    let t = OffsetDateTime::parse(value, &Rfc3339).map_err(|_| Fault::Invalid)?;
    let ns = t.unix_timestamp_nanos();
    if ns <= 0 || ns % 1_000_000 != 0 {
        return Err(Fault::Invalid);
    }
    u64::try_from(ns / 1_000_000).map_err(|_| Fault::Invalid)
}

fn app(s: &str) -> Result<[u8; 32]> {
    let stem = s
        .strip_prefix("win32:")
        .and_then(|p| p.strip_suffix(".exe"))
        .ok_or(Fault::Invalid)?;
    if !(1..=124).contains(&stem.len())
        || !stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._+-".contains(&b))
    {
        return Err(Fault::Invalid);
    }
    Ok(Sha256::digest(s).into())
}

#[derive(Deserialize)]
struct User {
    id: i32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: i32,
    owner_id: i32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Bootstrap<'a> {
    protocol_version: u8,
    latest_event_id: &'a str,
    server_time: &'a str,
    #[serde(borrow)]
    user: &'a Raw,
    #[serde(borrow)]
    device: &'a Raw,
    #[serde(borrow)]
    follows: &'a Raw,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Follow<'a> {
    allowed: bool,
    #[serde(borrow)]
    user: &'a Raw,
    #[serde(borrow)]
    rules: &'a Raw,
    #[serde(borrow)]
    active_sessions: &'a Raw,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry<'a> {
    id: &'a str,
    app_key: &'a str,
    enabled: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session<'a> {
    id: &'a str,
    app_key: &'a str,
}

pub(super) fn bootstrap(binding: Binding, status: u16, body: &[u8]) -> Result<Snapshot> {
    let reply: Bootstrap<'_> = object(data(status, body)?)?;
    let device: Device = object(reply.device)?;
    if reply.protocol_version != 1 {
        return Err(Fault::Unsupported);
    }
    if device.id != binding.device
        || device.owner_id != binding.account
        || object::<User>(reply.user)?.id != binding.account
    {
        return Err(Fault::Unauthorized);
    }
    let mut snapshot = Snapshot {
        cursor: cursor(reply.latest_event_id)?,
        now: millis(reply.server_time)?,
        rules: HashSet::new(),
        active: HashSet::new(),
    };
    let mut users = HashSet::new();
    let mut ids = HashSet::new();
    for raw in list(reply.follows, 100)? {
        let follow: Follow<'_> = object(raw)?;
        let target = object::<User>(follow.user)?.id;
        if target <= 0 || target == binding.account || !users.insert(target) {
            return Err(Fault::Invalid);
        }
        let mut apps = HashSet::new();
        for raw in list(follow.rules, 20)? {
            let rule: Entry<'_> = object(raw)?;
            let id = uuid(rule.id)?;
            let app = app(rule.app_key)?;
            if !apps.insert(app) || !ids.insert(id) {
                return Err(Fault::Invalid);
            }
            if ids.len() > 200 {
                return Err(Fault::Limit);
            }
            if follow.allowed && rule.enabled {
                snapshot.rules.insert(Rule { target, id, app });
            }
        }
        if !follow.allowed {
            continue;
        }
        for raw in list(follow.active_sessions, 20)? {
            let session: Session<'_> = object(raw)?;
            snapshot
                .active
                .insert((target, app(session.app_key)?, uuid(session.id)?));
        }
    }
    Ok(snapshot)
}

pub(super) enum Change {
    Entered(Rule, Candidate),
    Ended(Rule, Uuid),
    Hidden(i32, [u8; 32]),
    Revoked(i32),
    Skip,
}
pub(super) struct Batch {
    pub items: Vec<(u64, Change)>,
    pub cursor: u64,
    pub more: bool,
}
pub(super) enum Packet {
    Reset,
    Events(Batch),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    target_user_id: i32,
    rule_id: Option<&'a str>,
    app_key: Option<&'a str>,
    session_id: Option<&'a str>,
    created_at: &'a str,
    created_at_ms: u64,
}

fn event(raw: &Raw, frame: Option<(u64, &str)>) -> Result<(u64, Change)> {
    let item: Item<'_> = object(raw)?;
    let id = cursor(item.id)?;
    let target = item.target_user_id;
    if id == 0
        || target <= 0
        || frame.is_some_and(|m| m != (id, item.kind))
        || millis(item.created_at)? != item.created_at_ms
    {
        return Err(Fault::Invalid);
    }
    let change = match item.kind {
        "activity.revoked" => Change::Revoked(target),
        "activity.app_hidden" => Change::Hidden(target, app(item.app_key.ok_or(Fault::Invalid)?)?),
        "activity.entered" | "activity.ended" => {
            // S uses ON DELETE SET NULL. Never map an orphan to a new rule.
            let (Some(rule), Some(session)) = (item.rule_id, item.session_id) else {
                return Ok((id, Change::Skip));
            };
            let rule = Rule {
                target,
                id: uuid(rule)?,
                app: app(item.app_key.ok_or(Fault::Invalid)?)?,
            };
            let session = uuid(session)?;
            if item.kind == "activity.ended" {
                Change::Ended(rule, session)
            } else {
                Change::Entered(
                    rule,
                    Candidate {
                        session,
                        created: item.created_at_ms,
                    },
                )
            }
        }
        _ => return Err(Fault::Invalid),
    };
    Ok((id, change))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<'a> {
    cursor: &'a str,
    has_more: bool,
    #[serde(borrow)]
    events: &'a Raw,
    #[serde(borrow)]
    reset: Option<&'a Raw>,
}
#[derive(Deserialize)]
struct Reset<'a> {
    reason: &'a str,
    cursor: &'a str,
}

fn batch(raw: &Raw, expected_reset: Option<u64>) -> Result<Packet> {
    let page: Page<'_> = object(raw)?;
    let end = cursor(page.cursor)?;
    let events = list(page.events, 100)?;
    if let Some(raw) = page.reset {
        let reset: Reset<'_> = object(raw)?;
        if page.has_more
            || !events.is_empty()
            || page.cursor != reset.cursor
            || expected_reset.is_some_and(|n| n != end)
            || !matches!(reset.reason, "cursor_ahead" | "cursor_expired")
        {
            return Err(Fault::Invalid);
        }
        return Ok(Packet::Reset);
    }
    if expected_reset.is_some() {
        return Err(Fault::Invalid);
    }
    let mut previous = 0;
    let mut items = Vec::with_capacity(events.len());
    for value in events {
        let (id, change) = event(value, None)?;
        if id <= previous || id > end {
            return Err(Fault::Invalid);
        }
        previous = id;
        items.push((id, change));
    }
    Ok(Packet::Events(Batch {
        items,
        cursor: end,
        more: page.has_more,
    }))
}

pub(super) fn page(status: u16, body: &[u8]) -> Result<Packet> {
    batch(data(status, body)?, None)
}
