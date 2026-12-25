use super::{API, Failure, Outcome, confirm_empty, latest};
use reqwest::{
    Client, Response, StatusCode,
    header::{ACCEPT, CACHE_CONTROL, CONTENT_TYPE, HeaderMap, RETRY_AFTER},
};
use std::{
    pin::pin,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{runtime::Builder, time::timeout};

const BUDGET: Duration = Duration::from_secs(10);
const MAX_JSON: usize = 512 * 1024;
static LIMIT: Limit = Limit(Mutex::new(None));

#[derive(Default)]
struct Limit(Mutex<Option<Instant>>);

impl Limit {
    fn remaining(&self) -> u64 {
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

enum Service {
    GitHub,
    #[cfg(test)]
    Fixture(u16),
}

impl Service {
    fn base(&self) -> Result<String, Failure> {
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
    let base = service.base()?;
    if !active() {
        return Err(Failure::Cancelled);
    }
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Network)?;
    let result = runtime.block_on(async {
        let query = async {
            let client = Client::builder()
                .no_proxy()
                .https_only(matches!(service, Service::GitHub))
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .connect_timeout(Duration::from_secs(5))
                .timeout(BUDGET)
                .user_agent("Neko-Status-Desktop-Rust")
                .build()
                .map_err(|_| Failure::Network)?;
            let get = |suffix: &'static str| {
                let url = format!("{base}{suffix}");
                let client = &client;
                let active = &active;
                async move {
                    if !active() {
                        return Err(Failure::Cancelled);
                    }
                    if delay.remaining() > 0 {
                        return Err(Failure::Limited);
                    }
                    let response = client
                        .get(&url)
                        .header(ACCEPT, "application/vnd.github+json")
                        .header("X-GitHub-Api-Version", "2026-03-10")
                        .header(CACHE_CONTROL, "no-cache")
                        .send()
                        .await
                        .map_err(network)?;
                    if response.url().as_str() != url {
                        return Err(Failure::Invalid);
                    }
                    delay.record(response.status(), response.headers());
                    match response.status() {
                        StatusCode::OK => read_json(response).await.map(Some),
                        StatusCode::NOT_FOUND => Ok(None),
                        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
                            Err(Failure::Limited)
                        }
                        _ => Err(Failure::Unavailable),
                    }
                }
            };
            match get("/latest").await? {
                Some(bytes) => latest(&bytes),
                None => confirm_empty(&get("?per_page=1").await?.ok_or(Failure::Unavailable)?),
            }
        };
        let mut pending = pin!(timeout(BUDGET, query));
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

fn network(error: reqwest::Error) -> Failure {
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
