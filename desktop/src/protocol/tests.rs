use super::*;
use crate::privacy::AppMode;
fn pair(target: &str, credentials: Credentials, stop: &AtomicBool) -> Result<String, Error> {
    super::pair(target, credentials, stop, || true)
}
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

pub(crate) const FP: &str = "c0aaa52662e17ef850a5e047c91a0bfd7741ba109c485f0aff02bcca3037e2fd";

#[test]
fn authority_is_not_silently_reinterpreted() {
    for (input, canonical) in [
        ("https://EXAMPLE.invalid:443/", "https://example.invalid"),
        ("http://localhost:80", "http://localhost"),
        ("http://[::1]:8000/", "http://[::1]:8000"),
        ("http://127.0.0.1", "http://127.0.0.1"),
    ] {
        assert_eq!(origin(input).as_deref(), Some(canonical));
    }
    for bad in [
        "https://example.invalid:0",
        "https://name@example.invalid",
        "https://@example.invalid",
        "https://example.invalid/?x",
        "https://example.invalid/#x",
        "https://example.invalid//",
        "http://example.invalid",
        "http://0x7f000001",
        "http://127.1",
        "http://127.00.0.1",
        "https://example.invalid:080",
        "https://example.invalid:80:443",
        "https://example.invalid/..",
        r"https://example.invalid\@other.invalid",
        "https://example.invalid\n",
    ] {
        assert!(origin(bad).is_none(), "{bad}");
    }
    assert!(transport::check_origin("http://localhost").is_err());
    assert!(transport::check_origin("https://example.invalid").is_err());
    assert!(!valid_key("abc\r\n"));
    assert!(!valid_key(&"x".repeat(2049)));
}

#[test]
fn ambiguous_replies_and_existing_bindings_never_authorize() {
    let check = |v: Value| binding(&serde_json::from_str(&v.to_string()).unwrap());
    let mut reply = json!({"success":true,"valid":true,"fingerprintMatch":false});
    assert_eq!(check(reply.clone()), Err(Error::Unconfirmed));
    reply["boundFingerprint"] = Value::Null;
    assert!(check(reply.clone()).is_ok());
    reply["boundFingerprint"] = json!("masked");
    assert_eq!(check(reply.clone()), Err(Error::Conflict));
    reply["fingerprintMatch"] = json!(true);
    assert!(check(reply.clone()).is_ok());
    for (key, value) in [
        ("success", json!("true")),
        ("valid", json!(1)),
        ("ok", json!(false)),
        ("accepted", json!(null)),
        ("warning", json!("warning")),
        ("takeoverRequired", json!(true)),
    ] {
        let mut bad = reply.clone();
        bad[key] = value;
        assert!(check(bad).is_err());
    }
    assert!(serde_json::from_str::<Reply>(r#"{"success":false,"succe\u0073s":true}"#).is_err());
    assert!(serde_json::from_str::<Reply>(r#"[{"success":true}]"#).is_err());
    assert!(
        serde_json::from_str::<Reply>(r#"{"takeover":{"occurred":true,"occurred":false}}"#)
            .is_err()
    );
    for wire in [
        r#"{"success":{"$serde_json::private::RawValue":"true"},"valid":true,"fingerprintMatch":true}"#,
        r#"{"success":true,"valid":true,"fingerprintMatch":false,"boundFingerprint":{"$serde_json::private::RawValue":"null"}}"#,
    ] {
        assert!(!serde_json::from_str::<Reply>(wire).is_ok_and(|reply| binding(&reply).is_ok()));
    }
}

// Exercise the actual client with a fresh OS-assigned local port. No device
// identifiers or Windows credentials are read even in Windows CI.
pub(crate) struct Fixture(TcpListener);

impl Fixture {
    pub(crate) fn new() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        Self(listener)
    }

    pub(crate) fn target(&self) -> String {
        format!("http://{}", self.0.local_addr().unwrap())
    }

    pub(crate) fn idle(&self) -> bool {
        self.0
            .accept()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    }

    pub(crate) fn receive(&self, path: &str, auth: Option<&str>) -> (TcpStream, Value) {
        let (stream, json, png) = self.receive_with_image(path, auth);
        assert!(png.is_none());
        (stream, json)
    }

    pub(crate) fn receive_with_image(
        &self,
        path: &str,
        auth: Option<&str>,
    ) -> (TcpStream, Value, Option<Vec<u8>>) {
        let start = Instant::now();
        let stream = loop {
            if let Ok((stream, _)) = self.0.accept() {
                break stream;
            }
            assert!(start.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(5));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut lines = reader.by_ref().lines().map(Result::unwrap);
        assert_eq!(lines.next().unwrap(), format!("{path} HTTP/1.1"));
        let mut length = 0;
        let mut bearer = None;
        let mut boundary = None;
        for line in lines.take_while(|line| !line.is_empty()) {
            let (name, value) = line.split_once(": ").unwrap();
            if path == "GET /api/health/ready" {
                match name.to_ascii_lowercase().as_str() {
                    "host" => assert_eq!(value, self.0.local_addr().unwrap().to_string()),
                    "accept" => assert_eq!(value, "application/json"),
                    "cache-control" => assert_eq!(value, "no-store"),
                    "content-length" => assert_eq!(value, "0"),
                    _ => panic!("unexpected header on anonymous readiness check"),
                }
            }
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.parse().unwrap(),
                "authorization" => bearer = Some(value.to_owned()),
                "content-type" => {
                    boundary = value
                        .strip_prefix("multipart/form-data; boundary=")
                        .map(str::to_owned)
                }
                "cookie" => panic!("unexpected cookie"),
                _ => {}
            }
        }
        assert_eq!(bearer.as_deref(), auth);
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let (json, png) = if length == 0 {
            (Value::Null, None)
        } else if let Some(boundary) = boundary {
            multipart(&body, &boundary)
        } else {
            (serde_json::from_slice(&body).unwrap(), None)
        };
        (stream, json, png)
    }
}

// Only the data part is UTF-8. Check both dispositions and reject extra parts.
fn multipart(body: &[u8], boundary: &str) -> (Value, Option<Vec<u8>>) {
    let start = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"data\"\r\n\r\n");
    let end = format!("\r\n--{boundary}--\r\n");
    let data = body
        .strip_prefix(start.as_bytes())
        .unwrap()
        .strip_suffix(end.as_bytes())
        .unwrap();
    let separator = format!("\r\n--{boundary}\r\n");
    let split = |part: &[u8]| {
        part.windows(separator.len())
            .position(|chunk| chunk == separator.as_bytes())
    };
    let Some(at) = split(data) else {
        return (serde_json::from_slice(data).unwrap(), None);
    };
    let image = data[at + separator.len()..].strip_prefix(
        b"Content-Disposition: form-data; name=\"screenshot\"; filename=\"screenshot.png\"\r\nContent-Type: image/png\r\n\r\n"
    ).unwrap();
    assert!(split(image).is_none());
    (
        serde_json::from_slice(&data[..at]).unwrap(),
        Some(image.to_vec()),
    )
}

pub(crate) fn answer(mut stream: TcpStream, status: u16, fields: &str, body: &str) {
    write!(stream, "HTTP/1.1 {status} Test\r\nContent-Type: application/json; charset=utf-8\r\nConnection: close\r\n{fields}\r\n{body}").unwrap();
}

fn account() -> Credentials {
    Credentials::Account {
        username: "Fixture".into(),
        password: "synthetic".into(),
    }
}

#[test]
fn readiness_is_one_anonymous_get_and_never_accepts_an_ambiguous_reply() {
    let ready = r#"{"success":true,"data":{"status":"ready","dependencies":{"database":"ready"},"features":{"activity":"disabled"}}}"#;
    let unknown = Err(Error::Unconfirmed);
    for (status, fields, body, expected) in [
        (200, "", ready, Ok(())),
        (202, "", ready, unknown),
        (307, "Location: /elsewhere\r\n", ready, unknown),
        (404, "", ready, unknown),
        (429, "Retry-After: 17\r\n", "", Err(Error::Limited(17))),
        (503, "Retry-After: 5\r\n", "", Err(Error::Unavailable(5))),
        (200, "Content-Length: 98305\r\n", ready, unknown),
        (200, "", "<html>ok</html>", unknown),
        (
            200,
            "",
            r#"{"success":true,"data":{"status":"alive"}}"#,
            unknown,
        ),
        (
            200,
            "",
            r#"{"success":true,"data":{"status":"ready"}}"#,
            unknown,
        ),
        (
            200,
            "",
            r#"{"success":true,"ok":false,"data":{"status":"ready","dependencies":{"database":"ready"}}}"#,
            unknown,
        ),
        (
            200,
            "",
            r#"{"success":true,"data":{"status":"busy","status":"ready","dependencies":{"database":"ready"}}}"#,
            unknown,
        ),
        (
            200,
            "",
            r#"{"success":true,"data":{"status":"ready","dependencies":{"database":"down","datab\u0061se":"ready"}}}"#,
            unknown,
        ),
        (
            200,
            "",
            r#"{"success":true,"data":{"status":"ready","dependencies":["ready"]}}"#,
            unknown,
        ),
        (
            200,
            "",
            r#"{"success":true,"data":["ready",{"database":"ready"}]}"#,
            unknown,
        ),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || health(&target, &AtomicBool::new(false), || true));
        let (stream, sent) = fixture.receive("GET /api/health/ready", None);
        assert_eq!(sent, Value::Null);
        answer(stream, status, fields, body);
        assert_eq!(worker.join().unwrap(), expected);
        assert!(fixture.0.accept().is_err());
    }
}

#[test]
fn readiness_delay_survives_the_form_but_does_not_throttle_pairing_or_reporting() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let worker = scope.spawn(|| health(&target, &stop, || true));
        let (stream, _) = fixture.receive("GET /api/health/ready", None);
        answer(stream, 503, "Retry-After: 60\r\n", "");
        assert_eq!(worker.join().unwrap(), Err(Error::Unavailable(60)));
    });
    assert!(matches!(
        health(&target, &stop, || panic!("early retry")),
        Err(Error::Unavailable(1..=60))
    ));
    assert!(fixture.idle());
    assert_eq!(pairing_delay(false).seconds(&target), 0);
    assert_eq!(pairing_delay(true).seconds(&target), 0);
    assert_eq!(REGISTRATION.seconds(&target), 0);
}

#[test]
fn readiness_cancels_without_fallback_or_new_requests() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let stop = AtomicBool::new(false);
    assert_eq!(
        health(&format!("{target}/extra"), &stop, || true),
        Err(Error::Invalid)
    );
    assert_eq!(health(&target, &stop, || false), Err(Error::Cancelled));
    assert_eq!(
        health(&target, &AtomicBool::new(true), || true),
        Err(Error::Cancelled)
    );
    assert!(fixture.0.accept().is_err());
    thread::scope(|scope| {
        let worker = scope.spawn(|| health(&target, &stop, || true));
        let (_pending, _) = fixture.receive("GET /api/health/ready", None);
        stop.store(true, Ordering::Release);
        assert_eq!(worker.join().unwrap(), Err(Error::Cancelled));
        assert!(fixture.0.accept().is_err());
    });
}

#[test]
fn registration_limits_are_checked_without_altering_input() {
    assert!(valid_registration_name("中_09Az"));
    assert!(valid_registration_name(&"汉".repeat(32)));
    for bad in ["a", " x", "猫🐱", "a!", "a\n", &"汉".repeat(33)] {
        assert!(!valid_registration_name(bad));
    }
    assert!(!valid_registration_password("12345"));
    assert!(!valid_registration_password("123456\n"));
    assert!(valid_registration_password("  猫🐱 "));
    assert!(valid_registration_password(&"猫".repeat(24)));
    assert!(!valid_registration_password(&"猫".repeat(25)));
    assert!(!valid_registration_password(&"a".repeat(73)));
    let stop = AtomicBool::new(false);
    let target = "http://127.0.0.1";
    assert_eq!(
        register(target, "?", "synthetic", &stop, || panic!()),
        Err(Error::Invalid)
    );
    assert_eq!(
        register(target, "Fixture", "synthetic", &stop, || false),
        Err(Error::Cancelled)
    );
    stop.store(true, Ordering::Release);
    assert_eq!(
        register(target, "Fixture", "synthetic", &stop, || panic!()),
        Err(Error::Cancelled)
    );
}

#[test]
fn session_must_have_a_positive_unambiguous_service_id() {
    for user in [
        "null",
        "{}",
        "[7]",
        r#"{"id":0}"#,
        r#"{"id":-1}"#,
        r#"{"id":2147483648}"#,
        r#"{"id":true}"#,
        r#"{"id":"7"}"#,
        r#"{"id":null,"i\u0064":7}"#,
        r#"{"id":7,"username":"Other","username":"Fixture"}"#,
    ] {
        let wire = format!(r#"{{"success":true,"token":"token","user":{user}}}"#);
        let reply: Reply = serde_json::from_str(&wire).unwrap();
        assert!(session_access(&reply).is_none());
    }
    let reply: Reply = serde_json::from_str(
        r#"{"success":true,"accessToken":"other","token":"token","user":{"id":1}}"#,
    )
    .unwrap();
    assert!(session_access(&reply).is_none());
}

#[test]
fn registration_uses_only_the_confirmed_account_and_revokes_the_session() {
    let created = r#"{"success":true,"accessToken":"access","token":"access","refreshToken":"temporary","user":{"id":7,"username":"Fixture"}}"#;
    for (body, logout_status, expected) in [
        (created, 200, Ok(Registration::Created)),
        (created, 503, Ok(Registration::LogoutUnconfirmed)),
        (created, 202, Ok(Registration::LogoutUnconfirmed)),
        (
            r#"{"success":true,"token":"access","refreshToken":"temporary","user":{"id":7,"username":"Other"}}"#,
            200,
            Err(Error::Unconfirmed),
        ),
        (
            r#"{"success":true,"token":"access","refreshToken":"temporary","user":{"id":0,"username":"Fixture"}}"#,
            200,
            Err(Error::Unconfirmed),
        ),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            register(
                &target,
                "Fixture",
                " synthetic ",
                &AtomicBool::new(false),
                || true,
            )
        });
        let (request, data) = fixture.receive("POST /api/auth/register", None);
        assert_eq!(
            data,
            json!({
                "username":"Fixture", "password":" synthetic ", "clientInstanceId":identity::instance(),
                "clientVersion":env!("CARGO_PKG_VERSION")
            })
        );
        answer(request, 200, "Set-Cookie: test=no\r\n", body);
        let (logout, data) = fixture.receive("POST /api/auth/logout", None);
        assert_eq!(data, json!({"refreshToken":"temporary"}));
        answer(logout, logout_status, "", r#"{"success":true}"#);
        assert_eq!(worker.join().unwrap(), expected);
        assert!(fixture.0.accept().is_err());
    }
}

#[test]
fn ambiguous_registration_never_logs_in_or_retries() {
    let duplicate = r#"{"success":false,"message":"该用户名已被注册"}"#;
    let without_refresh =
        r#"{"success":true,"token":"token","user":{"id":7,"username":"Fixture"}}"#;
    for (status, body, expected) in [
        (409, duplicate, Ok(Registration::NameTaken)),
        (
            409,
            r#"{"success":false,"message":"该用户名已被注册","code":"OTHER"}"#,
            Err(Error::Unconfirmed),
        ),
        (409, without_refresh, Err(Error::Unconfirmed)),
        (
            409,
            r#"{"success":false,"message":"other"}"#,
            Err(Error::Unconfirmed),
        ),
        (200, duplicate, Err(Error::Unconfirmed)),
        (200, without_refresh, Ok(Registration::LogoutUnconfirmed)),
        (202, without_refresh, Err(Error::Unconfirmed)),
        (
            200,
            r#"{"success":false,"success":true}"#,
            Err(Error::Unconfirmed),
        ),
        (429, "", Err(Error::Limited(60))),
        (
            429,
            r#"{"success":false,"message":"尝试次数过多，请898秒后再试"}"#,
            Err(Error::Limited(898)),
        ),
        (
            429,
            r#"{"success":true,"message":"尝试次数过多，请898秒后再试"}"#,
            Err(Error::Limited(60)),
        ),
        (
            429,
            r#"{"success":false,"message":"请898秒后再试"}"#,
            Err(Error::Limited(60)),
        ),
        (500, "", Err(Error::Unavailable(0))),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            register(
                &target,
                "Fixture",
                "synthetic",
                &AtomicBool::new(false),
                || true,
            )
        });
        let (request, _) = fixture.receive("POST /api/auth/register", None);
        answer(request, status, "", body);
        assert_eq!(worker.join().unwrap(), expected);
        assert!(fixture.0.accept().is_err());
    }
}

#[test]
fn login_allows_old_avatars_and_preserves_both_size_checks() {
    let profile = |size: usize| {
        json!({
        "success":true,"accessToken":"access","refreshToken":"refresh",
        "user":{"id":7,"username":"Fixture","avatar":format!("data:image/png;base64,{}", "A".repeat(size))},
    }).to_string()
    };
    let body = profile(351_000);
    let fixture = Fixture::new();
    let target = fixture.target();
    let worker = thread::spawn(move || pair(&target, account(), &AtomicBool::new(false)));
    let (login, _) = fixture.receive("POST /api/auth/login", None);
    answer(
        login,
        200,
        &format!("Content-Length: {}\r\n", body.len()),
        &body,
    );
    let (key, _) = fixture.receive("POST /api/auth/device-key", Some("Bearer access"));
    answer(key, 200, "", r#"{"success":true,"deviceKey":"verified"}"#);
    let (logout, _) = fixture.receive("POST /api/auth/logout", None);
    answer(logout, 200, "", r#"{"success":true}"#);
    assert_eq!(worker.join().unwrap(), Ok("verified".into()));

    for (headers, body) in [
        ("Content-Length: 524289\r\n", String::new()),
        ("", profile(512 * 1024)),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || pair(&target, account(), &AtomicBool::new(false)));
        let (login, _) = fixture.receive("POST /api/auth/login", None);
        answer(login, 200, headers, &body);
        assert_eq!(worker.join().unwrap(), Err(Error::Unconfirmed));
        assert!(fixture.0.accept().is_err());
    }
}

#[test]
fn login_never_provisions_a_different_account() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let worker = thread::spawn(move || pair(&target, account(), &AtomicBool::new(false)));
    let (login, _) = fixture.receive("POST /api/auth/login", None);
    answer(
        login,
        200,
        "",
        r#"{"success":true,"token":"access","refreshToken":"refresh","user":{"id":7,"username":"Other"}}"#,
    );
    let (logout, _) = fixture.receive("POST /api/auth/logout", None);
    answer(logout, 200, "", r#"{"success":true}"#);
    assert_eq!(worker.join().unwrap(), Err(Error::Unconfirmed));
    assert!(fixture.idle());
}

#[test]
fn temporary_login_revoked_on_success_and_failure() {
    for conflict in [false, true] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || pair(&target, account(), &AtomicBool::new(false)));
        let (login, body) = fixture.receive("POST /api/auth/login", None);
        assert_eq!(
            body,
            json!({
                "username":"Fixture", "password":"synthetic", "clientVersion":env!("CARGO_PKG_VERSION"),
                "clientInstanceId":identity::instance(),
            })
        );
        answer(
            login,
            200,
            "Set-Cookie: test=no\r\n",
            r#"{"success":true,"token":"access","refreshToken":"refresh","user":{"id":7}}"#,
        );
        let (key, body) = fixture.receive("POST /api/auth/device-key", Some("Bearer access"));
        assert_eq!(
            body,
            json!({"deviceName":"Fixture","platform":"Windows","deviceFingerprint":FP})
        );
        answer(
            key,
            200,
            "",
            &json!({"success":true,"deviceKey":"verified","takeoverRequired":conflict}).to_string(),
        );
        let (logout, body) = fixture.receive("POST /api/auth/logout", None);
        assert_eq!(body, json!({"refreshToken":"refresh"}));
        answer(logout, 503, "", "");
        let result = worker.join().unwrap();
        if conflict {
            assert_eq!(result, Err(Error::Conflict));
        } else {
            assert_eq!(result, Ok("verified".into()));
        }
    }
}

#[test]
fn key_validation_rejects_redirects_and_unbounded_bodies() {
    let valid = r#"{"success":true,"valid":true,"fingerprintMatch":true}"#;
    let huge = format!("{valid}{}", " ".repeat(96 * 1024));
    for (status, fields, body, expected) in [
        (200, "", valid, Ok("fixture-key".to_owned())),
        (403, "", valid, Err(Error::Rejected)),
        (
            307,
            "Location: /elsewhere\r\n",
            valid,
            Err(Error::Unconfirmed),
        ),
        (
            200,
            "Content-Length: 98305\r\n",
            valid,
            Err(Error::Unconfirmed),
        ),
        (200, "", &huge, Err(Error::Unconfirmed)),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            pair(
                &target,
                Credentials::Key("fixture-key".into()),
                &AtomicBool::new(false),
            )
        });
        let (validation, body_sent) = fixture.receive(
            &format!("GET /api/device/validate?fingerprint={FP}"),
            Some("Bearer fixture-key"),
        );
        assert_eq!(body_sent, Value::Null);
        answer(validation, status, fields, body);
        assert_eq!(worker.join().unwrap(), expected);
        assert!(fixture.0.accept().is_err());
    }
}

#[test]
fn delayed_limit_body_never_causes_an_early_login_retry() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let worker = scope.spawn(|| pair(&target, account(), &stop));
        let (mut request, _) = fixture.receive("POST /api/auth/login", None);
        let body = r#"{"success":false,"message":"尝试次数过多，请812秒后再试"}"#;
        write!(request,"HTTP/1.1 429 Limit\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
        thread::sleep(Duration::from_millis(600));
        request.write_all(body.as_bytes()).unwrap();
        assert_eq!(worker.join().unwrap(), Err(Error::Limited(812)));
    });
    assert!(pairing_delay(true).seconds(&target) > 800);
    assert_eq!(pairing_delay(false).seconds(&target), 0);
    assert_eq!(REGISTRATION.seconds(&target), 0);
    assert!(matches!(
        pair(&target, account(), &stop),
        Err(Error::Limited(_))
    ));
    assert!(fixture.idle());
}

#[test]
fn cancel_while_waiting_drops_the_request_and_prevents_exchange() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let worker = scope.spawn(|| pair(&target, account(), &stop));
        let (_pending, _) = fixture.receive("POST /api/auth/login", None);
        stop.store(true, Ordering::Release);
        let start = Instant::now();
        assert_eq!(worker.join().unwrap(), Err(Error::Cancelled));
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(fixture.0.accept().is_err());
    });
}

#[test]
fn all_scheduled_reports_need_the_same_device_receipt() {
    for (body, expected) in [
        (r#"{"success":true,"deviceId":81}"#, Ok(ImageStatus::None)),
        (r#"{"success":true}"#, Err(Error::Unconfirmed)),
        (r#"{"success":true,"deviceId":82}"#, Err(Error::Unconfirmed)),
        (
            r#"{"success":true,"deviceId":"81"}"#,
            Err(Error::Unconfirmed),
        ),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            report(
                &target,
                "fixture-key",
                81,
                basic(),
                Attachment::default(),
                &AtomicBool::new(false),
                || true,
            )
        });
        let (stream, _) = fixture.receive("POST /api/v2/status/report", Some("Bearer fixture-key"));
        answer(stream, 200, "", body);
        assert_eq!(worker.join().unwrap(), expected);
    }
}

#[test]
fn never_report_an_unobserved_charge_or_screen_as_a_fact() {
    for screen in [None, Some("off")] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            report(
                &target,
                "fixture-key",
                7,
                Basic {
                    away: false,
                    battery: None,
                    charging: None,
                    screen,
                },
                Attachment::default(),
                &AtomicBool::new(false),
                || true,
            )
        });
        let (stream, data) =
            fixture.receive("POST /api/v2/status/report", Some("Bearer fixture-key"));
        assert!(data.get("batteryLevel").is_none());
        assert!(data.get("isCharging").is_none());
        assert_eq!(
            data.get("screenStatus"),
            screen.map(|_| json!("off")).as_ref()
        );
        answer(stream, 200, "", r#"{"success":true,"deviceId":7}"#);
        assert_eq!(worker.join().unwrap(), Ok(ImageStatus::None));
    }
}

fn basic() -> Basic {
    Basic {
        away: true,
        battery: Some(27),
        charging: Some(false),
        screen: Some("on"),
    }
}

fn approved_image() -> ApprovedPng {
    let frame = crate::privacy::manual::fixture();
    assert_eq!(frame.size(), (320, 180));
    assert_eq!(frame.preview_bgra().unwrap().len(), 320 * 180 * 4);
    frame.confirm().unwrap()
}

#[test]
fn late_revocation_blocks_every_route_before_dispatch() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let stop = AtomicBool::new(false);
    assert_eq!(
        validate(&target, "fixture", &stop, || false),
        Err(Error::Cancelled)
    );
    assert_eq!(
        report(
            &target,
            "fixture",
            7,
            basic(),
            Attachment::fixture(AppMode::WithTitle, true),
            &stop,
            || false
        ),
        Err(Error::Cancelled)
    );
    assert_eq!(
        exit(&target, "fixture", true, &stop, || false),
        Err(Error::Cancelled)
    );
    assert_eq!(
        report_once(
            &target,
            "fixture",
            7,
            basic(),
            approved_image(),
            &stop,
            || { false }
        ),
        Err(Error::Cancelled)
    );
    assert!(fixture.0.accept().is_err());
}

#[test]
fn manual_report_consumes_the_reviewed_png_once_without_app_data() {
    let len = approved_image().as_ref().len();
    let success = json!({"success": true, "deviceId": 7, "screenshot": {
        "uploaded": true, "error": null, "size": len, "path": "/uploads/screenshots/1/7/screenshot_123.png"
    }});
    let replace = |field: &str, value: Value| {
        let mut body = success.clone();
        *body.pointer_mut(field).unwrap() = value;
        body
    };
    for (status, reply, expected) in [
        (200, Some(success.clone()), Ok(ImageStatus::Stored)),
        (202, Some(success.clone()), Err(Error::Unconfirmed)),
        (
            200,
            Some(replace("/deviceId", json!(8))),
            Err(Error::Unconfirmed),
        ),
        (200, Some(json!({"success":true})), Err(Error::Unconfirmed)),
        (
            200,
            Some(json!({"success":true,"deviceId":7,"error":"failed"})),
            Err(Error::Unconfirmed),
        ),
        (
            200,
            Some(replace(
                "/screenshot/error",
                json!("Database update failed"),
            )),
            Ok(ImageStatus::Failed),
        ),
        (
            200,
            Some(replace("/screenshot/size", json!(len + 1))),
            Ok(ImageStatus::Unknown),
        ),
        (
            200,
            Some(replace(
                "/screenshot/path",
                json!("/uploads/screenshots/1/8/screenshot_123.png"),
            )),
            Ok(ImageStatus::Unknown),
        ),
        (
            200,
            Some(json!({"success":true,"deviceId":7,"screenshot":{"uploaded":true}})),
            Ok(ImageStatus::Unknown),
        ),
        (
            200,
            Some(json!({"success":true,"deviceId":7})),
            Ok(ImageStatus::Unknown),
        ),
        (200, None, Err(Error::Network)),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let image = approved_image();
        let expected_png = image.as_ref().to_vec();
        let worker = thread::spawn(move || {
            report_once(
                &target,
                "fixture-key",
                7,
                basic(),
                image,
                &AtomicBool::new(false),
                || true,
            )
        });
        let (stream, data, bytes) =
            fixture.receive_with_image("POST /api/v2/status/report", Some("Bearer fixture-key"));
        assert!(bytes.as_deref() == Some(expected_png.as_slice()));
        assert_eq!(
            data,
            json!({
                "deviceKey":"fixture-key","deviceFingerprint":"","clientVersion":env!("CARGO_PKG_VERSION"),
                "appVersion":env!("CARGO_PKG_VERSION"),"runtimeSessionId":identity::instance(),
                "appName":"隐身模式","packageName":"","status":"away","batteryLevel":27,"isCharging":false,"screenStatus":"on",
            })
        );
        if let Some(body) = reply {
            answer(stream, status, "", &body.to_string());
        } else {
            drop(stream);
        }
        assert_eq!(worker.join().unwrap(), expected);
        assert!(fixture.idle());
    }
}

#[test]
fn a_known_limit_outlives_the_grant_and_covers_manual_and_periodic_reports() {
    for on_validation in [false, true] {
        let server = Fixture::new();
        let site = server.target();
        thread::scope(|scope| {
            let _peer = scope.spawn(|| {
                let route = format!("GET /api/device/validate?fingerprint={FP}");
                let (stream, _) = server.receive(
                    if on_validation {
                        &route
                    } else {
                        "POST /api/v2/status/report"
                    },
                    Some("Bearer fixture"),
                );
                answer(
                    stream,
                    if on_validation { 503 } else { 429 },
                    "Retry-After: 120\r\n",
                    "",
                );
            });
            let stop = AtomicBool::new(false);
            let reason = if on_validation {
                bound::validate(&site, "fixture", &stop, || true).unwrap_err()
            } else {
                report(
                    &site,
                    "fixture",
                    7,
                    basic(),
                    Attachment::default(),
                    &stop,
                    || true,
                )
                .unwrap_err()
            };
            assert!(matches!(
                reason,
                Error::Limited(120) | Error::Unavailable(120)
            ));
        });
        // No delivery ledger or active worker survives in this test.
        let stop = AtomicBool::new(false);
        assert!(pairing_delay(false).seconds(&site) >= 115);
        assert!(validate(&site, "fixture", &stop, || panic!("sent")).is_err());
        assert!(
            report_once(
                &site,
                "fixture",
                7,
                basic(),
                approved_image(),
                &stop,
                || panic!("sent")
            )
            .is_err()
        );
        assert!(server.idle());
    }
}

#[test]
fn report_never_rebinds_and_does_not_confirm_takeover_or_rejection() {
    for (status, fields, body, expected) in [
        (
            200,
            "",
            r#"{"success":true,"deviceId":7,"screenshot":{"uploaded":true}}"#,
            Ok(ImageStatus::None),
        ),
        (
            200,
            "",
            r#"{"success":true,"takeover":{"occurred":true}}"#,
            Err(Error::Conflict),
        ),
        (
            200,
            "",
            r#"{"success":true,"accepted":false}"#,
            Err(Error::Unconfirmed),
        ),
        (
            404,
            "",
            r#"{"code":"DEVICE_CREDENTIAL_INVALID"}"#,
            Err(Error::Rejected),
        ),
        (429, "", "", Err(Error::Limited(60))),
        (
            429,
            "Retry-After: 100000\r\n",
            "",
            Err(Error::Limited(86_400)),
        ),
        (503, "Retry-After: 41\r\n", "", Err(Error::Unavailable(41))),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            report(
                &target,
                "fixture-key",
                7,
                basic(),
                Attachment::default(),
                &AtomicBool::new(false),
                || true,
            )
        });
        let (stream, data) =
            fixture.receive("POST /api/v2/status/report", Some("Bearer fixture-key"));
        assert_eq!(
            data,
            json!({
                "deviceKey":"fixture-key","deviceFingerprint":"","clientVersion":env!("CARGO_PKG_VERSION"),
                "appVersion":env!("CARGO_PKG_VERSION"),"runtimeSessionId":identity::instance(),
                "appName":"隐身模式","packageName":"","status":"away","batteryLevel":27,"isCharging":false,"screenStatus":"on",
            })
        );
        answer(stream, status, fields, body);
        assert_eq!(worker.join().unwrap(), expected);
    }
}

#[test]
fn app_mode_and_protected_image_travel_independently_and_acknowledge_separately() {
    let size = Attachment::fixture(AppMode::Off, true)
        .screen
        .unwrap()
        .as_ref()
        .len();
    let uploaded = |id, bytes| {
        json!({"success":true, "deviceId":7, "screenshot":{
            "uploaded":true, "error":null, "size":bytes,
            "path":format!("/uploads/screenshots/1/{id}/screenshot_123.png")
        }})
        .to_string()
    };
    let stored = uploaded(7, size);
    let elsewhere = uploaded(8, size);
    let wrong_size = uploaded(7, size + 1);
    for (app, screen, reply, expected) in [
        (
            AppMode::Name,
            false,
            r#"{"success":true,"deviceId":7}"#,
            Ok(ImageStatus::None),
        ),
        (
            AppMode::Name,
            true,
            stored.as_str(),
            Ok(ImageStatus::Stored),
        ),
        (
            AppMode::Off,
            true,
            elsewhere.as_str(),
            Ok(ImageStatus::Unknown),
        ),
        (
            AppMode::WithTitle,
            true,
            wrong_size.as_str(),
            Ok(ImageStatus::Unknown),
        ),
        (
            AppMode::WithTitle,
            false,
            r#"{"success":true,"deviceId":7,"screenshot":{"uploaded":false}}"#,
            Ok(ImageStatus::None),
        ),
        (
            AppMode::Off,
            true,
            r#"{"success":true,"deviceId":7,"screenshot":{"uploaded":true,"error":"Database update failed"}}"#,
            Ok(ImageStatus::Failed),
        ),
        (
            AppMode::WithTitle,
            true,
            r#"{"success":true,"deviceId":7,"screenshot":{"uploaded":true,"error":null}}"#,
            Ok(ImageStatus::Unknown),
        ),
        (
            AppMode::WithTitle,
            true,
            r#"{"success":true,"deviceId":7}"#,
            Ok(ImageStatus::Unknown),
        ),
        (
            AppMode::WithTitle,
            true,
            r#"{"success":true,"deviceId":7,"screenshot":{"uploaded":true},"takeover":{"occurred":true}}"#,
            Err(Error::Conflict),
        ),
    ] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            report(
                &target,
                "fixture-key",
                7,
                basic(),
                Attachment::fixture(app, screen),
                &AtomicBool::new(false),
                || true,
            )
        });
        let (stream, data, image) =
            fixture.receive_with_image("POST /api/v2/status/report", Some("Bearer fixture-key"));
        let expected_data = json!({
            "deviceKey":"fixture-key","deviceFingerprint":"","clientVersion":env!("CARGO_PKG_VERSION"),
            "appVersion":env!("CARGO_PKG_VERSION"),"runtimeSessionId":identity::instance(),
            "appName": match app {
                AppMode::Name => "Editor.exe",
                AppMode::WithTitle => "夜航计划.txt · 编辑器",
                AppMode::Off => "隐身模式",
            },
            "packageName": if app == AppMode::Off { "" } else { "Editor.exe" },
            "status":"away","batteryLevel":27,"isCharging":false,"screenStatus":"on",
        });
        assert!(data == expected_data);
        assert_eq!(image.is_some(), screen);
        if let Some(bytes) = image {
            let protected = Attachment::fixture(AppMode::Off, true).screen.unwrap();
            assert!(bytes.as_slice() == protected.as_ref());
            let info = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            assert_eq!(info.info().size(), (16, 10));
        }
        answer(stream, 200, "", reply);
        assert_eq!(worker.join().unwrap(), expected);
    }
}

#[test]
fn invalid_image_receipts_cannot_claim_storage_or_erase_the_status_ack() {
    for (raw, expected) in [
        (r#"{"uploaded":true}"#, ImageStatus::Stored),
        (r#"{"uploaded":false}"#, ImageStatus::Failed),
        (r#"{"error":"failed"}"#, ImageStatus::Failed),
        (r#"{"uploaded":"true"}"#, ImageStatus::Unknown),
        (r#"{"uploaded":true,"error":{}}"#, ImageStatus::Unknown),
        (
            r#"{"uploaded":false,"\u0075ploaded":true}"#,
            ImageStatus::Unknown,
        ),
        (
            r#"{"uploaded":true,"error":"failed","error":null}"#,
            ImageStatus::Unknown,
        ),
        ("[true,null]", ImageStatus::Unknown),
        ("null", ImageStatus::Unknown),
    ] {
        let body = format!(r#"{{"success":true,"screenshot":{raw}}}"#);
        let reply: Reply = serde_json::from_str(&body).unwrap();
        assert!(reply.positive());
        assert_eq!(reply.image, expected);
    }
    assert!(
        serde_json::from_str::<Reply>(
            r#"{"success":true,"screenshot":{"uploaded":false},"screenshot":{"uploaded":true}}"#
        )
        .is_err()
    );
}

#[test]
fn exit_receipt_must_echo_the_exact_event() {
    for tray in [true, false] {
        let fixture = Fixture::new();
        let target = fixture.target();
        let worker = thread::spawn(move || {
            exit(
                &target,
                "fixture-key",
                tray,
                &AtomicBool::new(false),
                || true,
            )
        });
        let (stream, event) =
            fixture.receive("POST /api/v2/status/lifecycle", Some("Bearer fixture-key"));
        assert_eq!(event["source"], if tray { "tray" } else { "window_close" });
        assert_eq!(event["eventType"], "client_exit");
        assert_eq!(event["reason"], "user_requested");
        assert_eq!(event["runtimeSessionId"], identity::instance());
        assert_ne!(event["eventId"], event["runtimeSessionId"]);
        let id = if tray {
            &event["eventId"]
        } else {
            &event["runtimeSessionId"]
        };
        answer(
            stream,
            200,
            "",
            &json!({"success":true,"eventId":id}).to_string(),
        );
        assert_eq!(
            worker.join().unwrap(),
            if tray {
                Ok(())
            } else {
                Err(Error::Unconfirmed)
            }
        );
    }
}

/// Run only against a fresh offline namespace with an empty user table.
/// The harness verifies both revocations, one bound device and zero reports.
#[test]
#[ignore = "requires a fresh empty offline server-import fixture"]
fn isolated_server_import_register() {
    let target = "http://127.0.0.1:36172";
    let stop = AtomicBool::new(false);
    let password = zeroize::Zeroizing::new(
        std::env::var("NEKO_COMPAT_FIXTURE").expect("missing isolated fixture"),
    );
    assert!(password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit()));
    let username = "NekoLocalNew";
    assert_eq!(
        register(target, username, &password, &stop, || true),
        Ok(Registration::Created)
    );
    let key = zeroize::Zeroizing::new(
        pair(
            target,
            Credentials::Account {
                username: username.into(),
                password: password.to_string(),
            },
            &stop,
        )
        .expect("exchange"),
    );
    validate(target, &key, &stop, || true).expect("binding");
    assert_eq!(
        register(target, username, &password, &stop, || true),
        Ok(Registration::NameTaken)
    );
}

/// For the pinned, isolated server only. The harness creates an ephemeral
/// fixture user, supplies a random test-only password, checks DB side effects
/// and destroys the namespace afterwards. Never probe an existing listener.
#[test]
#[ignore = "requires a fresh offline server-import fixture"]
fn isolated_server_import_round_trip() {
    let target = "http://127.0.0.1:36172";
    let stop = AtomicBool::new(false);
    let password = std::env::var("NEKO_COMPAT_FIXTURE").expect("missing isolated fixture");
    assert!(password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit()));
    health(target, &stop, || true).expect("service and database ready");
    let key = zeroize::Zeroizing::new(
        pair(
            target,
            Credentials::Account {
                username: "NekoCompatLocal".into(),
                password,
            },
            &stop,
        )
        .expect("exchange"),
    );
    let direct = zeroize::Zeroizing::new(
        pair(target, Credentials::Key(key.to_string()), &stop).expect("key pair"),
    );
    assert!(*key == *direct);
    for (app, screen) in [
        (AppMode::Off, false),
        (AppMode::WithTitle, false),
        (AppMode::WithTitle, true),
        (AppMode::Off, true),
        (AppMode::Off, false),
        (AppMode::Name, false),
    ] {
        let id = validate(target, &key, &stop, || true).expect("binding");
        let image = report(
            target,
            &key,
            id,
            Basic {
                away: false,
                battery: Some(86),
                charging: Some(true),
                screen: Some("on"),
            },
            Attachment::fixture(app, screen),
            &stop,
            || true,
        )
        .expect("report");
        assert_eq!(
            image,
            if screen {
                ImageStatus::Stored
            } else {
                ImageStatus::None
            }
        );
    }
    exit(target, &key, false, &stop, || true).expect("exit receipt");
}

/// Use a fresh isolated server and database, never an existing listener.
/// The harness separately checks that a subsequent status without an image
/// can retain the original upload on the server.
#[test]
#[ignore = "requires a fresh offline server-import fixture"]
fn isolated_server_import_manual() {
    let target = "http://127.0.0.1:36172";
    let stop = AtomicBool::new(false);
    let password = std::env::var("NEKO_COMPAT_FIXTURE").expect("missing isolated fixture");
    assert!(password.len() == 64 && password.bytes().all(|b| b.is_ascii_hexdigit()));
    let key = zeroize::Zeroizing::new(
        pair(
            target,
            Credentials::Account {
                username: "NekoCompatLocal".into(),
                password,
            },
            &stop,
        )
        .expect("exchange"),
    );
    let device_id = bound::validate(target, &key, &stop, || true).expect("binding");
    assert_eq!(
        report_once(
            target,
            &key,
            device_id,
            basic(),
            approved_image(),
            &stop,
            || true
        ),
        Ok(ImageStatus::Stored)
    );
    let id = validate(target, &key, &stop, || true).expect("binding");
    let later = Basic {
        away: false,
        ..basic()
    };
    assert_eq!(
        report(
            target,
            &key,
            id,
            later,
            Attachment::default(),
            &stop,
            || true
        ),
        Ok(ImageStatus::None)
    );
}
