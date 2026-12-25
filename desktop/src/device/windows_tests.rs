//! Real HTTP transport, worker, WinCred and process restart. The test build
//! supplies a synthetic foreground and identity and permits numeric loopback
//! only. No normal slot, profile, user desktop or sharing grant is involved.
use super::*;
use crate::protocol::tests::{FP, Fixture, answer};
use serde_json::json;
use std::{process::Command, thread};
use uuid::Uuid;

const CHILD: &str = "NEKO_TEST_WINCREDS_RESTART";
const KEY: &str = "fixture-wincred-device-key";

struct Cleanup(Uuid);
impl Drop for Cleanup {
    fn drop(&mut self) {
        // Only installed after the fresh random slot was positively empty.
        let (mut vault, _) = Vault::test_target(self.0);
        let _ = vault.forget();
    }
}

fn observe(op: &mut Attempt) -> Result<(), Error> {
    let start = Instant::now();
    while !op.poll()? {
        assert!(start.elapsed() < Duration::from_secs(10));
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn check_paired(device: &mut Device, origin: &str) {
    assert!(device.recheck());
    assert_eq!(device.state(), State::Paired { remembered: true });
    assert!(device.origin() == Some(origin));
    assert!(
        device
            .identity
            .as_ref()
            .is_some_and(|identity| identity.key.as_str() == KEY)
    );
    assert!(!device.snapshot().active);
    assert!(device.snapshot() == crate::sharing::Sharing::default().snapshot());
}

fn after_restart(context: &str) {
    let (id, port) = context.split_once(':').unwrap();
    let id = Uuid::parse_str(id).unwrap();
    let origin = format!("http://127.0.0.1:{}", port.parse::<u16>().unwrap());
    let (vault, load) = Vault::test_target(id);
    let mut restored = Device::new(Some(vault), load);
    check_paired(&mut restored, &origin);
    restored.remove_and_wait();
    assert_eq!(restored.state(), State::Local);
    assert!(restored.origin().is_none() && !restored.snapshot().active);
    assert!(matches!(Vault::test_target(id).1, Load::Empty));
}

#[test]
fn pairing_and_removal_across_process_restart() {
    if let Ok(context) = std::env::var(CHILD) {
        return after_restart(&context);
    }
    let id = Uuid::new_v4();
    let (vault, load) = Vault::test_target(id);
    assert!(matches!(load, Load::Empty));
    let _cleanup = Cleanup(id);
    let mut device = Device::new(Some(vault), load);
    let server = Fixture::new();
    let origin = server.target();
    let other = Fixture::new();
    let window = guard::Foreground::fixture();

    // A redirect to a second service on the same machine must not carry
    // the key over the port boundary or leave a remembered candidate.
    let mut rejected = device
        .begin(
            &origin,
            Credentials::Key("fixture-key".into()),
            true,
            guard::generation(),
            window,
        )
        .unwrap();
    let (validation, _) = server.receive(
        &format!("GET /api/device/validate?fingerprint={FP}"),
        Some("Bearer fixture-key"),
    );
    answer(
        validation,
        307,
        &format!("Location: {}/elsewhere\r\n", other.target()),
        "",
    );
    assert_eq!(observe(&mut rejected), Err(Error::Unconfirmed));
    drop(rejected);
    assert!(other.idle());
    assert!(matches!(Vault::test_target(id).1, Load::Empty));

    let credentials = Credentials::Account {
        username: "Fixture".into(),
        password: "synthetic".into(),
    };
    let mut op = device
        .begin(&origin, credentials, true, guard::generation(), window)
        .unwrap();
    let (login, body) = server.receive("POST /api/auth/login", None);
    assert!(body["username"] == "Fixture" && body["password"] == "synthetic");
    answer(
        login,
        200,
        "",
        r#"{"success":true,"accessToken":"access","refreshToken":"refresh","user":{"id":7}}"#,
    );
    let (request, body) = server.receive("POST /api/auth/device-key", Some("Bearer access"));
    assert!(body == json!({"deviceName":"Fixture","platform":"Windows","deviceFingerprint":FP}));
    answer(
        request,
        200,
        "",
        &json!({"success":true,"deviceKey":KEY}).to_string(),
    );
    let (logout, body) = server.receive("POST /api/auth/logout", None);
    assert!(body == json!({"refreshToken":"refresh"}));
    answer(logout, 200, "", r#"{"success":true}"#);

    observe(&mut op).unwrap();
    assert!(op.ready() && op.remember() && op.origin() == origin);
    assert_eq!(device.state(), State::Local);
    assert!(matches!(Vault::test_target(id).1, Load::Empty));
    device.accept(op, || true).unwrap();
    check_paired(&mut device, &origin);
    drop(device);

    // Re-run only this libtest case, without passing a key or a device identity.
    // Checking the final slot in this process also detects a stale test filter.
    let port = origin.strip_prefix("http://127.0.0.1:").unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "device::windows_tests::pairing_and_removal_across_process_restart",
        ])
        .env(CHILD, format!("{id}:{port}"))
        .status()
        .unwrap();
    assert!(status.success());
    assert!(matches!(Vault::test_target(id).1, Load::Empty));
    assert!(server.idle() && other.idle());
}
