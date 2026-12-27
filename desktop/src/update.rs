//! The update view receives only an offer with a bounded version and file size.
//! A matched release and checksums identify published bytes, not a signed app.
mod archive;
mod download;
mod storage;
mod transport;

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const API: &str = "https://api.github.com/repos/Neko-NF/Neko-Status-Desktop-Rust/releases";
pub(crate) const WEB: &str = "https://github.com/Neko-NF/Neko-Status-Desktop-Rust/releases";
const BUNDLE: &str = "Neko-Status-Desktop-Rust-windows-x64.zip";
const SUMS: &str = "SHA256SUMS.txt";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, PartialEq, Eq)]
pub enum Version {
    NoStable,
    Archive(Option<Offer>),
    Newer(Offer),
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
    Integrity,
    Changed,
    Exists,
    Storage,
}

pub type Outcome = Result<Version, Failure>;

pub(crate) struct Signature {
    pub(crate) message: &'static str,
    pub(crate) warning: bool,
}

pub(crate) fn signature(live: impl Fn() -> bool) -> Result<Signature, Failure> {
    #[cfg(windows)]
    {
        storage::signature(live)
    }
    #[cfg(not(windows))]
    {
        let _ = live;
        Err(Failure::Unavailable)
    }
}
pub use download::{Progress, download};

pub(crate) fn locate(offer: &Offer, valid: impl Fn() -> bool) -> Result<(), Failure> {
    #[cfg(windows)]
    {
        use std::sync::atomic::{AtomicBool, Ordering};
        static OPENING: AtomicBool = AtomicBool::new(false);
        if OPENING.swap(true, Ordering::AcqRel) {
            return Err(Failure::Unavailable);
        }
        struct Busy;
        impl Drop for Busy {
            fn drop(&mut self) {
                OPENING.store(false, Ordering::Release);
            }
        }
        let _busy = Busy;
        let start = std::time::Instant::now();
        storage::reveal(offer, || {
            if !valid() {
                Err(Failure::Cancelled)
            } else if start.elapsed() > std::time::Duration::from_secs(30) {
                Err(Failure::Timeout)
            } else {
                Ok(())
            }
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (offer, valid);
        Err(Failure::Unavailable)
    }
}

pub use archive::{Archive, find_archive};
pub use transport::{check, remaining};

const MAX_SIZE: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    archive: Option<Archive>,
    tag: String,
    release: u64,
    commit: String,
    bundle: u64,
    size: u64,
    sums: u64,
    digest: String,
}

impl Offer {
    pub fn version(&self) -> &str {
        &self.tag
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn filename(&self) -> String {
        format!("Neko-Status-Desktop-Rust-{}-x64.zip", self.tag)
    }

    fn manifest(&self) -> String {
        format!("{}  {BUNDLE}\n", self.digest)
    }
}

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
    digest: Option<&'a str>,
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    const LOWER: &[u8; 16] = b"0123456789abcdef";
    let mut value = String::with_capacity(64);
    for &b in digest.as_ref() {
        value.push(LOWER[usize::from(b >> 4)] as char);
        value.push(LOWER[usize::from(b & 15)] as char);
    }
    value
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

    fn asset(&self, name: &str) -> Option<&Asset<'_>> {
        let item = self.assets.iter().find(|a| a.name == name)?;
        (item.id > 0
            && item.state == "uploaded"
            && item.size > 0
            && item.browser_download_url == format!("{WEB}/download/{}/{name}", self.tag_name))
        .then_some(item)
    }

    fn offer(&self, bundle: &Asset<'_>, sums: &Asset<'_>) -> Result<Offer, Failure> {
        let digest = bundle
            .digest
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|d| {
                d.len() == 64
                    && d.bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            .ok_or(Failure::Invalid)?;
        let offer = Offer {
            archive: None,
            tag: self.tag_name.to_owned(),
            release: self.id,
            commit: self.target_commitish.to_owned(),
            bundle: bundle.id,
            size: bundle.size,
            sums: sums.id,
            digest: digest.to_owned(),
        };
        // publish.py writes one ASCII line for the portable ZIP. Both GitHub
        // asset digests must already agree with that contract before we offer it.
        let line = offer.manifest();
        let expected = format!("sha256:{}", hex(Sha256::digest(line.as_bytes())));
        if bundle.size > MAX_SIZE
            || sums.size != line.len() as u64
            || sums.digest != Some(expected.as_str())
        {
            return Err(Failure::Invalid);
        }
        Ok(offer)
    }

    // The candidate has three internal files. The public release has two
    // assets (.github/neko/publish.py). Their presence is not a signature.
    fn assets(&self) -> Result<(&Asset<'_>, &Asset<'_>), Failure> {
        let bundle = self.asset(BUNDLE).ok_or(Failure::Invalid)?;
        let sums = self.asset(SUMS).ok_or(Failure::Invalid)?;
        if !self.valid() || self.prerelease || self.assets.len() != 2 || bundle.id == sums.id {
            return Err(Failure::Invalid);
        }
        Ok((bundle, sums))
    }

    fn compare(&self, local: &str) -> Outcome {
        let version = self
            .tag_name
            .strip_prefix('v')
            .and_then(parts)
            .ok_or(Failure::Invalid)?;
        let (bundle, sums) = self.assets()?;
        let (base, preview) = local
            .split_once('-')
            .map_or((local, false), |(core, _)| (core, true));
        match version.cmp(&parts(base).ok_or(Failure::Invalid)?) {
            Ordering::Less => Ok(Version::Earlier(self.tag_name.to_owned())),
            Ordering::Equal if !preview => Ok(Version::Current),
            _ => self.offer(bundle, sums).map(Version::Newer),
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
