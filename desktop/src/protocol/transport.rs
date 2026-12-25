//! Fixed routes, no implicit authentication, proxy, redirect, retries or cookies.
//! Transport errors and raw replies may contain credentials: never log either.
use super::{Basic, Error, Identity, active, identity::instance, origin};
use reqwest::{
    Client, RequestBuilder, Url,
    header::{ACCEPT, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER},
    multipart::Form,
};
use serde::{Deserialize, Deserializer, de};
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    fmt,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    ops::Deref,
    pin::pin,
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio::{runtime::Builder, time::timeout};
use zeroize::{Zeroize, Zeroizing};

const MAX_REPLY: usize = 96 * 1024;
const WAIT: Duration = Duration::from_secs(8);
const CLOSE_WAIT: Duration = Duration::from_millis(1200);
const CANCEL_CHECK: Duration = Duration::from_millis(25);

pub(super) fn check_origin(target: &str) -> Result<(), Error> {
    if origin(target).as_deref() != Some(target) {
        return Err(Error::Invalid);
    }
    // Tests and non-Windows builds must never send a real machine identity or
    // depend on DNS, environment proxies, or hosts-file mappings.
    #[cfg(any(test, not(windows)))]
    if !matches!(
        Url::parse(target).ok().as_ref().and_then(Url::host_str),
        Some("127.0.0.1" | "[::1]")
    ) {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) enum Request<'a> {
    Login {
        username: &'a str,
        password: &'a str,
    },
    DeviceKey {
        access: &'a str,
        identity: &'a Identity,
    },
    Logout(&'a str),
    Validate {
        key: &'a str,
        identity: &'a Identity,
    },
    Report {
        key: &'a str,
        basic: Basic,
    },
    Exit {
        key: &'a str,
        tray: bool,
        event: &'a str,
    },
}

fn post<const N: usize>(
    request: RequestBuilder,
    fields: [(&str, &str); N],
) -> Result<RequestBuilder, Error> {
    let body = serde_json::to_vec(&BTreeMap::from(fields)).map_err(|_| Error::Invalid)?;
    Ok(request.header(CONTENT_TYPE, "application/json").body(body))
}

impl Request<'_> {
    fn build(self, client: &Client, target: &str) -> Result<RequestBuilder, Error> {
        let request = match self {
            Self::Login { username, password } => post(
                client.post(format!("{target}/api/auth/login")),
                [
                    ("username", username),
                    ("password", password),
                    ("clientInstanceId", instance()),
                    ("clientVersion", env!("CARGO_PKG_VERSION")),
                ],
            )?,
            Self::DeviceKey { access, identity } => post(
                client
                    .post(format!("{target}/api/auth/device-key"))
                    .bearer_auth(access),
                [
                    ("deviceName", &identity.name),
                    ("platform", "Windows"),
                    ("deviceFingerprint", &identity.fingerprint),
                ],
            )?,
            Self::Logout(refresh) => post(
                client.post(format!("{target}/api/auth/logout")),
                [("refreshToken", refresh)],
            )?,
            Self::Validate { key, identity } => {
                let mut url = Url::parse(&format!("{target}/api/device/validate"))
                    .map_err(|_| Error::Invalid)?;
                url.query_pairs_mut()
                    .append_pair("fingerprint", &identity.fingerprint);
                client.get(url).bearer_auth(key)
            }
            Self::Report { key, basic } => {
                // The v2 server reads the key from data as well as the header.
                // Never echo the validation fingerprint: that can trigger a
                // destructive rebind if the remote binding changed meanwhile.
                let data = serde_json::json!({
                    "deviceKey": key,
                    "deviceFingerprint": "",
                    "clientVersion": env!("CARGO_PKG_VERSION"),
                    "appVersion": env!("CARGO_PKG_VERSION"),
                    "runtimeSessionId": instance(),
                    "appName": "隐身模式",
                    "packageName": "",
                    "status": if basic.away { "away" } else { "online" },
                    "batteryLevel": basic.battery,
                    "isCharging": basic.charging,
                    "screenStatus": "on",
                });
                client
                    .post(format!("{target}/api/v2/status/report"))
                    .bearer_auth(key)
                    .multipart(Form::new().text("data", data.to_string()))
            }
            Self::Exit { key, tray, event } => {
                let now = OffsetDateTime::now_utc()
                    .format(&Rfc3339)
                    .map_err(|_| Error::Invalid)?;
                post(
                    client
                        .post(format!("{target}/api/v2/status/lifecycle"))
                        .bearer_auth(key),
                    [
                        ("eventId", event),
                        ("eventType", "client_exit"),
                        ("reason", "user_requested"),
                        ("source", if tray { "tray" } else { "window_close" }),
                        ("runtimeSessionId", instance()),
                        ("occurredAt", &now),
                        ("clientVersion", env!("CARGO_PKG_VERSION")),
                    ],
                )?
            }
        };
        Ok(request
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store"))
    }

    pub fn send(self, target: &str, stop: &AtomicBool) -> Result<Reply, Error> {
        self.dispatch(target, stop, || true)
    }

    pub fn dispatch(
        self,
        target: &str,
        stop: &AtomicBool,
        on_dispatch: impl FnOnce() -> bool,
    ) -> Result<Reply, Error> {
        active(stop)?;
        check_origin(target)?;
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Network)?;
        let result = runtime.block_on(async {
            let wait = if matches!(self, Self::Logout(_) | Self::Exit { .. }) {
                CLOSE_WAIT
            } else {
                WAIT
            };
            let client = Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .no_proxy()
                .resolve_to_addrs(
                    "localhost",
                    &[
                        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
                        SocketAddr::from((Ipv6Addr::LOCALHOST, 0)),
                    ],
                )
                .timeout(wait)
                .build()
                .map_err(|_| Error::Network)?;
            let request = self
                .build(&client, target)?
                .build()
                .map_err(|_| Error::Invalid)?;
            let url = request.url().clone();
            let mut operation = pin!(async {
                active(stop)?;
                if !on_dispatch() {
                    return Err(Error::Cancelled);
                }
                active(stop)?;
                let response = client.execute(request).await.map_err(|_| Error::Network)?;
                read(response, &url).await
            });
            // Poll the SAME future across cancellation checks. Dropping it on
            // cancellation abandons the response, not any bytes already sent.
            loop {
                active(stop)?;
                if let Ok(answer) = timeout(CANCEL_CHECK, &mut operation).await {
                    active(stop)?;
                    break answer;
                }
            }
        });
        // The OS may still be resolving a host. Don't wait for the DNS worker.
        runtime.shutdown_background();
        result
    }
}

fn retry_after(value: &str, now: SystemTime) -> Option<u64> {
    let seconds = if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()) {
        value.parse::<u64>().unwrap_or(u64::MAX)
    } else {
        let remaining = httpdate::parse_http_date(value)
            .ok()?
            .duration_since(now)
            .ok()?;
        remaining.as_secs() + u64::from(remaining.subsec_nanos() != 0)
    };
    (seconds > 0).then_some(seconds.min(86_400))
}

async fn read(mut response: reqwest::Response, url: &Url) -> Result<Reply, Error> {
    let status = response.status().as_u16();
    if response.url() != url || (300..400).contains(&status) {
        return Err(Error::Unconfirmed);
    }
    if matches!(status, 401 | 403) {
        return Err(Error::Rejected);
    }
    let headers = response.headers();
    if status == 429 || (500..600).contains(&status) {
        let wait = headers
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| retry_after(v, SystemTime::now()));
        return Err(if status == 429 {
            Error::Limited(wait.unwrap_or(60))
        } else {
            Error::Unavailable(wait.unwrap_or(0))
        });
    }
    let media = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .ok_or(Error::Unconfirmed)?;
    if !media.trim().eq_ignore_ascii_case("application/json")
        || headers.get_all(CONTENT_TYPE).iter().count() != 1
    {
        return Err(Error::Unconfirmed);
    }
    let declared = headers
        .get(CONTENT_LENGTH)
        .map(|v| {
            v.to_str()
                .ok()
                .and_then(|n| n.parse::<usize>().ok())
                .ok_or(Error::Unconfirmed)
        })
        .transpose()?;
    if declared.is_some_and(|n| n > MAX_REPLY) {
        return Err(Error::Unconfirmed);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unconfirmed)? {
        if chunk.len() > MAX_REPLY - bytes.len() {
            return Err(Error::Unconfirmed);
        }
        bytes.extend_from_slice(&chunk);
    }
    if declared.is_some_and(|n| n != bytes.len()) {
        return Err(Error::Unconfirmed);
    }
    let reply: Reply = serde_json::from_slice(&bytes).map_err(|_| Error::Unconfirmed)?;
    if status == 404 && reply["code"] == "DEVICE_CREDENTIAL_INVALID" {
        return Err(Error::Rejected);
    }
    if !(200..300).contains(&status) {
        return Err(Error::Unconfirmed);
    }
    Ok(reply)
}

pub(super) struct Reply(Value);

impl Reply {
    pub fn positive(&self) -> bool {
        self["success"] == true
            && ["ok", "accepted"]
                .iter()
                .all(|key| self.get(key).is_none_or(|v| v == true))
    }
}

impl Deref for Reply {
    type Target = Value;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        for field in ["accessToken", "token", "refreshToken", "deviceKey"] {
            if let Some(Value::String(value)) = self.0.get_mut(field) {
                value.zeroize();
            }
        }
    }
}

// Do not silently overwrite a rejection (or a key) with a second field.
// Deserialize the top-level response as an object, never an array or a scalar.
impl<'de> Deserialize<'de> for Reply {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object;
        impl<'de> de::Visitor<'de> for Object {
            type Value = Reply;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a response object")
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Reply, A::Error> {
                let mut fields = Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    // A repeated takeover.occurred must not mask a conflict.
                    let value = if key == "takeover" {
                        map.next_value::<Option<Reply>>()?
                            .map_or(Value::Null, |mut nested| nested.0.take())
                    } else {
                        map.next_value()?
                    };
                    if fields.insert(key, value).is_some() {
                        return Err(de::Error::custom("duplicate response field"));
                    }
                }
                Ok(Reply(Value::Object(fields)))
            }
        }
        deserializer.deserialize_map(Object)
    }
}

#[test]
fn retry_dates_round_up_and_never_exceed_one_day() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_millis(1500);
    assert_eq!(retry_after("Thu, 01 Jan 1970 00:01:00 GMT", now), Some(59));
    assert_eq!(retry_after("Thu, 01 Jan 1970 00:00:01 GMT", now), None);
    assert_eq!(retry_after("100000000000000000000", now), Some(86_400));
    for invalid in ["", "0", "-1", "nan"] {
        assert_eq!(retry_after(invalid, now), None);
    }
}
