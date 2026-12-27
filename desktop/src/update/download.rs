use super::{
    Failure, Offer, Version, archive, latest,
    storage::{Staged, downloads},
    transport::{LIMIT, Limit, Service, Session, drive, network},
};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, Write},
    path::Path,
    sync::atomic::{AtomicU8, AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime},
};

const BUDGET: Duration = Duration::from_secs(240);
const ACTIVE: u8 = 0;
const CANCELLED: u8 = 1;
const SAVING: u8 = 2;

#[derive(Default)]
pub struct Progress {
    phase: AtomicU8,
    received: AtomicU64,
}

impl Progress {
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Acquire)
    }

    pub fn saving(&self) -> bool {
        self.phase.load(Ordering::Acquire) == SAVING
    }

    // Once the worker won the final rename, the UI must await the outcome.
    // It can no longer promise cancellation or absence of a saved file.
    pub fn cancel(&self) -> bool {
        self.phase
            .compare_exchange(ACTIVE, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn active(&self) -> bool {
        self.phase.load(Ordering::Acquire) == ACTIVE
    }

    fn save(&self) -> Result<(), Failure> {
        self.phase
            .compare_exchange(ACTIVE, SAVING, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| ())
            .map_err(|_| Failure::Cancelled)
    }
}

pub fn download(
    offer: &Offer,
    progress: &Progress,
    current: impl Fn() -> bool,
) -> Result<(), Failure> {
    if !current() || !progress.active() {
        return Err(Failure::Cancelled);
    }
    Service::GitHub.base()?;
    let directory = downloads()?;
    run(
        Service::GitHub,
        &LIMIT,
        &directory,
        offer,
        progress,
        current,
    )
}

pub(super) fn run(
    source: Service,
    limit: &Limit,
    directory: &Path,
    offer: &Offer,
    progress: &Progress,
    current: impl Fn() -> bool,
) -> Result<(), Failure> {
    let since = Instant::now();
    let wall = SystemTime::now();
    let active = || progress.active() && current();
    let valid = || {
        if !active() {
            Err(Failure::Cancelled)
        } else if since.elapsed() >= BUDGET || !wall.elapsed().is_ok_and(|d| d < BUDGET) {
            Err(Failure::Timeout)
        } else {
            Ok(())
        }
    };
    valid()?;
    if limit.remaining() > 0 {
        return Err(Failure::Limited);
    }
    let mut stage = Staged::create(directory, &offer.filename())?;
    drive(BUDGET, &active, async {
        let session = Session::new(source, limit)?;
        valid()?;
        let line = offer.manifest();
        let mut checksum = session
            .asset(offer.sums, line.len() as u64, &active)
            .await?;
        let mut expected = line.as_bytes();
        while let Some(chunk) = checksum.chunk().await.map_err(network)? {
            expected = expected
                .strip_prefix(chunk.as_ref())
                .ok_or(Failure::Integrity)?;
        }
        if !expected.is_empty() {
            return Err(Failure::Integrity);
        }
        valid()?;
        let mut body = session.asset(offer.bundle, offer.size, &active).await?;
        let mut total = 0u64;
        while let Some(chunk) = body.chunk().await.map_err(network)? {
            if !progress.active() {
                return Err(Failure::Cancelled);
            }
            if chunk.len() as u64 > offer.size - total {
                return Err(Failure::Integrity);
            }
            stage.file.write_all(&chunk).map_err(|_| Failure::Storage)?;
            total += chunk.len() as u64;
            progress.received.store(total, Ordering::Release);
        }
        if total != offer.size {
            return Err(Failure::Integrity);
        }
        valid()?;
        // This is the same open file that the OS will rename. Re-read it,
        // never an independently opened path or a self-reported checksum.
        verify(&mut stage.file, offer, valid)?;
        valid()?;
        let metadata = session
            .metadata(
                if offer.archive.is_some() {
                    archive::RECENT
                } else {
                    "/latest"
                },
                &active,
            )
            .await?
            .ok_or(Failure::Changed)?;
        let fresh = match offer.archive {
            Some(kind) => kind.select(&metadata),
            None => latest(&metadata),
        };
        if !matches!(fresh, Ok(Version::Newer(item) | Version::Archive(Some(item))) if item == *offer)
        {
            return Err(Failure::Changed);
        }
        Ok(())
    })?;
    valid()?;
    progress.save()?;
    stage.publish()
}

fn verify(
    file: &mut std::fs::File,
    offer: &Offer,
    valid: impl Fn() -> Result<(), Failure>,
) -> Result<(), Failure> {
    file.sync_all()
        .and_then(|_| file.rewind())
        .map_err(|_| Failure::Storage)?;
    verify_contents(file, offer, valid)
}

pub(super) fn verify_contents(
    file: &mut std::fs::File,
    offer: &Offer,
    valid: impl Fn() -> Result<(), Failure>,
) -> Result<(), Failure> {
    if file.metadata().map_err(|_| Failure::Storage)?.len() != offer.size {
        return Err(Failure::Integrity);
    }
    let mut digest = Sha256::new();
    let mut block = [0; 64 * 1024];
    let mut left = offer.size;
    while left != 0 {
        valid()?;
        let amount = left.min(block.len() as u64) as usize;
        file.read_exact(&mut block[..amount])
            .map_err(|_| Failure::Storage)?;
        if left == offer.size && !block[..amount].starts_with(b"PK\x03\x04") {
            return Err(Failure::Integrity);
        }
        digest.update(&block[..amount]);
        left -= amount as u64;
    }
    if super::hex(digest.finalize()) == offer.digest {
        Ok(())
    } else {
        Err(Failure::Integrity)
    }
}
