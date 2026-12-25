//! Explicitly saved origins are address suggestions only. Do not load them
//! into a session, a profile backup, startup approval or a credential.
use super::{Blob, Slot, Version, origin};
use sha2::{Digest, Sha256};
#[cfg(test)]
mod tests;

const HEADER: &[u8] = b"NekoStatusDesktopRust/Servers\x01";
pub const LIMIT: usize = 8;

pub struct Book {
    slot: Box<dyn Slot>,
    version: Option<Version>,
    // A corrupt but identifiable record can only be explicitly removed.
    sites: Option<Vec<String>>,
}

pub enum Change {
    Save(Option<usize>, String),
    Remove(usize),
    ClearDamaged,
}

#[derive(PartialEq, Eq, Debug)]
pub enum Problem {
    Invalid,
    Duplicate,
    Same,
    Full,
    Changed,
    Unavailable,
    Interrupted,
    Busy,
    Expired,
    Unconfirmed,
}

fn valid(sites: &[String]) -> bool {
    sites.len() <= LIMIT
        && sites
            .iter()
            .enumerate()
            .all(|(i, site)| origin(site).as_deref() == Some(site) && !sites[..i].contains(site))
}

fn encode(sites: &[String]) -> Blob {
    // Even deleting and recreating the same list within one OS timestamp
    // must invalidate an editor opened against the previous list.
    let mut data = Blob::new(Vec::with_capacity(HEADER.len() + 16 + LIMIT * 256 + 32));
    data.extend_from_slice(HEADER);
    data.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    for site in sites {
        data.push(0);
        data.extend_from_slice(site.as_bytes());
    }
    let digest = Sha256::digest(&*data);
    data.extend_from_slice(&digest);
    data
}

fn decode(bytes: &[u8]) -> Option<Vec<String>> {
    if bytes.len() > 2560 {
        return None;
    }
    let (body, digest) = bytes.split_at(bytes.len().checked_sub(32)?);
    if &Sha256::digest(body)[..] != digest {
        return None;
    }
    let (_, list) = body.strip_prefix(HEADER)?.split_first_chunk::<16>()?;
    let sites = std::str::from_utf8(list.strip_prefix(&[0])?)
        .ok()?
        .split('\0')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    valid(&sites).then_some(sites)
}

impl Book {
    pub fn open() -> Result<Self, Problem> {
        #[cfg(windows)]
        let slot = super::win::Target::new("Neko-NF/NekoStatusDesktopRust/servers-v1");
        #[cfg(not(windows))]
        let slot = super::Unavailable;
        Self::load(slot)
    }

    fn load(slot: impl Slot + 'static) -> Result<Self, Problem> {
        let (version, sites) = match slot.versioned().map_err(|_| Problem::Unavailable)? {
            None => (None, Some(Vec::new())),
            Some((data, time)) => (Some(Version::read(&data, time)), decode(&data)),
        };
        Ok(Self {
            slot: Box::new(slot),
            version,
            sites,
        })
    }

    pub fn sites(&self) -> Option<&[String]> {
        self.sites.as_deref()
    }

    fn recheck(&self) -> Result<(), Problem> {
        let current = self
            .slot
            .versioned()
            .map_err(|_| Problem::Unavailable)?
            .map(|(data, time)| Version::read(&data, time));
        (self.version == current)
            .then_some(())
            .ok_or(Problem::Changed)
    }

    pub fn choose(&self, index: usize) -> Result<String, Problem> {
        self.recheck()?;
        self.sites()
            .and_then(|sites| sites.get(index))
            .cloned()
            .ok_or(Problem::Changed)
    }

    pub fn preview(&self, change: &Change) -> Result<Vec<String>, Problem> {
        use Problem::*;
        let Some(mut sites) = self.sites.clone() else {
            return match change {
                Change::ClearDamaged => Ok(Vec::new()),
                _ => Err(Changed),
            };
        };
        match change {
            Change::Save(index, site) => {
                if origin(site).as_deref() != Some(site) {
                    return Err(Invalid);
                }
                if let Some(i) = index {
                    if sites.get(*i) == Some(site) {
                        return Err(Same);
                    }
                    *sites.get_mut(*i).ok_or(Changed)? = site.clone();
                } else if sites.len() >= LIMIT {
                    return Err(Full);
                } else {
                    sites.push(site.clone());
                }
            }
            Change::Remove(i) if *i < sites.len() => {
                sites.remove(*i);
            }
            _ => return Err(Changed),
        }
        if valid(&sites) {
            Ok(sites)
        } else {
            Err(Duplicate)
        }
    }

    // WinCred replaces an entire named value, with no compare-and-swap.
    // Neko writers share the per-user gate. Never overwrite a later edit
    // in an attempt to roll back a failed readback.
    pub fn apply(&mut self, change: &Change, valid: impl Fn() -> bool) -> Result<(), Problem> {
        let sites = self.preview(change)?;
        let mut next = (!sites.is_empty()).then(|| encode(&sites));
        #[cfg(all(windows, not(test)))]
        let _guard = super::gate::acquire("Servers").map_err(|_| Problem::Unavailable)?;
        self.recheck()?;
        if !valid() {
            return Err(Problem::Interrupted);
        }
        match next.as_mut() {
            Some(data) => self.slot.write(data),
            None => self.slot.delete_existing(),
        }
        .map_err(|_| Problem::Unconfirmed)?;
        let read = self.slot.versioned().map_err(|_| Problem::Unconfirmed)?;
        self.version = match (read, next) {
            (Some((data, time)), Some(expected)) if data == expected => {
                Some(Version::read(&data, time))
            }
            (None, None) => None,
            _ => return Err(Problem::Unconfirmed),
        };
        self.sites = Some(sites);
        Ok(())
    }
}
