use super::*;
use crate::protocol::account::follows::{Activity, Listing, Problem, decode};

fn row() -> Value {
    json!({
        "user":{"id":8, "username":"Other", "avatar":"ignored"},
        "allowed":true,
        "visibility":"followers",
        "rules":[{"appKey":"win32:code.exe","enabled":true}],
        "activeSessions":[{
            "appKey":"win32:code.exe", "displayName":"Code",
            "devices":[{"id":9,"name":"not displayed"}]
        }]
    })
}

fn read(rows: Vec<Value>) -> Listing {
    let body = json!({"success":true, "data":{"follows":rows}});
    decode(200, body.to_string().as_bytes())
}

#[test]
fn private_disabled_or_unmatched_apps_are_not_displayed() {
    let mut private = row();
    private["allowed"] = json!(false);
    let mut hidden = row();
    hidden["visibility"] = json!("private");
    let mut muted = row();
    muted["rules"][0]["enabled"] = json!(false);
    let mut empty = row();
    empty["rules"] = json!([]);
    for (key, entry) in [
        ("private", private),
        ("private", hidden),
        ("muted", muted),
        ("none", empty),
    ] {
        let feed = read(vec![entry]).unwrap();
        assert!(matches!(
            (key, &feed[0].activity),
            ("private", Activity::Private)
                | ("muted", Activity::Muted)
                | ("none", Activity::NoRules)
        ));
    }
    let mut other = row();
    other["activeSessions"][0]["appKey"] = json!("win32:other.exe");
    let mut stale = row();
    stale["activeSessions"][0]["devices"] = json!([]);
    for entry in [other, stale] {
        let feed = read(vec![entry]).unwrap();
        assert!(matches!(&feed[0].activity, Activity::Watching(apps) if apps.is_empty()));
    }
}

#[test]
fn reject_duplicate_permissions_unbounded_lists_and_unsafe_labels() {
    let json = json!({"success":true,"data":{"follows":[row()]}}).to_string();
    let duplicate = json.replace("\"allowed\":true", r#""allowed":true,"allow\u0065d":false"#);
    assert_eq!(
        decode(200, duplicate.as_bytes()).err(),
        Some(Problem::Invalid)
    );
    let mut label = row();
    label["activeSessions"][0]["displayName"] = json!("Code\u{202e}");
    let mut key = row();
    key["rules"][0]["appKey"] = json!("win32:path/name.exe");
    for rows in [vec![row(), row()], vec![label], vec![key]] {
        assert_eq!(read(rows).err(), Some(Problem::Invalid));
    }
    assert_eq!(read(vec![row(); 101]).err(), Some(Problem::TooLarge));
    let mut many = row();
    many["rules"] = Value::Array(vec![many["rules"][0].clone(); 21]);
    assert_eq!(read(vec![many]).err(), Some(Problem::TooLarge));
}

#[test]
fn account_get_needs_no_device_and_only_returns_the_visible_app() {
    let fixture = Fixture::new();
    let access = signed(&fixture).access;
    let stop = AtomicBool::new(false);
    assert!(access.follows(&stop, || false).is_err());
    assert!(fixture.idle());
    thread::scope(|scope| {
        let worker = scope.spawn(|| access.follows(&stop, || true));
        let (request, body) = fixture.receive("GET /api/activity/follows", Some("Bearer access"));
        assert!(body.is_null());
        let mut entry = row();
        entry["user"]["avatar"] = json!("x".repeat(600_000));
        let json = json!({"success":true, "data":{"follows":[entry]}}).to_string();
        answer(request, 200, "", &json);
        let rows = worker.join().unwrap().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].uid, rows[0].name.as_str()), (8, "Other"));
        let Activity::Watching(apps) = &rows[0].activity else {
            panic!()
        };
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].as_str(), "Code");
        assert!(fixture.idle());
    });
}

#[test]
fn refused_session_disabled_feature_and_transport_failure_have_distinct_recovery() {
    let fixture = Fixture::new();
    let access = signed(&fixture).access;
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        for (status, code, expected) in [
            (401, "UNAUTHORIZED", Problem::Expired),
            (401, "other", Problem::Invalid),
            (403, "", Problem::Forbidden),
            (404, "", Problem::Unsupported),
            (503, "ACTIVITY_FEATURE_DISABLED", Problem::Disabled),
            (503, "other", Problem::Transport(Error::Unavailable(0))),
            (429, "", Problem::Transport(Error::Limited(11))),
        ] {
            let worker = scope.spawn(|| access.follows(&stop, || true));
            let (request, _) = fixture.receive("GET /api/activity/follows", Some("Bearer access"));
            let headers = if status == 429 {
                "Retry-After: 11\r\n"
            } else {
                ""
            };
            answer(
                request,
                status,
                headers,
                &json!({"success":false,"error":{"code":code}}).to_string(),
            );
            assert_eq!(worker.join().unwrap().err(), Some(expected));
        }
        assert!(Operation::Follows.seconds(&fixture.target()) > 0);
        assert_eq!(Operation::Me.seconds(&fixture.target()), 0);
        assert!(fixture.idle());
    });
}
