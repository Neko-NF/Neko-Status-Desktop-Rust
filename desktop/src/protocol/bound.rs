//! Require the server's positive binding proof before a one-off clear image
//! or a remembered grant. Ordinary manual pairing may still be unbound.
use super::{AtomicBool, Error, Identity, Reply, Request, active, binding, transport, valid_key};

pub fn validate(
    target: &str,
    key: &str,
    stop: &AtomicBool,
    on_dispatch: impl FnOnce() -> bool,
) -> Result<i32, Error> {
    active(stop)?;
    transport::check_origin(target)?;
    if !valid_key(key) {
        return Err(Error::Invalid);
    }
    let identity = Identity::read()?;
    let reply = Request::Validate {
        key,
        identity: &identity,
    }
    .dispatch(target, stop, on_dispatch)?;
    let device_id = verified_id(&reply, &identity)?;
    active(stop)?;
    Ok(device_id)
}

fn verified_id(reply: &Reply, identity: &Identity) -> Result<i32, Error> {
    if reply.http_status != Some(200) {
        return Err(Error::Unconfirmed);
    }
    binding(reply)?;
    if ["warningMessage", "error", "errorCode", "code"]
        .iter()
        .any(|field| !reply[field].is_null())
    {
        return Err(Error::Conflict);
    }
    // S compares the whole fingerprint. Its masked echo is a secondary
    // consistency check and cannot replace that affirmative comparison.
    if reply["fingerprintMatch"] != true {
        return Err(Error::Unconfirmed);
    }
    let echo = reply["boundFingerprint"]
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or(Error::Unconfirmed)?;
    let fp = identity.fingerprint.as_bytes();
    let bytes = echo.as_bytes();
    if fp.len() != 64
        || bytes.len() != 15
        || bytes[..8] != fp[..8]
        || &bytes[8..11] != b"..."
        || bytes[11..] != fp[60..]
    {
        return Err(Error::Conflict);
    }
    reply["deviceId"]
        .as_i64()
        .and_then(|id| i32::try_from(id).ok())
        .filter(|&id| id > 0)
        .ok_or(Error::Unconfirmed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::tests::{FP, Fixture, answer};
    use serde_json::{Value, json};
    use std::thread;

    fn success() -> Value {
        json!({"success":true,"valid":true,"fingerprintMatch":true,
            "boundFingerprint":"c0aaa526...e2fd","deviceId":27})
    }

    #[test]
    fn only_a_matched_device_with_a_consistent_mask_can_be_remembered() {
        let check = |value: Value| {
            let mut reply: Reply = serde_json::from_str(&value.to_string()).unwrap();
            reply.http_status = Some(200);
            verified_id(&reply, &Identity::read().unwrap())
        };
        assert_eq!(check(success()), Ok(27));
        for key in [
            "success",
            "valid",
            "fingerprintMatch",
            "boundFingerprint",
            "deviceId",
        ] {
            let mut value = success();
            value.as_object_mut().unwrap().remove(key);
            assert!(check(value).is_err());
        }
        for value in [
            json!(0),
            json!(-1),
            json!(2147483648_i64),
            json!(27.0),
            json!("27"),
            json!(true),
            Value::Null,
        ] {
            let mut bad = success();
            bad["deviceId"] = value;
            assert_eq!(check(bad), Err(Error::Unconfirmed));
        }
        for (key, field) in [
            ("warning", json!("KEY_BOUND_TO_OTHER_DEVICE")),
            ("warningMessage", json!("invalid")),
            ("errorCode", json!("KEY_REVOKED")),
            ("error", json!({})),
            ("takeoverRequired", json!(true)),
            ("takeover", json!({"occurred":true})),
            ("ok", json!(false)),
            ("accepted", json!(false)),
            ("fingerprintMatch", json!("true")),
            ("boundFingerprint", json!(FP)),
            ("boundFingerprint", json!("c0aaa526...0000")),
            ("boundFingerprint", json!("00aaa526...e2fd")),
            ("boundFingerprint", json!("c0aaa526---e2fd")),
            ("boundFingerprint", json!("")),
            ("boundFingerprint", Value::Null),
        ] {
            let mut bad = success();
            bad[key] = field;
            assert!(check(bad).is_err());
        }
    }

    #[test]
    fn require_http_200_and_preserve_the_ordinary_unbound_path() {
        let server = Fixture::new();
        let target = server.target();
        let stop = AtomicBool::new(false);
        let valid = success().to_string();
        let empty = r#"{"success":true,"valid":true,"deviceId":27,"fingerprintMatch":false,"boundFingerprint":null}"#;
        let duplicate = valid.replacen('{', r#"{"device\u0049d":42,"#, 1);
        let run = |status, body: &str, strict| {
            thread::scope(|scope| {
                let peer = scope.spawn(|| {
                    let (stream, request) = server.receive(
                        &format!("GET /api/device/validate?fingerprint={FP}"),
                        Some("Bearer demo-fixture"),
                    );
                    assert!(request.is_null());
                    answer(stream, status, "", body);
                });
                let result = if strict {
                    validate(&target, "demo-fixture", &stop, || true)
                } else {
                    crate::protocol::validate(&target, "demo-fixture", &stop, || true).map(|_| 0)
                };
                peer.join().unwrap();
                assert!(server.idle());
                result
            })
        };
        assert_eq!(run(200, &valid, true), Ok(27));
        assert_eq!(run(202, &valid, true), Err(Error::Unconfirmed));
        assert_eq!(run(403, &valid, true), Err(Error::Rejected));
        assert_eq!(run(200, &duplicate, true), Err(Error::Unconfirmed));
        assert_eq!(run(200, empty, true), Err(Error::Unconfirmed));
        assert_eq!(run(200, empty, false), Ok(0));
        assert_eq!(
            validate(&target, "demo-fixture", &stop, || false),
            Err(Error::Cancelled)
        );
        assert!(server.idle());
    }
}
