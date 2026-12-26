mod following;

use super::*;
use crate::protocol::{
    self, Credentials, Registration,
    tests::{Fixture, answer},
};
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, thread};

fn issued(uid: i32, access: &str, refresh: &str) -> Value {
    json!({
        "success": true,
        "token": access, "accessToken": access, "refreshToken": refresh,
        "accessTokenExpiresAt": "2099-03-14T03:14:16.000Z",
        "refreshTokenExpiresAt": "2099-05-14T03:14:16.567Z",
        "user": {
            "id": uid, "username": "Fixture", "email": "local@example.invalid",
            "role": "admin", "avatar": null
        }
    })
}

fn signed(fixture: &Fixture) -> Session {
    let reply = issued(7, "access", "refresh");
    let wire = serde_json::from_str(&reply.to_string()).unwrap();
    session(wire, &fixture.target(), Uuid::new_v4(), None).unwrap()
}

#[test]
fn login_me_renew_change_and_logout_stay_on_their_own_routes() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let stop = AtomicBool::new(false);
    let version = env!("CARGO_PKG_VERSION");
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let first = login(&target, "fixture", " synthetic ", &stop, || true).unwrap();
            assert_eq!(first.profile.id, 7);
            assert_eq!(first.profile.username, "Fixture");
            assert_eq!(
                first.profile.email.as_deref(),
                Some("local@example.invalid")
            );
            assert!(first.profile.admin);
            assert_eq!(first.access.origin(), target);
            assert!(first.access.expires() > 0);
            let updated = first.access.me(&stop, || true).unwrap();
            assert_eq!(updated.username, "Renamed");
            let r = first.renewal;
            assert_eq!(r.origin(), target);
            assert_eq!(r.uid(), 7);
            let fresh = Renewal::restore(
                r.origin(),
                r.uid(),
                r.instance(),
                r.expires(),
                Zeroizing::new(r.token().to_owned()),
            )
            .unwrap();
            drop(r);
            let next = fresh.refresh(&stop, || true).unwrap();
            assert_eq!(
                next.access
                    .change_password("wrong", "new-pass", &stop, || true)
                    .err(),
                Some(Fault::Rejected(Refusal::CurrentPassword))
            );
            let changed = next
                .access
                .change_password(" synthetic ", "new-pass", &stop, || true)
                .unwrap();
            changed.renewal.logout(&stop, || true).unwrap();
        });
        let (login_request, body) = fixture.receive("POST /api/auth/login", None);
        let id = body["clientInstanceId"].as_str().unwrap();
        assert_eq!(
            Uuid::parse_str(id).unwrap().get_version(),
            Some(Version::Random)
        );
        assert_ne!(id, protocol::identity::instance());
        assert_eq!(
            body,
            json!({
                "username":"fixture", "password":" synthetic ",
                "clientInstanceId": id, "clientVersion":version,
            })
        );
        answer(
            login_request,
            200,
            "Set-Cookie: session=no\r\n",
            &issued(7, "access", "refresh").to_string(),
        );
        let (me, empty) = fixture.receive("GET /api/auth/me", Some("Bearer access"));
        assert!(empty.is_null());
        answer(me, 200, "", &json!({
            "success":true, "user":{"id":7,"username":"Renamed","preferences":{"secret":true},"avatar":"x".repeat(351_000)}
        }).to_string());
        let (refresh, body) = fixture.receive("POST /api/auth/refresh", None);
        assert_eq!(
            body,
            json!({
                "refreshToken":"refresh", "clientInstanceId":id, "clientVersion":version
            })
        );
        answer(refresh, 200, "", &issued(7, "next", "rotated").to_string());
        for current in ["wrong", " synthetic "] {
            let (change, body) = fixture.receive("PUT /api/auth/profile", Some("Bearer next"));
            assert_eq!(
                body,
                json!({
                    "currentPassword": current, "newPassword":"new-pass",
                    "clientInstanceId":id, "clientVersion":version,
                })
            );
            if current == "wrong" {
                answer(
                    change,
                    401,
                    "",
                    r#"{"success":false,"message":"当前密码错误"}"#,
                );
            } else {
                answer(
                    change,
                    200,
                    "",
                    &issued(7, "changed", "new-family").to_string(),
                );
            }
        }
        let (logout, body) = fixture.receive("POST /api/auth/logout", None);
        assert_eq!(body, json!({"refreshToken":"new-family"}));
        answer(logout, 200, "", r#"{"success":true}"#);
        worker.join().unwrap();
    });
    assert!(fixture.idle());
}

#[test]
fn malformed_or_mismatched_sessions_cannot_replace_an_account() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let client = Uuid::new_v4();
    for (field, value) in [
        ("accessToken", json!("another")),
        ("refreshToken", json!("access")),
        ("refreshToken", json!("x".repeat(2049))),
        ("refreshToken", json!("a\rb")),
        ("accessTokenExpiresAt", json!("invalid")),
        ("refreshTokenExpiresAt", json!("1999-02-02T01:00:00Z")),
        ("user", json!({"id":8,"username":"Fixture"})),
        ("user", json!({"id":7,"username":"name\u{202e}spoof"})),
        ("user", json!({"id":7})),
    ] {
        let mut example = issued(7, "access", "refresh");
        example[field] = value;
        let data = serde_json::from_str(&example.to_string()).unwrap();
        assert_eq!(session(data, &target, client, Some(7)).err(), Some(UNKNOWN));
    }
    for (site, uid, id, expires, value) in [
        ("https://example.invalid/other", 7, client, 1, "refresh"),
        ("https://example.invalid", 0, client, 1, "refresh"),
        ("https://example.invalid", 7, Uuid::nil(), 1, "refresh"),
        ("https://example.invalid", 7, client, 0, "refresh"),
        ("https://example.invalid", 7, client, 1, ""),
    ] {
        assert!(
            Renewal::restore(site, uid, id, expires, Zeroizing::new(value.to_owned())).is_none()
        );
    }
}

#[test]
fn credentials_are_never_sent_before_a_valid_explicit_dispatch() {
    let fixture = Fixture::new();
    let stop = AtomicBool::new(false);
    let account = signed(&fixture);
    let cancelled = Some(Fault::NotSent(Error::Cancelled));
    assert_eq!(
        login(&fixture.target(), "Fixture", "synthetic", &stop, || false).err(),
        cancelled
    );
    assert_eq!(
        account
            .access
            .change_password("old", &"猫".repeat(25), &stop, || panic!())
            .err(),
        Some(Fault::NotSent(Error::Invalid))
    );
    assert_eq!(account.access.me(&stop, || false).err(), cancelled);
    stop.store(true, Ordering::Release);
    assert_eq!(account.renewal.refresh(&stop, || panic!()).err(), cancelled);
    assert!(fixture.idle());
}

#[test]
fn message_and_status_must_both_establish_rejection() {
    let stop = AtomicBool::new(false);
    for (status, body, expected) in [
        (
            401,
            r#"{"success":false,"code":"AUTH_TOKEN_EXPIRED","message":"expired"}"#,
            Fault::Rejected(Refusal::AccessExpired),
        ),
        (
            401,
            r#"{"success":false,"code":"AUTH_TOKEN_INVALID","message":"invalid"}"#,
            Fault::Rejected(Refusal::AccessInvalid),
        ),
        (
            401,
            r#"{"success":false,"message":"当前密码错误"}"#,
            UNKNOWN,
        ),
        (
            401,
            r#"{"success":false,"code":"AUTH_TOKEN_INVALID","message":"bad","accepted":true}"#,
            UNKNOWN,
        ),
        (
            401,
            r#"{"success":true,"user":{"id":7,"username":"Fixture"}}"#,
            UNKNOWN,
        ),
        (401, "<html>proxy</html>", UNKNOWN),
        (
            200,
            r#"{"success":false,"code":"AUTH_TOKEN_EXPIRED","message":"expired"}"#,
            UNKNOWN,
        ),
        (
            200,
            r#"{"success":true,"user":{"id":8,"username":"Other"}}"#,
            UNKNOWN,
        ),
        (
            202,
            r#"{"success":true,"user":{"id":7,"username":"Fixture"}}"#,
            UNKNOWN,
        ),
    ] {
        let fixture = Fixture::new();
        let account = signed(&fixture);
        thread::scope(|scope| {
            let worker = scope.spawn(|| account.access.me(&stop, || true));
            let (me, _) = fixture.receive("GET /api/auth/me", Some("Bearer access"));
            answer(me, status, "", body);
            assert_eq!(worker.join().unwrap().err(), Some(expected));
        });
        assert!(fixture.idle());
    }
}

#[test]
fn changing_a_password_requires_fresh_renewal_before_replacing_the_vault() {
    let stop = AtomicBool::new(false);
    for (access, renewal, ok) in [
        ("new-access", "refresh", false),
        ("refresh", "other", false),
        ("new-access", "access", false),
        ("access", "other", true),
    ] {
        let fixture = Fixture::new();
        let previous = signed(&fixture);
        thread::scope(|scope| {
            let worker = scope.spawn(|| {
                previous
                    .access
                    .change_password("old", "new-password", &stop, || true)
            });
            let (stream, _) = fixture.receive("PUT /api/auth/profile", Some("Bearer access"));
            answer(stream, 200, "", &issued(7, access, renewal).to_string());
            assert_eq!(worker.join().unwrap().err(), (!ok).then_some(UNKNOWN));
        });
    }
}

#[test]
fn never_retry_a_refresh_or_reuse_the_answer_as_a_key() {
    let stop = AtomicBool::new(false);
    for (status, body, expected) in [
        (
            401,
            r#"{"success":false,"code":"AUTH_SESSION_REVOKED","message":"revoked"}"#.to_owned(),
            Fault::Rejected(Refusal::Revoked),
        ),
        (
            401,
            r#"{"success":false,"code":"AUTH_REFRESH_INVALID","message":"invalid"}"#.to_owned(),
            Fault::Rejected(Refusal::RefreshInvalid),
        ),
        (
            401,
            r#"{"success":false,"code":"AUTH_REFRESH_EXPIRED","message":"expired"}"#.to_owned(),
            Fault::Rejected(Refusal::RefreshExpired),
        ),
        (200, issued(7, "next", "refresh").to_string(), UNKNOWN),
        (
            200,
            issued(7, "refresh", "next-refresh").to_string(),
            UNKNOWN,
        ),
        (200, issued(8, "next", "next-refresh").to_string(), UNKNOWN),
        (
            503,
            String::new(),
            Fault::Unconfirmed(Error::Unavailable(0)),
        ),
    ] {
        let fixture = Fixture::new();
        let account = signed(&fixture);
        thread::scope(|scope| {
            let worker = scope.spawn(|| account.renewal.refresh(&stop, || true));
            let (refresh, _) = fixture.receive("POST /api/auth/refresh", None);
            answer(refresh, status, "", &body);
            assert_eq!(worker.join().unwrap().err(), Some(expected));
        });
        assert!(fixture.idle());
    }
}

#[test]
fn a_cancelled_in_flight_refresh_is_unconfirmed_and_never_replayed() {
    let fixture = Fixture::new();
    let stop = AtomicBool::new(false);
    let account = signed(&fixture);
    thread::scope(|scope| {
        let worker = scope.spawn(|| account.renewal.refresh(&stop, || true));
        let (_pending, _) = fixture.receive("POST /api/auth/refresh", None);
        stop.store(true, Ordering::Release);
        assert_eq!(
            worker.join().unwrap().err(),
            Some(Fault::Unconfirmed(Error::Cancelled))
        );
    });
    assert!(fixture.idle());
}

#[test]
fn an_unknown_unauthorized_reply_is_not_a_bad_password() {
    let stop = AtomicBool::new(false);
    for (body, expected) in [
        (
            r#"{"success":false,"message":"用户名或密码错误"}"#,
            Fault::Rejected(Refusal::Credentials),
        ),
        (r#"{"success":false,"message":"当前密码错误"}"#, UNKNOWN),
        (
            r#"{"success":false,"message":"用户名或密码错误","code":"AUTH_TOKEN_EXPIRED"}"#,
            UNKNOWN,
        ),
    ] {
        let fixture = Fixture::new();
        let site = fixture.target();
        thread::scope(|scope| {
            let worker = scope.spawn(|| login(&site, "Fixture", "synthetic", &stop, || true));
            let (request, _) = fixture.receive("POST /api/auth/login", None);
            answer(request, 401, "", body);
            assert_eq!(worker.join().unwrap().err(), Some(expected));
        });
        assert!(fixture.idle());
    }
}

#[test]
fn login_wait_survives_switching_to_pairing() {
    let stop = AtomicBool::new(false);
    let fixture = Fixture::new();
    let site = fixture.target();
    thread::scope(|scope| {
        let worker = scope.spawn(|| login(&site, "Fixture", "synthetic", &stop, || true));
        let (request, _) = fixture.receive("POST /api/auth/login", None);
        answer(
            request,
            429,
            "",
            r#"{"success":false,"message":"尝试次数过多，请733秒后再试"}"#,
        );
        assert_eq!(
            worker.join().unwrap().err(),
            Some(Fault::Rejected(Refusal::Limited(733)))
        );
    });
    assert!(Operation::Login.seconds(&site) > 700);
    assert_eq!(Operation::Refresh.seconds(&site), 0);
    let credentials = Credentials::Account {
        username: "Fixture".into(),
        password: "synthetic".into(),
    };
    assert!(matches!(
        protocol::pair(&site, credentials, &stop, || panic!()),
        Err(Error::Limited(_))
    ));
    assert!(fixture.idle());
}

#[test]
fn interrupted_cleanup_cannot_erase_a_key_exchange_delay() {
    let stop = AtomicBool::new(false);
    let fixture = Fixture::new();
    let site = fixture.target();
    thread::scope(|scope| {
        let credentials = Credentials::Account {
            username: "Fixture".into(),
            password: "synthetic".into(),
        };
        let worker = scope.spawn(|| protocol::pair(&site, credentials, &stop, || true));
        let (request, _) = fixture.receive("POST /api/auth/login", None);
        answer(
            request,
            200,
            "",
            &issued(7, "access", "refresh").to_string(),
        );
        let (key, _) = fixture.receive("POST /api/auth/device-key", Some("Bearer access"));
        answer(key, 429, "Retry-After: 812\r\n", "");
        let (_pending, _) = fixture.receive("POST /api/auth/logout", None);
        stop.store(true, Ordering::Release);
        assert_eq!(worker.join().unwrap(), Err(Error::Cancelled));
    });
    assert!(Operation::Login.seconds(&site) > 800);
    assert_eq!(pairing_delay(false).seconds(&site), 0);
    assert!(fixture.idle());
}

/// Only in a fresh, empty offline namespace. The harness verifies the five
/// refresh rows and absence of devices, status, and lifecycle events.
#[test]
#[ignore = "requires a fresh empty offline server-import fixture"]
fn isolated_server_import_account() {
    let site = "http://127.0.0.1:36172";
    let stop = AtomicBool::new(false);
    let name = "NekoLocalAccount";
    let old =
        Zeroizing::new(std::env::var("NEKO_COMPAT_FIXTURE").expect("missing isolated fixture"));
    assert!(old.len() == 64 && old.bytes().all(|b| b.is_ascii_hexdigit()));
    let new = Zeroizing::new(format!("{}-new", *old));
    let wrong = Zeroizing::new(format!("{}-wrong", *old));
    assert_eq!(
        protocol::register(site, name, &old, &stop, || true),
        Ok(Registration::Created)
    );
    let first = login(site, name, &old, &stop, || true).expect("login");
    let id = first.profile.id;
    let client_id = first.renewal.instance();
    assert_eq!(first.access.me(&stop, || true).expect("profile").id, id);
    let rotated = first.renewal.refresh(&stop, || true).expect("refresh");
    assert!(rotated.renewal.instance() == client_id);
    assert_eq!(
        rotated
            .access
            .me(&stop, || true)
            .expect("refreshed profile")
            .id,
        id
    );
    assert_eq!(
        rotated
            .access
            .change_password(&wrong, &new, &stop, || true)
            .err(),
        Some(Fault::Rejected(Refusal::CurrentPassword))
    );
    let changed = rotated
        .access
        .change_password(&old, &new, &stop, || true)
        .expect("change");
    assert!(changed.renewal.instance() == client_id);
    assert_eq!(
        changed
            .access
            .me(&stop, || true)
            .expect("changed profile")
            .id,
        id
    );
    changed.renewal.logout(&stop, || true).expect("logout");
    let final_login = login(site, name, &new, &stop, || true).expect("new login");
    assert_eq!(final_login.profile.id, id);
    assert!(final_login.renewal.instance() != client_id);
    final_login
        .renewal
        .logout(&stop, || true)
        .expect("final logout");
}

mod avatar;
mod profile;
