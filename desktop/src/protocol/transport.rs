//! Fixed routes, no implicit authentication, proxy, redirect, retries or cookies.
//! Transport errors and raw replies may contain credentials: never log either.
use super::account::alerts::Route;
use super::account::follows::manage::{self, Call, People, Query};
use super::{
    Attachment, Basic, Error, Identity, ImageStatus, ReportContent,
    account::{Operation, follows},
    active,
    identity::instance,
    origin,
};
use bytes::Bytes;
use reqwest::{
    Client, RequestBuilder, Url,
    header::{ACCEPT, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER},
    multipart::{Form, Part},
};
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value, value::RawValue};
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
// A desktop session includes the profile. The legacy 256×256 RGBA PNG
// can take about 350 KiB as a data URL even without any extra metadata.
const MAX_SESSION_REPLY: usize = 512 * 1024;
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
    Health,
    Register {
        username: &'a str,
        password: &'a str,
    },
    Login {
        username: &'a str,
        password: &'a str,
    },
    SignIn {
        username: &'a str,
        password: &'a str,
        client_id: &'a str,
    },
    Me(&'a str),
    Follows(&'a str),
    Alert(&'a str, Route),
    Manage(&'a str, &'a Call<'a>),
    EditProfile {
        access: &'a str,
        username: Option<&'a str>,
        email: Option<&'a str>,
    },
    EditAvatar {
        access: &'a str,
        avatar: &'a str,
    },
    ChangePassword {
        access: &'a str,
        current: &'a str,
        new: &'a str,
        client_id: &'a str,
    },
    Refresh {
        refresh: &'a str,
        client_id: &'a str,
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
        extra: ReportContent,
    },
    Exit {
        key: &'a str,
        tray: bool,
        event: &'a str,
    },
}

#[derive(PartialEq, Eq)]
enum ResponseKind {
    Standard,
    Health,
    Login,
    Register,
    Logout,
    Account(Operation),
    Alert,
}

fn post<const N: usize>(
    request: RequestBuilder,
    fields: [(&str, &str); N],
) -> Result<RequestBuilder, Error> {
    // Reserve for escaping so credentials stay in the wiping allocation.
    let capacity = fields.iter().map(|(k, v)| k.len() + 2 * v.len() + 8).sum();
    let mut body = Zeroizing::new(Vec::with_capacity(capacity));
    serde_json::to_writer(&mut *body, &BTreeMap::from(fields)).map_err(|_| Error::Invalid)?;
    Ok(request
        .header(CONTENT_TYPE, "application/json")
        .body(Bytes::from_owner(body)))
}

fn report_form(key: &str, basic: Basic, extra: ReportContent) -> Result<Form, Error> {
    // Borrow the credentials and authorized app fields directly. No intermediate Value tree
    // or raw pixel/path input, and the two body buffers keep their wiping owners.
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Data<'a> {
        device_key: &'a str,
        device_fingerprint: &'a str,
        client_version: &'a str,
        app_version: &'a str,
        runtime_session_id: &'a str,
        app_name: &'a str,
        package_name: &'a str,
        status: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        battery_level: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        is_charging: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        screen_status: Option<&'a str>,
    }

    let (fields, png) = match extra {
        ReportContent::Scheduled(mut fields) => {
            let image = fields.screen.take().map(Bytes::from_owner);
            (fields, image)
        }
        ReportContent::Manual(image) => (Attachment::default(), Some(Bytes::from_owner(image))),
    };
    let (app_name, package_name) = fields.app_fields();
    // V2 resolves the key from data. Never echo the validation fingerprint:
    // a concurrent binding change could otherwise trigger a destructive rebind.
    let data = Data {
        device_key: key,
        device_fingerprint: "",
        client_version: env!("CARGO_PKG_VERSION"),
        app_version: env!("CARGO_PKG_VERSION"),
        runtime_session_id: instance(),
        app_name,
        package_name,
        status: if basic.away { "away" } else { "online" },
        battery_level: basic.battery,
        is_charging: basic.charging,
        screen_status: basic.screen,
    };
    // Reserve for the bounded, escaped fields to avoid reallocating mid-write.
    let mut json = Zeroizing::new(Vec::with_capacity(8 * 1024));
    serde_json::to_writer(&mut *json, &data).map_err(|_| Error::Invalid)?;
    let mut form = Form::new().part("data", Part::stream(Bytes::from_owner(json)));
    if let Some(image) = png {
        let png = Part::stream(image)
            .file_name("screenshot.png")
            .mime_str("image/png")
            .map_err(|_| Error::Invalid)?;
        form = form.part("screenshot", png);
    }
    Ok(form)
}

enum Received {
    Standard(Reply),
    Follows(follows::Listing),
    Managed(manage::Response),
}

impl Request<'_> {
    fn operation(&self) -> Option<Operation> {
        match self {
            Self::SignIn { .. } => Some(Operation::Login),
            Self::Me(_) => Some(Operation::Me),
            Self::Follows(_) => Some(Operation::Follows),
            Self::Manage(_, call) => Some(if call.writes() {
                Operation::FollowChange
            } else {
                Operation::FollowLookup
            }),
            Self::EditProfile { .. } | Self::EditAvatar { .. } => Some(Operation::Edit),
            Self::ChangePassword { .. } => Some(Operation::Password),
            Self::Refresh { .. } => Some(Operation::Refresh),
            Self::Logout(_) => Some(Operation::Logout),
            _ => None,
        }
    }

    fn build(self, client: &Client, target: &str) -> Result<RequestBuilder, Error> {
        let request = match self {
            Self::Health => client.get(format!("{target}/api/health/ready")),
            Self::Login { username, password }
            | Self::SignIn {
                username, password, ..
            }
            | Self::Register { username, password } => {
                let action = if matches!(self, Self::Register { .. }) {
                    "register"
                } else {
                    "login"
                };
                let id = match self {
                    Self::SignIn { client_id, .. } => client_id,
                    _ => instance(),
                };
                post(
                    client.post(format!("{target}/api/auth/{action}")),
                    [
                        ("username", username),
                        ("password", password),
                        ("clientInstanceId", id),
                        ("clientVersion", env!("CARGO_PKG_VERSION")),
                    ],
                )?
            }
            Self::Alert(authorization, route) => {
                let request = match route {
                    Route::Enroll(id) | Route::Revoke(id) => {
                        let endpoint = format!("{target}/api/activity/agent/enroll");
                        let req = if matches!(route, Route::Enroll(_)) {
                            client.post(endpoint)
                        } else {
                            client.delete(endpoint)
                        };
                        post(
                            req,
                            [
                                ("installationId", id.to_string().as_str()),
                                ("runtimeChannel", "dev"),
                            ],
                        )?
                    }
                    Route::Bootstrap => {
                        client.get(format!("{target}/api/activity/agent/bootstrap"))
                    }
                    Route::Events(after) => client
                        .get(format!("{target}/api/activity/events"))
                        .query(&[("after", after)]),
                };
                request.bearer_auth(authorization)
            }
            Self::Manage(access, call) => {
                let route = |path: &str| format!("{target}/api/activity/{path}");
                let request = match call {
                    Call::People(People::Followers) => client.get(route("me/followers")),
                    Call::People(People::Blocked) => client.get(route("blocks")),
                    Call::Block(uid) | Call::Unblock(uid) => {
                        let url = route("blocks");
                        let request = if matches!(call, Call::Block(_)) {
                            client.post(url)
                        } else {
                            client.delete(url)
                        };
                        request
                            .header(CONTENT_TYPE, "application/json")
                            .body(Bytes::from_owner(Zeroizing::new(
                                format!(r#"{{"blockedUserId":{uid}}}"#).into_bytes(),
                            )))
                    }
                    Call::Search(query) => {
                        let search = client.get(route("users/search"));
                        match query {
                            Query::Name(name) => search.query(&[("q", name.as_str())]),
                            Query::Uid(uid) => search.query(&[("uid", uid)]),
                        }
                    }
                    Call::Catalog(uid) => {
                        client.get(route("me/apps")).query(&[("targetUserId", uid)])
                    }
                    Call::Rules(id) => client.get(route("rules")).query(&[("followId", id)]),
                    Call::Follow(uid) => client
                        .post(route("follows"))
                        .header(CONTENT_TYPE, "application/json")
                        .body(Bytes::from_owner(Zeroizing::new(
                            format!(r#"{{"targetUserId":{uid}}}"#).into_bytes(),
                        ))),
                    Call::Unfollow(id) => client.delete(route(&format!("follows/{id}"))),
                    Call::Add(id, key) => post(
                        client.post(route("rules")),
                        [("followId", *id), ("appKey", *key)],
                    )?,
                    Call::Toggle(id, enable) => client
                        .patch(route(&format!("rules/{id}")))
                        .header(CONTENT_TYPE, "application/json")
                        .body(if *enable {
                            r#"{"enabled":true}"#
                        } else {
                            r#"{"enabled":false}"#
                        }),
                    Call::Remove(id) => client.delete(route(&format!("rules/{id}"))),
                };
                request.bearer_auth(access)
            }
            Self::Follows(access) => client
                .get(format!("{target}/api/activity/follows"))
                .bearer_auth(access),
            Self::Me(access) => client
                .get(format!("{target}/api/auth/me"))
                .bearer_auth(access),
            Self::EditAvatar { access, avatar } => post(
                client
                    .put(format!("{target}/api/auth/profile"))
                    .bearer_auth(access),
                [("avatar", avatar)],
            )?,
            Self::EditProfile {
                access,
                username,
                email,
            } => {
                let put = client
                    .put(format!("{target}/api/auth/profile"))
                    .bearer_auth(access);
                match (username, email) {
                    (Some(name), Some(address)) => {
                        post(put, [("username", name), ("email", address)])?
                    }
                    (Some(name), None) => post(put, [("username", name)])?,
                    (None, Some(address)) => post(put, [("email", address)])?,
                    (None, None) => return Err(Error::Invalid),
                }
            }
            Self::ChangePassword {
                access,
                current,
                new,
                client_id,
            } => post(
                client
                    .put(format!("{target}/api/auth/profile"))
                    .bearer_auth(access),
                [
                    ("currentPassword", current),
                    ("newPassword", new),
                    ("clientInstanceId", client_id),
                    ("clientVersion", env!("CARGO_PKG_VERSION")),
                ],
            )?,
            Self::Refresh { refresh, client_id } => post(
                client.post(format!("{target}/api/auth/refresh")),
                [
                    ("refreshToken", refresh),
                    ("clientInstanceId", client_id),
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
            Self::Report { key, basic, extra } => client
                .post(format!("{target}/api/v2/status/report"))
                .bearer_auth(key)
                .multipart(report_form(key, basic, extra)?),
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

    pub fn dispatch(
        self,
        target: &str,
        stop: &AtomicBool,
        on_dispatch: impl FnOnce() -> bool,
    ) -> Result<Reply, Error> {
        match self.exchange(target, stop, on_dispatch)? {
            Received::Standard(reply) => Ok(reply),
            Received::Follows(_) | Received::Managed(_) => Err(Error::Invalid),
        }
    }

    pub(super) fn follows(
        access: &str,
        target: &str,
        stop: &AtomicBool,
        on_dispatch: impl FnOnce() -> bool,
    ) -> follows::Listing {
        match Request::Follows(access).exchange(target, stop, on_dispatch) {
            Ok(Received::Follows(list)) => list,
            Ok(Received::Standard(_) | Received::Managed(_)) => Err(follows::Problem::Invalid),
            Err(error) => Err(follows::Problem::Transport(error)),
        }
    }

    pub(super) fn manage(
        access: &str,
        target: &str,
        call: &Call<'_>,
        stop: &AtomicBool,
        on_dispatch: impl FnOnce() -> bool,
    ) -> Result<manage::Response, follows::Problem> {
        match Request::Manage(access, call).exchange(target, stop, on_dispatch) {
            Ok(Received::Managed(response)) => Ok(response),
            Ok(Received::Follows(Err(problem))) => Err(problem),
            Ok(_) => Err(follows::Problem::Invalid),
            Err(error) => Err(follows::Problem::Transport(error)),
        }
    }

    pub(super) fn alert(
        authority: &str,
        target: &str,
        route: Route,
        stop: &AtomicBool,
        on_dispatch: impl FnOnce() -> bool,
    ) -> Result<manage::Response, follows::Problem> {
        match Request::Alert(authority, route).exchange(target, stop, on_dispatch) {
            Ok(Received::Managed(response)) => Ok(response),
            Ok(Received::Follows(Err(problem))) => Err(problem),
            Ok(_) => Err(follows::Problem::Invalid),
            Err(error) => Err(follows::Problem::Transport(error)),
        }
    }

    fn exchange(
        self,
        target: &str,
        stop: &AtomicBool,
        on_dispatch: impl FnOnce() -> bool,
    ) -> Result<Received, Error> {
        active(stop)?;
        check_origin(target)?;
        let runtime = Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::Network)?;
        // Retain a known delay before any later step can mask it, including
        // cancellation of the temporary logout after a refused key exchange.
        let operation = self.operation();
        let cooldown = match self {
            Self::Login { .. } | Self::DeviceKey { .. } => Some(super::pairing_delay(true)),
            Self::Register { .. } => Some(&super::REGISTRATION),
            Self::Health => Some(&super::READINESS),
            Self::Alert(_, route) => Some(route.cooldown()),
            // A response may reach this layer after the UI revoked the
            // grant. Retain server limits independently of its receipts.
            Self::Validate { .. } | Self::Report { .. } => Some(super::pairing_delay(false)),
            _ => operation.map(Operation::cooldown),
        };
        if let Some(reason) = cooldown.and_then(|c| c.limited(target)) {
            return Err(reason);
        }
        let mut observed = None;
        let result = runtime.block_on(async {
            let wait = if matches!(
                self,
                Self::Logout(_) | Self::Exit { .. } | Self::Alert(_, Route::Revoke(_))
            ) {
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
            let kind = match self {
                Self::Health => ResponseKind::Health,
                Self::Alert(_, _) => ResponseKind::Alert,
                Self::Login { .. } => ResponseKind::Login,
                Self::Register { .. } => ResponseKind::Register,
                Self::Logout(_) => ResponseKind::Logout,
                _ => operation.map_or(ResponseKind::Standard, ResponseKind::Account),
            };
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
                read(response, &url, kind, &mut observed).await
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
        if let Some(delay) = observed
            && let Some(cooldown) = cooldown
        {
            cooldown.update(target, Some(delay), std::time::Instant::now());
        }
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

async fn read_json(response: reqwest::Response, limit: usize) -> Result<Reply, Error> {
    let bytes = read_body(response, limit, Error::Unconfirmed).await?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Unconfirmed)
}

async fn read_body(
    mut response: reqwest::Response,
    limit: usize,
    too_large: Error,
) -> Result<Zeroizing<Vec<u8>>, Error> {
    let headers = response.headers();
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
    if declared.is_some_and(|n| n > limit) {
        return Err(too_large);
    }
    let reserve = if limit == MAX_SESSION_REPLY {
        limit
    } else {
        4096
    };
    let mut bytes = Zeroizing::new(Vec::with_capacity(declared.unwrap_or(reserve)));
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Unconfirmed)? {
        if chunk.len() > limit - bytes.len() {
            return Err(too_large);
        }
        // A chunked response can include many avatars. Wipe the previous
        // allocation when growing, without reserving the full limit up front.
        let next = bytes.len() + chunk.len();
        if next > bytes.capacity() {
            let capacity = next.max(2 * bytes.capacity()).min(limit);
            let mut grown = Zeroizing::new(Vec::with_capacity(capacity));
            grown.extend_from_slice(&bytes);
            bytes = grown;
        }
        bytes.extend_from_slice(&chunk);
    }
    if declared.is_some_and(|n| n != bytes.len()) {
        return Err(Error::Unconfirmed);
    }
    Ok(bytes)
}

// The pinned login and signup routes return the remaining delay in a
// specific localized envelope without a Retry-After header. Never display
// remote text, and never infer a deadline from unrelated numbers.
fn auth_delay(reply: &Reply) -> Option<u64> {
    if reply["success"] != false || reply.as_object()?.len() != 2 {
        return None;
    }
    let seconds = reply["message"]
        .as_str()?
        .strip_prefix("尝试次数过多，请")?
        .strip_suffix("秒后再试")?;
    if !seconds.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    seconds
        .parse::<u64>()
        .ok()
        .filter(|n| (1..=900).contains(n))
}

async fn read(
    response: reqwest::Response,
    url: &Url,
    kind: ResponseKind,
    observed: &mut Option<Error>,
) -> Result<Received, Error> {
    let status = response.status().as_u16();
    if response.url() != url || (300..400).contains(&status) {
        return Err(Error::Unconfirmed);
    }
    let management = matches!(
        kind,
        ResponseKind::Alert
            | ResponseKind::Account(Operation::FollowLookup | Operation::FollowChange)
    );
    if management && matches!(status, 200 | 201 | 400 | 401 | 403 | 404 | 405 | 409 | 410) {
        let limit = match (status, &kind) {
            (200, ResponseKind::Alert) => super::account::alerts::MAX_REPLY,
            (200, ResponseKind::Account(Operation::FollowLookup)) => follows::MAX_BYTES,
            (200 | 201, _) => MAX_SESSION_REPLY,
            _ => 4096,
        };
        let body = match read_body(response, limit, Error::Invalid).await {
            Ok(body) => body,
            Err(Error::Invalid) => return Ok(Received::Follows(Err(follows::Problem::TooLarge))),
            Err(_) if matches!(status, 403 | 404 | 405 | 410) => Zeroizing::new(Vec::new()),
            Err(_) => return Err(Error::Unconfirmed),
        };
        return Ok(Received::Managed(manage::Response { status, body }));
    }
    let listing = kind == ResponseKind::Account(Operation::Follows);
    if listing && matches!(status, 200 | 401 | 403 | 404 | 405 | 410) {
        use follows::Problem;
        let result = match status {
            403 => Err(Problem::Forbidden),
            404 | 405 | 410 => Err(Problem::Unsupported),
            _ => {
                let limit = if status == 200 {
                    follows::MAX_BYTES
                } else {
                    4096
                };
                match read_body(response, limit, Error::Invalid).await {
                    Ok(body) => follows::decode(status, &body),
                    Err(Error::Invalid) => Err(Problem::TooLarge),
                    Err(_) => Err(Problem::Invalid),
                }
            }
        };
        return Ok(Received::Follows(result));
    }
    if let ResponseKind::Account(operation) = kind
        && (status == 401 || (operation == Operation::Edit && status == 409))
    {
        let mut reply = read_json(response, 4096).await?;
        reply.refusal = Some(
            operation
                .refusal(status, &reply)
                .ok_or(Error::Unconfirmed)?,
        );
        return Ok(Received::Standard(reply));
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
        if status != 429 {
            let reason = Error::Unavailable(wait.unwrap_or(0));
            *observed = Some(reason);
            if (listing || management)
                && status == 503
                && let Ok(body) = read_body(response, 4096, Error::Unconfirmed).await
                && let Err(follows::Problem::Disabled) = follows::decode(status, &body)
            {
                return Ok(Received::Follows(Err(follows::Problem::Disabled)));
            }
            return Err(reason);
        }
        let mut reason = Error::Limited(wait.unwrap_or(60));
        *observed = Some(reason);
        if wait.is_none()
            && matches!(
                kind,
                ResponseKind::Login
                    | ResponseKind::Register
                    | ResponseKind::Account(Operation::Login)
            )
            && let Ok(reply) = read_json(response, 4096).await
            && let Some(seconds) = auth_delay(&reply)
        {
            reason = Error::Limited(seconds);
            *observed = Some(reason);
        }
        return Err(reason);
    }
    let duplicate = kind == ResponseKind::Register && status == 409;
    if kind != ResponseKind::Standard && status != 200 && !duplicate {
        return Err(Error::Unconfirmed);
    }
    let limit = if matches!(
        kind,
        ResponseKind::Login | ResponseKind::Register | ResponseKind::Account(_)
    ) && status == 200
    {
        MAX_SESSION_REPLY
    } else {
        MAX_REPLY
    };
    let mut reply = read_json(response, limit).await?;
    reply.http_status = Some(status);
    // This route has no machine-readable name conflict code. Only its
    // specific negative envelope establishes an existing account.
    if duplicate
        && reply["success"] == false
        && reply["message"] == "该用户名已被注册"
        && reply.as_object().is_some_and(|fields| fields.len() == 2)
    {
        return Err(Error::Conflict);
    }
    if status == 404 && reply["code"] == "DEVICE_CREDENTIAL_INVALID" {
        return Err(Error::Rejected);
    }
    if !(200..300).contains(&status) {
        return Err(Error::Unconfirmed);
    }
    Ok(Received::Standard(reply))
}

// Retain nullable fields without constructing a preferences tree.
// Typed fields reject repeated id/username keys, including escaped aliases.
#[derive(Deserialize)]
pub(super) struct User {
    pub(super) id: i32,
    pub(super) username: Option<String>,
    #[serde(default, deserialize_with = "nullable_text")]
    pub(super) email: Option<Option<String>>,
    #[serde(default, deserialize_with = "nullable_text")]
    pub(super) avatar: Option<Option<String>>,
    pub(super) role: Option<String>,
}

// Missing data must never acknowledge removal of an email or avatar.
fn nullable_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

impl Drop for User {
    fn drop(&mut self) {
        self.username.zeroize();
        self.email.zeroize();
        self.avatar.zeroize();
    }
}

pub(super) struct Reply {
    // Only the transport assigns this. A JSON field is not an HTTP status.
    pub(super) http_status: Option<u16>,
    pub(super) user: Option<User>,
    pub(super) refusal: Option<super::account::Refusal>,
    fields: Value,
    pub(super) image: ImageStatus,
    pub(super) stored_image: Option<(i32, u64)>,
    pub(super) ready: bool,
}

// server-import 1d1303e reports readiness only when its database is ready.
// Check the nested objects before conversion to Value loses duplicate keys.
// Serde also accepts positional arrays for structs, hence both object checks.
fn readiness(raw: &RawValue) -> bool {
    #[derive(Deserialize)]
    struct Data<'a> {
        status: String,
        #[serde(borrow)]
        dependencies: &'a RawValue,
    }
    #[derive(Deserialize)]
    struct Dependencies {
        database: String,
    }
    let Ok(data) = serde_json::from_str::<Data>(raw.get()) else {
        return false;
    };
    raw.get().starts_with('{')
        && data.status == "ready"
        && data.dependencies.get().starts_with('{')
        && serde_json::from_str::<Dependencies>(data.dependencies.get())
            .is_ok_and(|deps| deps.database == "ready")
}

// With serde_json's raw_value feature, Value can interpret a reserved object
// key as embedded JSON. Keep objects as objects so they can never impersonate
// a boolean acknowledgement, null binding, or string credential on the wire.
fn field(raw: &RawValue) -> serde_json::Result<Value> {
    if raw.get().starts_with('{') {
        serde_json::from_str(raw.get()).map(Value::Object)
    } else {
        serde_json::from_str(raw.get())
    }
}

// Parse the optional sub-receipt separately. A malformed field or duplicate
// key cannot imply storage or invalidate an independent status confirmation.
// Match S's stored path without retaining it, the owner or any URL.
fn image_device(path: &str) -> Option<i32> {
    let path = path.strip_prefix("/uploads/screenshots/")?;
    let (owner, path) = path.split_once('/')?;
    let (device, file) = path.split_once('/')?;
    let stamp = file.strip_prefix("screenshot_")?.strip_suffix(".png")?;
    if ![owner, device, stamp]
        .iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    device.parse::<i32>().ok().filter(|d| *d > 0)
}

fn image_result(raw: &RawValue) -> (ImageStatus, Option<(i32, u64)>) {
    #[derive(Deserialize)]
    struct Receipt {
        uploaded: Option<bool>,
        error: Option<String>,
        size: Option<u64>,
        path: Option<String>,
    }

    // Serde can also deserialize a struct from a positional array.
    if !raw.get().starts_with('{') {
        return (ImageStatus::Unknown, None);
    }
    let Ok(receipt) = serde_json::from_str::<Receipt>(raw.get()) else {
        return (ImageStatus::Unknown, None);
    };
    // V2 can write the file before a database error, and report both at once.
    if receipt.uploaded == Some(false) || receipt.error.is_some_and(|s| !s.is_empty()) {
        (ImageStatus::Failed, None)
    } else if receipt.uploaded == Some(true) {
        let stored = receipt
            .path
            .as_deref()
            .and_then(image_device)
            .zip(receipt.size);
        (ImageStatus::Stored, stored)
    } else {
        (ImageStatus::Unknown, None)
    }
}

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
        &self.fields
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        for field in ["accessToken", "token", "refreshToken", "deviceKey"] {
            if let Some(Value::String(value)) = self.fields.get_mut(field) {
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
                let mut reply = Reply {
                    http_status: None,
                    fields: Value::Object(Map::new()),
                    image: ImageStatus::Unknown,
                    stored_image: None,
                    ready: false,
                    user: None,
                    refusal: None,
                };
                let fields = reply.fields.as_object_mut().expect("initialized as object");
                while let Some(key) = map.next_key::<String>()? {
                    if fields.contains_key(&key) {
                        return Err(de::Error::custom("duplicate response field"));
                    }
                    // A repeated takeover.occurred must not mask a conflict.
                    let value = if key == "takeover" {
                        map.next_value::<Option<Reply>>()?
                            .map_or(Value::Null, |mut nested| nested.fields.take())
                    } else if key == "user" {
                        let raw = map.next_value::<&RawValue>()?.get();
                        if raw.starts_with('{') {
                            reply.user =
                                serde_json::from_str::<User>(raw).ok().filter(|u| u.id > 0);
                        }
                        Value::Null
                    } else if key == "data" {
                        reply.ready = readiness(map.next_value::<&RawValue>()?);
                        // Keep the key, never expose other service metadata.
                        Value::Null
                    } else if key == "screenshot" {
                        (reply.image, reply.stored_image) =
                            image_result(map.next_value::<&RawValue>()?);
                        // Retain the key for duplicate detection, not the path or error.
                        Value::Null
                    } else {
                        field(map.next_value::<&RawValue>()?).map_err(de::Error::custom)?
                    };
                    fields.insert(key, value);
                }
                Ok(reply)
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
