//! Current-user login registration. No preference file, secrets or sharing grant.
#[cfg(windows)]
mod win;

const LIMIT: usize = 260 * 2;

#[cfg(windows)]
pub fn background() -> bool {
    std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--background")])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Off,
    Registered,
    DisabledByWindows,
    Unconfirmed,
    Other,
    Unavailable,
}

impl State {
    pub fn registered(self) -> bool {
        matches!(
            self,
            Self::Registered | Self::DisabledByWindows | Self::Unconfirmed
        )
    }

    pub fn editable(self) -> bool {
        !matches!(self, Self::Other | Self::Unavailable)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Unavailable,
    Other,
    Save,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Launch {
    Tray,
    Window,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Registration {
    pub state: State,
    pub launch: Option<Launch>,
}

#[cfg(windows)]
impl Registration {
    pub const UNAVAILABLE: Self = Self {
        state: State::Unavailable,
        launch: None,
    };
}

#[cfg(windows)]
#[derive(Clone, Copy)]
pub struct Change {
    pub before: Option<Launch>,
    pub after: Option<Launch>,
}

#[cfg(windows)]
pub fn status() -> Registration {
    win::visit(None, &|| true).unwrap_or(Registration::UNAVAILABLE)
}

#[cfg(windows)]
pub fn set(change: Change, current: &impl Fn() -> bool) -> Result<Registration, Error> {
    win::visit(Some(change), current)
}

fn command(path: &str) -> Result<Vec<u8>, Error> {
    encode(path, "--background")
}

fn encode(path: &str, option: &str) -> Result<Vec<u8>, Error> {
    if path.is_empty() || path.contains('"') || path.chars().any(char::is_control) {
        return Err(Error::Unavailable);
    }
    let bytes: Vec<u8> = format!("\"{path}\" {option}\0")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    (bytes.len() <= LIMIT)
        .then_some(bytes)
        .ok_or(Error::Unavailable)
}

// StartupApproved is a Windows-owned hint, not a promise of execution.
// Unknown formats, policy and read failures must not masquerade as enabled.
fn approval(data: &[u8]) -> State {
    match data {
        [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] => State::Registered,
        [3, 0, 0, 0, ..] if data.len() == 12 => State::DisabledByWindows,
        _ => State::Unconfirmed,
    }
}

fn apply(
    current: State,
    requested: Option<bool>,
    write_and_read: impl FnOnce(bool) -> Result<State, Error>,
) -> Result<State, Error> {
    let Some(enable) = requested else {
        return Ok(current);
    };
    if !current.editable() {
        return Err(if current == State::Other {
            Error::Other
        } else {
            Error::Unavailable
        });
    }
    if current.registered() == enable {
        return Ok(current);
    }
    let after = write_and_read(enable)?;
    if after.editable() && after.registered() == enable {
        Ok(after)
    } else {
        Err(Error::Save)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_quoted_command_with_a_utf16_limit_including_nul() {
        let bytes = command(r"C:\新 目录\🐈.exe").unwrap();
        let expected = "\"C:\\新 目录\\🐈.exe\" --background\0";
        assert!(
            bytes
                .iter()
                .copied()
                .eq(expected.encode_utf16().flat_map(u16::to_le_bytes))
        );
        for bad in ["", "abc\0", "abc\"", "\nabc"] {
            assert_eq!(command(bad), Err(Error::Unavailable));
        }
        let room = (LIMIT - command(r"C:\.exe").unwrap().len()) / 2;
        let edge = format!("C:\\{}.exe", "x".repeat(room));
        assert_eq!(command(&edge).unwrap().len(), LIMIT);
        assert_eq!(command(&(edge + "x")), Err(Error::Unavailable));
    }

    #[test]
    fn missing_privileges_and_conflicts_do_not_write() {
        use State::*;
        for current in [
            Other,
            Unavailable,
            Off,
            Registered,
            DisabledByWindows,
            Unconfirmed,
        ] {
            assert_eq!(apply(current, None, |_| unreachable!()), Ok(current));
            if current.editable() {
                assert_eq!(
                    apply(current, Some(current.registered()), |_| unreachable!()),
                    Ok(current)
                );
            } else {
                for value in [true, false] {
                    assert!(apply(current, Some(value), |_| unreachable!()).is_err());
                }
            }
        }
    }

    #[test]
    fn failure_or_an_unexpected_readback_is_not_success() {
        use State::*;
        assert_eq!(
            apply(Off, Some(true), |_| Err(Error::Save)),
            Err(Error::Save)
        );
        for (before, after) in [
            (Off, Off),
            (Registered, Other),
            (Off, Unavailable),
            (Unconfirmed, Registered),
        ] {
            assert_eq!(
                apply(before, Some(!before.registered()), |_| Ok(after)),
                Err(Error::Save)
            );
        }
        assert_eq!(apply(DisabledByWindows, Some(false), |_| Ok(Off)), Ok(Off));
        assert_eq!(
            apply(Off, Some(true), |_| Ok(DisabledByWindows)),
            Ok(DisabledByWindows)
        );
    }

    #[test]
    fn windows_approval_is_a_hint_only() {
        let mut blob = [0u8; 12];
        blob[0] = 2;
        assert_eq!(approval(&blob), State::Registered);
        blob[0] = 3;
        blob[11] = 0x5f;
        assert_eq!(approval(&blob), State::DisabledByWindows);
        assert_eq!(approval(&blob[..11]), State::Unconfirmed);
        blob[0] = 9;
        assert_eq!(approval(&blob), State::Unconfirmed);
    }
}
