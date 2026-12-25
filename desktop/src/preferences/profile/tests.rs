use super::*;
use crate::{migration::inspect, preferences::Mode};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("neko-settings-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn old(&self) -> PathBuf {
        self.0.join("neko-status-desktop/neko-config.json")
    }

    fn preview(&self) -> Preview {
        fs::create_dir_all(self.old().parent().unwrap()).unwrap();
        fs::write(
            self.old(),
            r#"{"themeMode":"light","reportInterval":60,
            "privacyRules":["NOTES.EXE","Reader.exe"],"deviceKey":"synthetic-only",
            "enableScreenshot":true,"serverUrlProd":"https://fixture.invalid"}"#,
        )
        .unwrap();
        inspect(&self.0).unwrap()
    }

    fn open(&self) -> Profile {
        Profile::open(self.0.clone()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn import_merge_save_reopen_and_undo_use_one_file() {
    let dir = Fixture::new();
    let old = dir.0.join("appearance-v1");
    let appearance = "dark #fedd21 false true\n";
    fs::write(&old, appearance).unwrap();
    let mut profile = dir.open();
    let prior = profile.prefs;
    assert_eq!(prior.mode, Mode::Dark);
    assert!(prior.still);
    let local = Values::new(prior, 15, vec!["Notes.exe".into()]).unwrap();
    profile.commit(local, None, || true, || true).unwrap();

    let preview = dir.preview();
    profile.import(&preview, || true).unwrap();
    assert!(profile.import(&preview, || true).is_err());
    assert_eq!(profile.interval, 60);
    assert_eq!(profile.prefs.mode, Mode::Light);
    assert_eq!(profile.prefs.accent, prior.accent);
    assert_eq!(profile.rules, ["Notes.exe", "Reader.exe"]);
    let data = fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
    for forbidden in ["synthetic-only", "fixture.invalid", "enableScreenshot"] {
        assert!(!data.contains(forbidden));
    }
    assert!(profile.save(Preferences::default(), 120));
    let mut restored = dir.open();
    assert!(restored.can_undo());
    assert_eq!(restored.rollback_settings(), Some((prior, 15, 1)));
    restored.undo(|| true).unwrap();
    let restored = dir.open();
    assert_eq!(restored.interval, 15);
    assert_eq!(restored.prefs, prior);
    assert_eq!(restored.rules, ["Notes.exe"]);
    assert!(!restored.imported && !restored.can_undo());
    assert_eq!(fs::read_to_string(old).unwrap(), appearance);
    assert!(preview.current());
}

#[test]
fn stale_review_or_late_cancellation_does_not_commit() {
    let dir = Fixture::new();
    let mut profile = dir.open();
    let preview = dir.preview();
    let pending = || {
        dir.0
            .read_dir()
            .unwrap()
            .flatten()
            .any(|p| p.path().extension().is_some_and(|s| s == "tmp"))
    };
    assert!(profile.import(&preview, || !pending()).is_err());
    assert!(!pending());
    assert!(!dir.0.join(SETTINGS).exists());
    assert!(!profile.imported);
    fs::write(dir.old(), "{}").unwrap();
    assert!(profile.import(&preview, || true).is_err());
    let preview = dir.preview();
    assert!(dir.open().save(Preferences::default(), 120));
    assert!(!profile.current());
    assert!(profile.import(&preview, || true).is_err());
    assert!(!profile.save(profile.prefs, 5));
    assert_eq!(dir.open().interval, 120);
}

#[test]
fn changed_appearance_and_malformed_settings_block_replacement() {
    let dir = Fixture::new();
    let mut first = dir.open();
    assert!(!first.save(first.prefs, 6));
    fs::write(dir.0.join("appearance-v1"), "system 0 false false\n").unwrap();
    assert!(!first.current());
    assert!(!first.save(first.prefs, 5));
    let mut current = dir.open();
    assert!(current.save(current.prefs, 5));
    let path = dir.0.join(SETTINGS);
    let ok = fs::read_to_string(&path).unwrap();
    for bad in [
        ok.replace("\"version\":1", "\"version\":1,\"version\":1"),
        ok.replace("\"version\":1", "\"version\":1,\"extra\":false"),
        ok.replace("\"interval\":5", "\"interval\":6"),
        ok.replace("\"rules\":[]", r#""rules":["*.exe"]"#),
        " ".repeat(LIMIT + 1),
        "{".into(),
    ] {
        fs::write(&path, bad.as_bytes()).unwrap();
        assert!(Profile::open(dir.0.clone()).is_err());
        assert!(!current.save(current.prefs, 10));
        assert_eq!(fs::read(&path).unwrap(), bad.as_bytes());
    }
    assert!(!Profile::default().save(Preferences::default(), 10));
}

#[test]
fn grant_never_falls_back_to_defaults_after_a_saved_profile_vanishes() {
    let dir = Fixture::new();
    let mut profile = dir.open();
    assert!(profile.share_reader().is_none());
    assert!(!profile.prepare_grant(|| false));
    assert!(profile.prepare_grant(|| true));
    let read = profile.share_reader().unwrap();
    assert!(read().is_some());
    assert!(profile.save(
        Preferences {
            mode: Mode::Dark,
            ..profile.prefs
        },
        10
    ));
    // No intervening worker read before deleting the new file.
    fs::remove_file(dir.0.join(SETTINGS)).unwrap();
    assert!(read().is_none());
}

#[test]
fn grant_accepts_local_theme_after_window_reopen_but_rejects_external_equivalent_edit() {
    let dir = Fixture::new();
    let mut session = dir.open();
    assert!(session.prepare_grant(|| true));
    let read = session.share_reader().unwrap();
    let mut reopened = dir.open();
    reopened.revisions = session.revisions.clone();
    assert!(reopened.save(
        Preferences {
            mode: Mode::Dark,
            ..reopened.prefs
        },
        10
    ));
    assert_eq!(read().unwrap().prefs.mode, Mode::Dark);
    let mut external = dir.open();
    assert!(external.save(
        Preferences {
            mode: Mode::Light,
            ..external.prefs
        },
        10
    ));
    assert!(read().is_none());
}
