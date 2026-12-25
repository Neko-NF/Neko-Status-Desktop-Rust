use super::*;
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
    let check = |v| binding(&serde_json::from_value(v).unwrap());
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

    #[cfg(windows)]
    pub(crate) fn idle(&self) -> bool {
        self.0
            .accept()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    }

    pub(crate) fn receive(&self, path: &str, auth: Option<&str>) -> (TcpStream, Value) {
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
        let json = if length == 0 {
            Value::Null
        } else if let Some(boundary) = boundary {
            let data = std::str::from_utf8(&body)
                .unwrap()
                .strip_prefix(&format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"data\"\r\n\r\n"
                ))
                .unwrap()
                .strip_suffix(&format!("\r\n--{boundary}--\r\n"))
                .unwrap();
            serde_json::from_str(data).unwrap()
        } else {
            serde_json::from_slice(&body).unwrap()
        };
        (stream, json)
    }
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

fn basic() -> Basic {
    Basic {
        away: true,
        battery: 27,
        charging: false,
    }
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
        report(&target, "fixture", basic(), &stop, || false),
        Err(Error::Cancelled)
    );
    assert_eq!(
        exit(&target, "fixture", true, &stop, || false),
        Err(Error::Cancelled)
    );
    assert!(fixture.0.accept().is_err());
}

#[test]
fn report_never_rebinds_and_does_not_confirm_takeover_or_rejection() {
    for (status, fields, body, expected) in [
        (200, "", r#"{"success":true}"#, Ok(())),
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
                basic(),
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
