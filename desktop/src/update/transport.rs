use super::{API, Failure, Outcome, confirm_empty, latest};
use reqwest::{
    Client, Response, StatusCode,
    header::{
        ACCEPT, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, LOCATION,
        RETRY_AFTER,
    },
};
use std::{
    pin::pin,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{runtime::Builder, time::timeout};

pub(super) const BUDGET: Duration = Duration::from_secs(10);
const MAX_JSON: usize = 512 * 1024;
pub(super) static LIMIT: Limit = Limit(Mutex::new(None));

#[derive(Default)]
pub(super) struct Limit(Mutex<Option<Instant>>);

impl Limit {
    pub(super) fn remaining(&self) -> u64 {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map_or(0, |until| {
                until
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    .ceil() as u64
            })
    }

    fn record(&self, status: StatusCode, headers: &HeaderMap) {
        let now = SystemTime::now();
        let after = headers
            .get(RETRY_AFTER)
            .and_then(|s| s.to_str().ok())
            .and_then(|s| {
                s.parse::<u64>().ok().or_else(|| {
                    let d = httpdate::parse_http_date(s)
                        .ok()?
                        .duration_since(now)
                        .ok()?;
                    Some(d.as_secs() + u64::from(d.subsec_nanos() != 0))
                })
            });
        let empty = headers
            .get("x-ratelimit-remaining")
            .is_some_and(|v| v == "0");
        let reset = if empty {
            headers
                .get("x-ratelimit-reset")
                .and_then(|s| s.to_str().ok()?.parse::<u64>().ok())
                .zip(now.duration_since(UNIX_EPOCH).ok())
                .map(|(until, since)| until.saturating_sub(since.as_secs()))
        } else {
            None
        };
        let seconds = after.max(reset).unwrap_or(0);
        let seconds = match status {
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS if seconds == 0 => 60,
            _ if empty && seconds == 0 => 60,
            _ => seconds,
        };
        if seconds != 0 {
            let deadline = Instant::now() + Duration::from_secs(seconds.min(86_400));
            let mut limit = self.0.lock().unwrap_or_else(|e| e.into_inner());
            *limit = (*limit).max(Some(deadline));
        }
    }
}

pub fn remaining() -> u64 {
    LIMIT.remaining()
}

#[derive(Clone, Copy)]
pub(super) enum Service {
    GitHub,
    #[cfg(test)]
    Fixture(u16),
}

impl Service {
    pub(super) fn base(&self) -> Result<String, Failure> {
        match self {
            Self::GitHub if cfg!(all(windows, not(test))) => Ok(API.into()),
            Self::GitHub => Err(Failure::Unavailable),
            #[cfg(test)]
            Self::Fixture(port) => Ok(format!(
                "http://127.0.0.1:{port}/repos/Neko-NF/Neko-Status-Desktop-Rust/releases"
            )),
        }
    }
}

pub fn check(active: impl Fn() -> bool) -> Outcome {
    run(Service::GitHub, &LIMIT, active)
}

fn run(service: Service, delay: &Limit, active: impl Fn() -> bool) -> Outcome {
    drive(BUDGET, &active, async {
        let session = Session::new(service, delay)?;
        match session.metadata("/latest", &active).await? {
            Some(bytes) => latest(&bytes),
            None => confirm_empty(
                &session
                    .metadata("?per_page=1", &active)
                    .await?
                    .ok_or(Failure::Unavailable)?,
            ),
        }
    })
}

pub(super) fn drive<T>(
    budget: Duration,
    active: &impl Fn() -> bool,
    work: impl Future<Output = Result<T, Failure>>,
) -> Result<T, Failure> {
    if !active() {
        return Err(Failure::Cancelled);
    }
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Network)?;
    let result = runtime.block_on(async {
        let mut pending = pin!(timeout(budget, work));
        loop {
            if !active() {
                return Err(Failure::Cancelled);
            }
            if let Ok(answer) = timeout(Duration::from_millis(50), &mut pending).await {
                return answer.unwrap_or(Err(Failure::Timeout));
            }
        }
    });
    runtime.shutdown_background();
    if active() {
        result
    } else {
        Err(Failure::Cancelled)
    }
}

pub(super) struct Session<'a> {
    client: Client,
    base: String,
    delay: &'a Limit,
    #[cfg(test)]
    service: Service,
}

impl<'a> Session<'a> {
    pub fn new(service: Service, delay: &'a Limit) -> Result<Self, Failure> {
        let base = service.base()?;
        let client = Client::builder()
            .no_proxy()
            .https_only(matches!(service, Service::GitHub))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(15))
            .user_agent("Neko-Status-Desktop-Rust")
            .build()
            .map_err(|_| Failure::Network)?;
        Ok(Self {
            client,
            base,
            delay,
            #[cfg(test)]
            service,
        })
    }

    async fn request(
        &self,
        path: &str,
        accept: &'static str,
        active: &impl Fn() -> bool,
    ) -> Result<Response, Failure> {
        if !active() {
            return Err(Failure::Cancelled);
        }
        if self.delay.remaining() > 0 {
            return Err(Failure::Limited);
        }
        let url = format!("{}{path}", self.base);
        let response = self
            .client
            .get(&url)
            .header(ACCEPT, accept)
            .header("X-GitHub-Api-Version", "2026-03-10")
            .header(CACHE_CONTROL, "no-cache")
            .send()
            .await
            .map_err(network)?;
        if response.url().as_str() != url {
            return Err(Failure::Invalid);
        }
        self.delay.record(response.status(), response.headers());
        match response.status() {
            StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(Failure::Limited),
            _ => Ok(response),
        }
    }

    pub async fn metadata(
        &self,
        path: &'static str,
        active: &impl Fn() -> bool,
    ) -> Result<Option<Vec<u8>>, Failure> {
        let response = self
            .request(path, "application/vnd.github+json", active)
            .await?;
        match response.status() {
            StatusCode::OK => read_json(response).await.map(Some),
            StatusCode::NOT_FOUND => Ok(None),
            _ => Err(Failure::Unavailable),
        }
    }

    pub async fn asset(
        &self,
        id: u64,
        size: u64,
        active: &impl Fn() -> bool,
    ) -> Result<Response, Failure> {
        let mut response = self
            .request(&format!("/assets/{id}"), "application/octet-stream", active)
            .await?;
        if response.status() == StatusCode::FOUND {
            let mut targets = response.headers().get_all(LOCATION).iter();
            let target = targets
                .next()
                .and_then(|t| t.to_str().ok())
                .ok_or(Failure::Invalid)?;
            if targets.next().is_some() {
                return Err(Failure::Invalid);
            }
            let url = delivery(target)?;
            #[cfg(test)]
            let url = match self.service {
                Service::GitHub => return Err(Failure::Unavailable),
                // Even a syntactically valid CDN URL never leaves a test process.
                Service::Fixture(port) => {
                    reqwest::Url::parse(&format!("http://127.0.0.1:{port}{}", url.path())).unwrap()
                }
            };
            if !active() {
                return Err(Failure::Cancelled);
            }
            // One unauthenticated redirect. No cookies, referrer, or API headers.
            response = self.client.get(url).send().await.map_err(network)?;
            // A delivery host can rate-limit independently from the API.
            // A plain 403 here can also mean an expired download address.
            if response.status() == StatusCode::TOO_MANY_REQUESTS
                || (response.status().is_server_error() || response.status().is_client_error())
                    && response.headers().contains_key(RETRY_AFTER)
            {
                self.delay.record(response.status(), response.headers());
                if self.delay.remaining() > 0 {
                    return Err(Failure::Limited);
                }
            }
        }
        match response.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Err(Failure::Changed),
            _ => return Err(Failure::Unavailable),
        }
        let headers = response.headers();
        if headers.contains_key(CONTENT_RANGE)
            || headers.contains_key(CONTENT_ENCODING)
            || response.content_length().is_some_and(|len| len != size)
        {
            return Err(Failure::Integrity);
        }
        Ok(response)
    }
}

// Only this public repository's GitHub release-asset namespace. Reject
// user-info, ports, indirect URLs, extra segments, fragments and other hosts.
fn delivery(raw: &str) -> Result<reqwest::Url, Failure> {
    const ROOT: &str =
        "https://release-assets.githubusercontent.com/github-production-release-asset/1511300343/";
    let (key, query) = raw
        .strip_prefix(ROOT)
        .and_then(|s| s.split_once('?'))
        .ok_or(Failure::Invalid)?;
    let id = uuid::Uuid::parse_str(key).map_err(|_| Failure::Invalid)?;
    if id.is_nil()
        || key != id.hyphenated().to_string()
        || query.is_empty()
        || query.len() > 8192
        || raw.contains('#')
    {
        return Err(Failure::Invalid);
    }
    let url = reqwest::Url::parse(raw).map_err(|_| Failure::Invalid)?;
    (url.as_str() == raw).then_some(url).ok_or(Failure::Invalid)
}

pub(super) fn network(error: reqwest::Error) -> Failure {
    if error.is_timeout() {
        Failure::Timeout
    } else {
        Failure::Network
    }
}

async fn read_json(mut response: Response) -> Result<Vec<u8>, Failure> {
    let types = response.headers().get_all(CONTENT_TYPE);
    let json = types
        .iter()
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| {
            v.trim().eq_ignore_ascii_case("application/json")
                || v.trim().eq_ignore_ascii_case("application/vnd.github+json")
        });
    if !json
        || types.iter().count() != 1
        || response
            .content_length()
            .is_some_and(|n| n > MAX_JSON as u64)
    {
        return Err(Failure::Invalid);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if chunk.len() > MAX_JSON - body.len() {
            return Err(Failure::Invalid);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
