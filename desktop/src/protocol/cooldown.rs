use super::Error;
use sha2::{Digest, Sha256};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

// The window and the address field are disposable. Keep only anonymous
// Retry-After deadlines across edits, method changes and tray reopenings.
struct Delay {
    site: [u8; 32],
    until: Instant,
    reason: Error,
}

pub(crate) struct Cooldown(Mutex<Vec<Delay>>);

impl Cooldown {
    pub const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub(super) fn limited(&self, origin: &str) -> Option<Error> {
        let now = Instant::now();
        let (until, reason) = self.update(origin, None, now)?;
        let remaining = until.saturating_duration_since(now).as_secs_f64().ceil() as u64;
        Some(if matches!(reason, Error::Limited(_)) {
            Error::Limited(remaining)
        } else {
            Error::Unavailable(remaining)
        })
    }

    pub fn seconds(&self, origin: &str) -> u64 {
        match self.limited(origin) {
            Some(Error::Limited(s) | Error::Unavailable(s)) => s,
            _ => 0,
        }
    }

    pub fn run<T>(
        &self,
        origin: &str,
        request: impl FnOnce() -> Result<T, Error>,
    ) -> Result<T, Error> {
        if let Some(blocked) = self.limited(origin) {
            return Err(blocked);
        }
        let result = request();
        if let Err(error) = &result {
            self.update(origin, Some(*error), Instant::now());
        }
        result
    }

    pub fn update(
        &self,
        origin: &str,
        response: Option<Error>,
        now: Instant,
    ) -> Option<(Instant, Error)> {
        let site: [u8; 32] = Sha256::digest(origin.as_bytes()).into();
        let mut delays = self.0.lock().unwrap_or_else(|e| e.into_inner());
        delays.retain(|d| d.until > now);
        if let Some(reason @ (Error::Limited(s) | Error::Unavailable(s))) = response
            && s > 0
        {
            let until = now + Duration::from_secs(s.min(86_400));
            if let Some(entry) = delays.iter_mut().find(|d| d.site == site) {
                if entry.until < until {
                    *entry = Delay {
                        site,
                        until,
                        reason,
                    };
                }
            } else {
                delays.push(Delay {
                    site,
                    until,
                    reason,
                });
            }
        }
        delays
            .iter()
            .find(|d| d.site == site)
            .map(|d| (d.until, d.reason))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_after_outlives_the_request_and_is_scoped_to_one_service() {
        let throttle = Cooldown::new();
        let url = "https://register.example";
        assert_eq!(
            throttle.run::<()>(url, || Err(Error::Limited(70))),
            Err(Error::Limited(70))
        );
        assert!(throttle.seconds(url) > 0);
        assert_eq!(throttle.seconds("https://different.example"), 0);
        assert!(matches!(
            throttle.run::<()>(url, || panic!("early resubmission")),
            Err(Error::Limited(_))
        ));
    }
}
