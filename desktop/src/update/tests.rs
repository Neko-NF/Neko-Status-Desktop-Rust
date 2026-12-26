use super::*;
#[path = "download_tests.rs"]
mod download_tests;
use crate::{
    protocol::tests::Fixture,
    update::{BUNDLE, Release, SUMS, Version, WEB},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

fn metadata(tag: &str) -> Value {
    let digest = "30".repeat(32);
    let line = format!("{digest}  {BUNDLE}\n");
    let asset = |id: u64, name: &str| {
        let (size, sha) = if name == BUNDLE {
            (52, digest.clone())
        } else {
            (
                line.len(),
                crate::update::hex(Sha256::digest(line.as_bytes())),
            )
        };
        json!({
            "id":id,"state":"uploaded","name":name,"size":size,"digest":format!("sha256:{sha}"),
            "browser_download_url":format!("{WEB}/download/{tag}/{name}")
        })
    };
    json!({
        "draft":false,"prerelease":false,"url":format!("{API}/42"),"id":42,"tag_name":tag,
        "published_at":"2026-01-01T00:00:09Z","target_commitish":"bf".repeat(20),
        "assets":[asset(1,BUNDLE),asset(2,SUMS)],
        "body":"not displayed","extra":{"ignored":true}
    })
}

#[test]
fn compare_numbers_and_only_promote_a_release_to_stable() {
    let bytes = metadata("v1.12.3").to_string();
    let release: Release = serde_json::from_str(&bytes).unwrap();
    for current in ["1.9.42", "1.12.3-rc.1", "1.12.3-dev.4", "0.77.2"] {
        let Ok(Version::Newer(offer)) = release.compare(current) else {
            panic!("missing offer")
        };
        assert_eq!(offer.version(), "v1.12.3");
        assert_eq!(offer.size(), 52);
    }
    assert_eq!(release.compare("1.12.3"), Ok(Version::Current));
    assert_eq!(
        release.compare("2.0.0-alpha.2"),
        Ok(Version::Earlier("v1.12.3".into()))
    );
    for invalid in [
        "v1.12.03",
        "v1.12.3-beta.1",
        "1.12.3",
        "v1.12",
        "v+1.12.3",
        "v1.12.3.1",
        "v1.12.3\n",
        "v1.12.3+b",
        "v1.0.100000000000000000000",
    ] {
        assert_eq!(
            latest(metadata(invalid).to_string().as_bytes()),
            Err(Failure::Invalid)
        );
    }
}

#[test]
fn no_authority_from_drafts_previews_duplicates_or_unmatched_assets() {
    let info = metadata("v1.2.3");
    for (key, value) in [
        ("draft", json!(true)),
        ("prerelease", json!(true)),
        ("published_at", json!(null)),
        ("target_commitish", json!("main")),
        ("url", json!("https://api.github.com/example")),
        ("id", json!(37)),
        ("assets", json!([])),
        ("assets", json!([info["assets"][0], info["assets"][0]])),
    ] {
        let mut changed = info.clone();
        changed[key] = value;
        assert_eq!(
            latest(changed.to_string().as_bytes()),
            Err(Failure::Invalid)
        );
    }
    for (key, value) in [
        ("state", json!("new")),
        ("id", json!(2)),
        ("size", json!(0)),
        ("size", json!(crate::update::MAX_SIZE + 1)),
        ("digest", json!("sha256:00")),
        ("digest", json!(null)),
        ("digest", json!(format!("sha256:{}", "ff".repeat(32)))),
        ("digest", json!(format!("SHA256:{}", "30".repeat(32)))),
        ("name", json!("other.zip")),
        (
            "browser_download_url",
            json!("https://other.invalid/release.zip"),
        ),
    ] {
        let mut changed = info.clone();
        changed["assets"][0][key] = value;
        assert_eq!(
            latest(changed.to_string().as_bytes()),
            Err(Failure::Invalid)
        );
    }
    let duplicate = info.to_string().replacen('{', "{\"draft\":false,", 1);
    assert_eq!(latest(duplicate.as_bytes()), Err(Failure::Invalid));
    assert_eq!(
        confirm_empty(json!([info]).to_string().as_bytes()),
        Err(Failure::Invalid)
    );
}

fn fixture(server: &Fixture) -> Service {
    let port = reqwest::Url::parse(&server.target())
        .unwrap()
        .port()
        .unwrap();
    Service::Fixture(port)
}

fn response(server: &Fixture, suffix: &str, status: u16, headers: &str, body: &str) {
    let (mut stream, request) = server.receive(
        &format!("GET /repos/Neko-NF/Neko-Status-Desktop-Rust/releases{suffix}"),
        None,
    );
    assert!(request.is_null());
    write!(stream,"HTTP/1.1 {status} Test\r\nConnection: close\r\n{headers}Content-Type: application/json\r\n\r\n{body}").unwrap();
}

#[test]
fn anonymous_metadata_and_disambiguated_missing_release() {
    assert_eq!(check(|| true), Err(Failure::Unavailable));
    let changed = metadata("v1.3.0");
    let mut preview = metadata("v1.3.1-beta.1");
    preview["prerelease"] = json!(true);
    for (code, body, next, expected) in [
        (
            200,
            changed.to_string(),
            None,
            latest(changed.to_string().as_bytes()),
        ),
        (
            404,
            String::new(),
            Some((200, "[]".to_owned())),
            Ok(Version::NoStable),
        ),
        (
            404,
            String::new(),
            Some((200, json!([preview]).to_string())),
            Ok(Version::NoStable),
        ),
        (
            404,
            String::new(),
            Some((404, String::new())),
            Err(Failure::Unavailable),
        ),
        (503, String::new(), None, Err(Failure::Unavailable)),
    ] {
        let server = Fixture::new();
        let source = fixture(&server);
        let worker = thread::spawn(move || run(source, &Limit::default(), || true));
        response(&server, "/latest", code, "", &body);
        if let Some((status, payload)) = next {
            response(&server, "?per_page=1", status, "", &payload);
        }
        assert_eq!(worker.join().unwrap(), expected);
        assert!(server.idle());
    }
}

#[test]
fn no_redirect_no_retry_and_cancel_no_second_request() {
    let server = Fixture::new();
    let limit = Limit::default();
    thread::scope(|scope| {
        let probe = || run(fixture(&server), &limit, || true);
        let attempt = scope.spawn(probe);
        response(&server, "/latest", 307, "Location: /other\r\n", "");
        assert_eq!(attempt.join().unwrap(), Err(Failure::Unavailable));
        assert!(server.idle());
        let active = std::sync::Arc::new(AtomicBool::new(true));
        let flag = active.clone();
        let source = fixture(&server);
        let attempt =
            scope.spawn(move || run(source, &Limit::default(), || flag.load(Ordering::Acquire)));
        let (stream, _) = server.receive(
            "GET /repos/Neko-NF/Neko-Status-Desktop-Rust/releases/latest",
            None,
        );
        active.store(false, Ordering::Release);
        assert_eq!(attempt.join().unwrap(), Err(Failure::Cancelled));
        drop(stream);
        assert!(server.idle());
        let attempt = scope.spawn(probe);
        response(&server, "/latest", 429, "Retry-After: 120\r\n", "");
        assert_eq!(attempt.join().unwrap(), Err(Failure::Limited));
        assert!(limit.remaining() > 0);
        assert_eq!(probe(), Err(Failure::Limited));
        assert!(server.idle());
    });
}

#[test]
fn honor_exhausted_primary_limit_even_before_fallback() {
    let until = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 120;
    let headers = format!("X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: {until}\r\n");
    let server = Fixture::new();
    let source = fixture(&server);
    let worker = thread::spawn(move || run(source, &Limit::default(), || true));
    response(&server, "/latest", 404, &headers, "");
    assert_eq!(worker.join().unwrap(), Err(Failure::Limited));
    assert!(server.idle());
}

#[test]
fn oversized_declared_json_and_ambiguous_media_are_rejected() {
    for headers in [
        format!("Content-Length: {}\r\n", MAX_JSON + 1),
        "Content-Type: text/html\r\n".to_owned(),
    ] {
        let server = Fixture::new();
        let source = fixture(&server);
        let worker = thread::spawn(move || run(source, &Limit::default(), || true));
        response(&server, "/latest", 200, &headers, "");
        assert_eq!(worker.join().unwrap(), Err(Failure::Invalid));
        assert!(server.idle());
    }
}
