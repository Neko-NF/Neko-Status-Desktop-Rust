use sha2::{Digest, Sha256};
use std::io::{self, Read};
use uuid::Uuid;

// The six GPUI candidate members are the only installable inputs.
pub const FILES: [(&str, &str, &str); 6] = [
    ("NekoExe", "NEKO.EXE", "neko-desktop.exe"),
    ("UserGuide", "README.MD", "README.md"),
    ("Notices", "THIRDPAR.TXT", "THIRD-PARTY.txt"),
    ("Pulso", "PULSO.TXT", "PulsoIcon-LICENSE.txt"),
    ("Notes", "NOTES.MD", "NOTES.md"),
    ("Distribution", "DISTRIB.TXT", "DISTRIBUTION.txt"),
];

pub fn id(seed: &str) -> Uuid {
    let bytes = Sha256::digest(seed.as_bytes());
    let mut id = [0u8; 16];
    id.copy_from_slice(&bytes[..16]);
    id[6] = (id[6] & 15) | 0x80;
    id[8] = (id[8] & 63) | 0x80;
    Uuid::from_bytes(id)
}
pub fn guid(seed: &str) -> String {
    id(seed).braced().to_string().to_uppercase()
}

// Installer may service a repeated ProductCode from its cached database.
// Changing the payload, MSI recipe or embedded DLL must trip the
// same-version rejection instead of silently running a cached repair.
pub fn product_code(tag: &str, payload: &str, recipe: &str, guard: &str) -> String {
    guid(&format!("{UPGRADE}:{tag}:{payload}:{recipe}:{guard}"))
}

pub const APP: &str = "Neko Desktop Dev";
pub const UPGRADE: &str = "{B4DB98B8-4FF3-46B8-BDB7-8A0D28753455}";
pub const LIMIT: u64 = 256 * 1024 * 1024 - 1;

pub fn shortcut(tag: &str) -> String {
    format!("{APP} {tag}")
}

pub const ROOT_KEY: &str = r"Software\Neko-NF\NekoDesktopDev";
pub fn key_path(tag: &str) -> String {
    format!(r"{ROOT_KEY}\{tag}")
}

// Windows Installer ignores a fourth component. Allocate one byte each
// to the patch and development sequence. Stable releases need another
// UpgradeCode and a signed, independently reviewed packaging policy.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u8, u8, u16);
impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}
pub fn version(tag: &str) -> Option<Version> {
    fn number(s: &str) -> Option<u8> {
        let n = s.parse::<u8>().ok()?;
        (s == n.to_string()).then_some(n)
    }
    let (semver, build) = tag.strip_prefix('v')?.split_once("-dev.")?;
    let mut fields = semver.split('.');
    let major = number(fields.next()?)?;
    let minor = number(fields.next()?)?;
    let patch = number(fields.next()?)?;
    let build = number(build)?;
    let last = u16::from_be_bytes([patch, build]);
    (fields.next().is_none() && build > 0).then_some(Version(major, minor, last))
}

pub fn hex(hash: &[u8]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn digest(mut source: impl Read) -> io::Result<[u8; 32]> {
    let mut state = Sha256::new();
    let mut bytes = [0u8; 32768];
    let mut total = 0;
    loop {
        let n = source.read(&mut bytes)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > LIMIT {
            return Err(io::Error::other("source too large"));
        }
        state.update(&bytes[..n]);
    }
    if total == 0 {
        return Err(io::Error::other("empty payload member"));
    }
    Ok(state.finalize().into())
}

pub fn fingerprint(parts: &[[u8; 32]]) -> io::Result<String> {
    if parts.len() != FILES.len() {
        return Err(io::Error::other("wrong number of payload members"));
    }
    let mut h = Sha256::new();
    h.update(b"Neko-Installer-Inventory\x01");
    for ((_, _, name), hash) in FILES.iter().zip(parts) {
        h.update(name.as_bytes());
        h.update([0]);
        h.update(hash);
    }
    let bytes = h.finalize();
    Ok(hex(&bytes))
}
