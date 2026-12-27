use super::{
    CURRENT, Failure, Outcome, Release, Version, parts,
    transport::{self, LIMIT, Service, Session},
};

// The query is identical for every installation. Choose locally, never
// transmit the installed build or a guessed version as part of the search.
pub(super) const RECENT: &str = "?per_page=10";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Archive {
    Current,
    Previous,
}

impl Archive {
    pub(super) fn select(self, bytes: &[u8]) -> Outcome {
        let local = parts(CURRENT.split_once('-').map_or(CURRENT, |(base, _)| base))
            .ok_or(Failure::Invalid)?;
        if self == Self::Current && parts(CURRENT).is_none() {
            return Err(Failure::Unavailable);
        }
        let releases: Vec<Release<'_>> =
            serde_json::from_slice(bytes).map_err(|_| Failure::Invalid)?;
        if releases.len() > 10 {
            return Err(Failure::Invalid);
        }
        let mut selected = None;
        let mut seen = std::collections::HashSet::new();
        for release in releases
            .iter()
            .filter(|record| !record.draft && !record.prerelease)
        {
            let version = release
                .tag_name
                .strip_prefix('v')
                .and_then(parts)
                .ok_or(Failure::Invalid)?;
            if !seen.insert(version) {
                return Err(Failure::Invalid);
            }
            let wanted = match self {
                Self::Current => version == local,
                Self::Previous => version < local,
            };
            if wanted && selected.is_none_or(|(best, _)| version > best) {
                selected = Some((version, release));
            }
        }
        let Some((_, release)) = selected else {
            return Ok(Version::Archive(None));
        };
        let (bundle, sums) = release.assets()?;
        let mut offer = release.offer(bundle, sums)?;
        offer.archive = Some(self);
        Ok(Version::Archive(Some(offer)))
    }
}

pub fn find_archive(kind: Archive, active: impl Fn() -> bool) -> Outcome {
    transport::drive(transport::BUDGET, &active, async {
        let session = Session::new(Service::GitHub, &LIMIT)?;
        let bytes = session
            .metadata(RECENT, &active)
            .await?
            .ok_or(Failure::Unavailable)?;
        kind.select(&bytes)
    })
}
