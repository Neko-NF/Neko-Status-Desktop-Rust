use super::*;
use crate::update::{Offer, Progress, download};
use std::{fs, path::PathBuf, sync::Arc};

const SUM_PATH: &str = "/assets/2";
const BUNDLE_PATH: &str = "/assets/1";
const OBJECT: &str =
    "/github-production-release-asset/1511300343/274e9cf2-facc-4b96-83d9-65bce29ed327";
const CDN: &str = "https://release-assets.githubusercontent.com";
const CONTENT: &str = "PK\x03\x04synthetic-update";

struct Folder(PathBuf);
impl Folder {
    fn new() -> Self {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn offered() -> (Offer, Value) {
    let mut data = metadata("v8.10.2");
    let line = format!(
        "{}  {BUNDLE}\n",
        crate::update::hex(Sha256::digest(CONTENT))
    );
    for (asset, body) in data["assets"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .zip([CONTENT, line.as_str()])
    {
        asset["digest"] = json!(format!(
            "sha256:{}",
            crate::update::hex(Sha256::digest(body))
        ));
        asset["size"] = json!(body.len());
    }
    match latest(data.to_string().as_bytes()).unwrap() {
        Version::Newer(offer) => (offer, data),
        _ => panic!("no update"),
    }
}

fn attempt(
    offer: &Offer,
    folder: &Folder,
    server: &Fixture,
    progress: &Arc<Progress>,
) -> thread::JoinHandle<Result<(), Failure>> {
    let root = folder.0.clone();
    let offer = offer.clone();
    let signal = progress.clone();
    let source = fixture(server);
    thread::spawn(move || download::run(source, &Limit::default(), &root, &offer, &signal, || true))
}

#[test]
fn test_builds_cannot_start_a_real_download() {
    let (offer, _) = offered();
    assert_eq!(
        download::download(&offer, &Progress::default(), || true),
        Err(Failure::Unavailable)
    );
}

#[test]
fn release_manifest_and_fresh_metadata_are_required_before_atomic_publish() {
    let dir = Folder::new();
    let (offer, data) = offered();
    let file = dir.0.join(offer.filename());
    assert!(!file.exists());
    let server = Fixture::new();
    let progress = Arc::new(Progress::default());
    let job = attempt(&offer, &dir, &server, &progress);
    response(&server, SUM_PATH, 200, "", &offer.manifest());
    response(
        &server,
        BUNDLE_PATH,
        302,
        &format!("Location: {CDN}{OBJECT}?test=local\r\n"),
        "",
    );
    let (mut stream, body) = server.receive(&format!("GET {OBJECT}"), None);
    assert!(body.is_null());
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{CONTENT}", CONTENT.len()).unwrap();
    drop(stream);
    let (mut stream, _) = server.receive(
        "GET /repos/Neko-NF/Neko-Status-Desktop-Rust/releases/latest",
        None,
    );
    assert!(!file.exists());
    assert_eq!(progress.received(), offer.size());
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{data}"
    )
    .unwrap();
    drop(stream);
    assert_eq!(job.join().unwrap(), Ok(()));
    assert!(progress.saving() && !progress.cancel());
    assert_eq!(fs::read(&file).unwrap(), CONTENT.as_bytes());
    #[cfg(windows)]
    {
        let mut zone = file.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        assert_eq!(fs::read(zone).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    let next = attempt(&offer, &dir, &server, &Arc::default());
    assert_eq!(next.join().unwrap(), Err(Failure::Exists));
    assert!(server.idle());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn a_bad_manifest_or_bundle_stops_before_any_more_requests() {
    for (manifest, headers, payload) in [
        (false, "", ""),
        (true, "", "PK\x03\x04short"),
        (true, "", "PK\x03\x04synthetic-updatE"),
        (true, "", "PK\x03\x04synthetic-update-extra"),
        (true, "Content-Length: 12345\r\n", CONTENT),
        (true, "Content-Encoding: gzip\r\n", CONTENT),
        (true, "Content-Range: bytes 0-31/50\r\n", CONTENT),
    ] {
        let dir = Folder::new();
        let (offer, _) = offered();
        let server = Fixture::new();
        let job = attempt(&offer, &dir, &server, &Arc::default());
        let mut line = offer.manifest();
        if !manifest {
            line.push('\n')
        }
        response(&server, SUM_PATH, 200, "", &line);
        if manifest {
            response(&server, BUNDLE_PATH, 200, headers, payload);
        }
        assert_eq!(job.join().unwrap(), Err(Failure::Integrity));
        assert!(server.idle());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}

#[test]
fn retraction_cancellation_or_a_racing_file_prevent_publication() {
    for expected in [Failure::Changed, Failure::Cancelled, Failure::Exists] {
        let dir = Folder::new();
        let (offer, mut data) = offered();
        let server = Fixture::new();
        let progress = Arc::new(Progress::default());
        let job = attempt(&offer, &dir, &server, &progress);
        response(&server, SUM_PATH, 200, "", &offer.manifest());
        response(&server, BUNDLE_PATH, 200, "", CONTENT);
        let target = dir.0.join(offer.filename());
        let (mut stream, _) = server.receive(
            "GET /repos/Neko-NF/Neko-Status-Desktop-Rust/releases/latest",
            None,
        );
        match expected {
            Failure::Changed => data["target_commitish"] = json!("ff".repeat(20)),
            Failure::Cancelled => assert!(progress.cancel()),
            Failure::Exists => fs::write(&target, b"keep").unwrap(),
            _ => unreachable!(),
        }
        if expected != Failure::Cancelled {
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{data}").unwrap();
        }
        drop(stream);
        assert_eq!(job.join().unwrap(), Err(expected));
        if expected == Failure::Exists {
            assert_eq!(fs::read(&target).unwrap(), b"keep");
            fs::remove_file(&target).unwrap();
        }
        assert!(server.idle());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}

#[test]
fn honor_delivery_cooldown_without_treating_a_plain_forbidden_as_a_quota() {
    let dir = Folder::new();
    let (offer, _) = offered();
    for (code, headers, expected) in [
        (429, "Retry-After: 90\r\n", Failure::Limited),
        (503, "Retry-After: 90\r\n", Failure::Limited),
        (403, "", Failure::Unavailable),
    ] {
        let server = Fixture::new();
        let limit = Arc::new(Limit::default());
        let delay = limit.clone();
        let root = dir.0.clone();
        let package = offer.clone();
        let service = fixture(&server);
        let job = thread::spawn(move || {
            download::run(
                service,
                &delay,
                &root,
                &package,
                &Progress::default(),
                || true,
            )
        });
        response(&server, SUM_PATH, 200, "", &offer.manifest());
        response(
            &server,
            BUNDLE_PATH,
            302,
            &format!("Location: {CDN}{OBJECT}?test=local\r\n"),
            "",
        );
        let (mut stream, _) = server.receive(&format!("GET {OBJECT}"), None);
        write!(
            stream,
            "HTTP/1.1 {code} Unavailable\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        drop(stream);
        assert_eq!(job.join().unwrap(), Err(expected));
        if expected == Failure::Limited {
            assert!(limit.remaining() > 60);
            assert_eq!(
                download::run(
                    service,
                    &limit,
                    &dir.0,
                    &offer,
                    &Progress::default(),
                    || true
                ),
                Err(Failure::Limited)
            );
        } else {
            assert_eq!(limit.remaining(), 0);
        }
        assert!(server.idle());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}

#[test]
fn reject_ambiguous_or_offsite_locations_without_following() {
    let valid = format!("{CDN}{OBJECT}?sample=one");
    assert!(delivery(&valid).is_ok());
    for target in [
        valid.replace("https:", "http:"),
        valid.replace("1511300343", "1511300344"),
        valid.replace("com/", "com:443/"),
        valid.replace("com/", "com.invalid/"),
        valid.replace("//", "//info@"),
        format!("{valid}#fragment"),
        format!("{CDN}{OBJECT}/extra?sample=one"),
        format!("{CDN}{OBJECT}"),
    ] {
        assert_eq!(delivery(&target).err(), Some(Failure::Invalid));
    }
    let dir = Folder::new();
    let (offer, _) = offered();
    for header in [
        format!("Location: {valid}\r\nLocation: {valid}\r\n"),
        "Location: /another\r\n".into(),
    ] {
        let server = Fixture::new();
        let job = attempt(&offer, &dir, &server, &Arc::default());
        response(&server, SUM_PATH, 302, &header, "");
        assert_eq!(job.join().unwrap(), Err(Failure::Invalid));
        assert!(server.idle());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
    }
}
