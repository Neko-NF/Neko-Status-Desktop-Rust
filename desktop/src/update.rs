//! Stable release metadata only. Never pass a URL, asset, release notes or
//! implied installation authority from the public response to the desktop.
mod transport;

use serde::Deserialize;
use std::cmp::Ordering;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const API: &str = "https://api.github.com/repos/Neko-NF/Neko-Status-Desktop-Rust/releases";
const WEB: &str = "https://github.com/Neko-NF/Neko-Status-Desktop-Rust/releases";
const BUNDLE: &str = "Neko-Status-Desktop-Rust-windows-x64.zip";
const SUMS: &str = "SHA256SUMS.txt";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, PartialEq, Eq)]
pub enum Version {
    NoStable,
    Newer(String),
    Current,
    Earlier(String),
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Failure {
    Cancelled,
    Session,
    Network,
    Timeout,
    Unavailable,
    Limited,
    Invalid,
}

pub type Outcome = Result<Version, Failure>;
pub use transport::{check, remaining};

#[derive(Deserialize)]
struct Release<'a> {
    url: &'a str,
    id: u64,
    tag_name: &'a str,
    target_commitish: &'a str,
    draft: bool,
    prerelease: bool,
    published_at: &'a str,
    assets: Vec<Asset<'a>>,
}

#[derive(Deserialize)]
struct Asset<'a> {
    id: u64,
    state: &'a str,
    name: &'a str,
    size: u64,
    browser_download_url: &'a str,
}

fn number(value: &str) -> Option<u64> {
    if value.starts_with('0') && value != "0" || !value.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn parts(value: &str) -> Option<[u64; 3]> {
    let mut input = value.split('.');
    let result = [
        number(input.next()?)?,
        number(input.next()?)?,
        number(input.next()?)?,
    ];
    input.next().is_none().then_some(result)
}

impl Release<'_> {
    fn valid(&self) -> bool {
        !self.draft
            && self.id > 0
            && self.url == format!("{API}/{}", self.id)
            && self.target_commitish.len() == 40
            && self.target_commitish.bytes().all(|b| b.is_ascii_hexdigit())
            && OffsetDateTime::parse(self.published_at, &Rfc3339).is_ok()
    }

    fn asset(&self, name: &str) -> Option<u64> {
        let item = self.assets.iter().find(|a| a.name == name)?;
        (item.id > 0
            && item.state == "uploaded"
            && item.size > 0
            && item.browser_download_url == format!("{WEB}/download/{}/{name}", self.tag_name))
        .then_some(item.id)
    }

    // The candidate has three internal files. The public release has two
    // assets (.github/neko/publish.py). Their presence is not a signature.
    fn compare(&self, local: &str) -> Outcome {
        let version = self
            .tag_name
            .strip_prefix('v')
            .and_then(parts)
            .ok_or(Failure::Invalid)?;
        if !self.valid()
            || self.prerelease
            || self.assets.len() != 2
            || self.asset(BUNDLE).ok_or(Failure::Invalid)?
                == self.asset(SUMS).ok_or(Failure::Invalid)?
        {
            return Err(Failure::Invalid);
        }
        let (base, preview) = local
            .split_once('-')
            .map_or((local, false), |(core, _)| (core, true));
        match version.cmp(&parts(base).ok_or(Failure::Invalid)?) {
            Ordering::Less => Ok(Version::Earlier(self.tag_name.to_owned())),
            Ordering::Equal if !preview => Ok(Version::Current),
            _ => Ok(Version::Newer(self.tag_name.to_owned())),
        }
    }
}

fn latest(bytes: &[u8]) -> Outcome {
    serde_json::from_slice::<Release>(bytes)
        .map_err(|_| Failure::Invalid)?
        .compare(CURRENT)
}

// A 404 from /latest also occurs when the repository cannot be read.
fn confirm_empty(bytes: &[u8]) -> Outcome {
    let releases: Vec<Release> = serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
    match &releases[..] {
        [] => Ok(Version::NoStable),
        [preview] if preview.valid() && preview.prerelease => Ok(Version::NoStable),
        _ => Err(Failure::Invalid),
    }
}
