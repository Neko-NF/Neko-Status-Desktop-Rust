use super::*;
use windows_sys::Win32::System::Registry::{KEY_ALL_ACCESS, REG_OPTION_VOLATILE, RegDeleteTreeW};

struct Fixture(Vec<u16>);

impl Drop for Fixture {
    fn drop(&mut self) {
        // SAFETY: our unique, newly created volatile test key only. No real startup branch.
        let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, self.0.as_ptr()) };
        if !std::thread::panicking() {
            assert_eq!(result, ERROR_SUCCESS);
        }
    }
}

fn create(base: HKEY, path: &[u16]) -> Key {
    let mut key = null_mut();
    let mut disposition = 0;
    assert!(path.len() > 1 && path.last() == Some(&0));
    // SAFETY: bounded test names, live outputs. No key may be reused.
    let code = unsafe {
        RegCreateKeyExW(
            base,
            path.as_ptr(),
            0,
            null(),
            REG_OPTION_VOLATILE,
            KEY_ALL_ACCESS | KEY_WOW64_64KEY,
            null(),
            &mut key,
            &mut disposition,
        )
    };
    assert_eq!(code, ERROR_SUCCESS);
    let key = Key(key);
    assert_eq!(disposition, REG_CREATED_NEW_KEY);
    key
}

fn fixture() -> (Fixture, Key) {
    let name: Vec<u16> = format!(
        "NekoRustTest-{}-{}\0",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    )
    .encode_utf16()
    .collect();
    let key = create(HKEY_CURRENT_USER, &name);
    (Fixture(name), key)
}

fn put(key: &Key, kind: u32, bytes: &[u8]) {
    // SAFETY: the disposable key is open and the full buffer is readable.
    let code = unsafe { RegSetValueExW(key.0, NAME, 0, kind, bytes.as_ptr(), bytes.len() as u32) };
    assert_eq!(code, ERROR_SUCCESS);
}

#[test]
fn registration_and_windows_approval_are_independent() {
    let (_cleanup, version) = fixture();
    let expected = command(r"C:\猫 目录\neko-desktop.exe").unwrap();
    let check = |action| item(version.0, &expected, action);
    assert_eq!(check(None), Ok(State::Off));
    assert_eq!(check(Some(false)), Ok(State::Off));
    assert!(open(version.0, &[w!("Run")], None).unwrap().is_none());
    assert_eq!(check(Some(true)), Ok(State::Registered));
    assert_eq!(check(None), Ok(State::Registered));
    let child = |parent: &Key, part: &str| {
        create(
            parent.0,
            &part.encode_utf16().chain([0]).collect::<Vec<_>>(),
        )
    };
    let explorer = child(&version, "Explorer");
    let approvals = child(&explorer, "StartupApproved");
    let approved = child(&approvals, "Run");
    put(&approved, REG_BINARY, &[3]);
    assert_eq!(check(None), Ok(State::Unconfirmed));
    let disabled = [3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    put(&approved, REG_BINARY, &disabled);
    assert_eq!(check(None), Ok(State::DisabledByWindows));
    assert_eq!(check(Some(true)), Ok(State::DisabledByWindows));
    assert_eq!(check(Some(false)), Ok(State::Off));
    assert_eq!(check(Some(true)), Ok(State::DisabledByWindows));
    assert_eq!(check(Some(false)), Ok(State::Off));
    assert_eq!(approved.read(), Ok(Some((REG_BINARY, disabled.to_vec()))));
}

#[test]
fn foreign_or_malformed_values_are_never_claimed() {
    let (_cleanup, version) = fixture();
    let run = open(version.0, &[w!("Run")], Some(true)).unwrap().unwrap();
    let expected = command(r"C:\one\neko-desktop.exe").unwrap();
    let text = |line: &str| {
        line.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    for (kind, bytes) in [
        (REG_SZ, command(r"C:\two\neko-desktop.exe").unwrap()),
        (REG_SZ, text(r"C:\one\neko-desktop.exe --background")),
        (
            REG_SZ,
            text(r#""C:\one\neko-desktop.exe" --background --other"#),
        ),
        (REG_BINARY, expected.clone()),
        (REG_SZ, [expected.as_slice(), &[0, 0]].concat()),
        (REG_SZ, vec![0; LIMIT + 2]),
    ] {
        put(&run, kind, &bytes);
        assert_eq!(item(version.0, &expected, None), Ok(State::Other));
        for enable in [true, false] {
            assert_eq!(item(version.0, &expected, Some(enable)), Err(Error::Other));
        }
        let mut read = vec![0; bytes.len()];
        let mut size = read.len() as u32;
        let mut found = 0;
        // SAFETY: one bounded, live output buffer and an open test key.
        let code = unsafe {
            RegQueryValueExW(
                run.0,
                NAME,
                null(),
                &mut found,
                read.as_mut_ptr(),
                &mut size,
            )
        };
        assert_eq!(
            (code, found, size, read),
            (ERROR_SUCCESS, kind, bytes.len() as u32, bytes)
        );
    }
}
