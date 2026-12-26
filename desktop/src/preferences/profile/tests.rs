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
fn first_window_is_local_once_and_never_an_implicit_settings_write() {
    let dir = Fixture::new();
    let profile = dir.open();
    assert!(profile.first_window());
    let mut reopened = dir.open();
    reopened.revisions = profile.revisions.clone();
    assert!(!reopened.first_window());
    assert!(!dir.0.join(SETTINGS).exists());

    let window = dir.0.join(crate::placement::WINDOW_FILE);
    fs::write(&window, "0 0 100 100 1200 720 0").unwrap();
    assert!(!dir.open().first_window());
    fs::write(&window, "damaged").unwrap();
    assert!(!dir.open().first_window());
    fs::remove_file(window).unwrap();

    let legacy = dir.0.join("appearance-v1");
    fs::write(&legacy, "system 0 false false\n").unwrap();
    assert!(!dir.open().first_window());
    fs::remove_file(legacy).unwrap();
    assert!(dir.open().save(Preferences::default(), 10));
    assert!(!dir.open().first_window());
    assert!(!Profile::default().first_window());
}

#[test]
fn importing_paths_leaves_only_names_and_undo_keeps_later_manual_ones() {
    let dir = Fixture::new();
    let mut profile = dir.open();
    fs::create_dir_all(dir.old().parent().unwrap()).unwrap();
    let raw = r#"{"privacyRules":["C:\\PrivateFolder\\Notes.exe","Notes","D:/PrivateFolder/Writer.exe"],"enableScreenshot":true}"#;
    fs::write(dir.old(), raw).unwrap();
    let review = inspect(&dir.0).unwrap();
    assert_eq!(review.rules, ["Notes.exe", "Writer.exe"]);
    assert!(profile.import(&review, false, || false).is_err());
    assert!(!dir.0.join(SETTINGS).exists());
    profile.import(&review, false, || true).unwrap();
    let mut next = dir.open();
    assert_eq!(next.rules, ["Notes.exe", "Writer.exe"]);
    let stored = fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
    assert!(!stored.contains("PrivateFolder") && !stored.contains("enableScreenshot"));
    next.save_rules(vec!["Notes.exe".into(), "Editor.exe".into()], || true)
        .unwrap();
    dir.open().undo(false, || true).unwrap();
    assert_eq!(dir.open().rules, ["Editor.exe"]);
    assert_eq!(fs::read_to_string(dir.old()).unwrap(), raw);
}

#[test]
fn imported_font_and_scale_reopen_and_undo_together_without_importing_grants() {
    use crate::preferences::{UiFont, UiScale};
    let dir = Fixture::new();
    let mut profile = dir.open();
    let prior = Preferences {
        font: UiFont::try_from("Noto Sans SC".to_string()).unwrap(),
        scale: UiScale::try_from(90).unwrap(),
        ..profile.prefs
    };
    assert!(profile.save(prior, 10));
    let before = fs::read(dir.0.join(SETTINGS)).unwrap();
    fs::create_dir_all(dir.old().parent().unwrap()).unwrap();
    let old = r#"{"uiFont":"宋体","uiScale":125,"enableReport":true,"enableScreenshot":true}"#;
    fs::write(dir.old(), old).unwrap();
    let font = UiFont::try_from("SimSun".to_owned()).unwrap();
    let preview = crate::migration::inspect_with_fonts(&dir.0, &[font]).unwrap();
    let predicted = preview.portable.apply(prior);
    assert_eq!(predicted.font, font);
    assert_eq!(predicted.scale.percent(), 125);
    assert!(profile.import(&preview, false, || false).is_err());
    assert_eq!(fs::read(dir.0.join(SETTINGS)).unwrap(), before);
    profile.import(&preview, false, || true).unwrap();
    let mut next = dir.open();
    assert_eq!(next.prefs, predicted);
    assert!(
        !fs::read_to_string(dir.0.join(SETTINGS))
            .unwrap()
            .contains("enable")
    );
    assert_eq!(next.rollback_settings().unwrap().0, prior);
    next.undo(false, || true).unwrap();
    assert_eq!(fs::read(dir.0.join(SETTINGS)).unwrap(), before);
    assert_eq!(fs::read_to_string(dir.old()).unwrap(), old);
}

#[test]
fn zoom_import_reopens_at_the_selected_stop_and_undo_restores_the_entire_profile() {
    let dir = Fixture::new();
    let mut profile = dir.open();
    let prior = Preferences {
        scale: crate::preferences::UiScale::try_from(90).unwrap(),
        ..profile.prefs
    };
    assert!(profile.save(prior, 10));
    let before = fs::read(dir.0.join(SETTINGS)).unwrap();
    fs::create_dir_all(dir.old().parent().unwrap()).unwrap();
    let old = r#"{"uiScale":175,"autoStart":true,"enableScreenshot":true}"#;
    fs::write(dir.old(), old).unwrap();
    let preview = inspect(&dir.0).unwrap();
    assert_eq!(preview.portable.apply(prior).scale.percent(), 175);
    assert!(profile.import(&preview, false, || false).is_err());
    assert_eq!(fs::read(dir.0.join(SETTINGS)).unwrap(), before);
    profile.import(&preview, false, || true).unwrap();
    let mut next = dir.open();
    assert_eq!(next.prefs.scale.percent(), 175);
    assert_eq!(next.rollback_settings().unwrap().0.scale.percent(), 90);
    next.undo(false, || true).unwrap();
    assert_eq!(dir.open().prefs, prior);
    assert_eq!(fs::read(dir.0.join(SETTINGS)).unwrap(), before);
    assert_eq!(fs::read_to_string(dir.old()).unwrap(), old);
}

#[test]
fn inspection_is_read_only_and_a_late_result_cannot_replace_a_new_revision() {
    let dir = Fixture::new();
    let mut profile = dir.open();
    let initial = profile.settings_source();
    assert_eq!(initial.inspect(), FileStatus::Initial);
    let path = dir.0.join(SETTINGS);
    assert!(!path.exists());
    assert!(profile.save(profile.prefs, 10));
    let read = profile.share_reader().unwrap();
    assert!(!initial.matches(&profile));
    assert_eq!(initial.inspect(), FileStatus::Changed);
    let check = profile.settings_source();
    assert_eq!(check.inspect(), FileStatus::Saved);
    assert!(read().is_some());
    let saved = fs::read(&path).unwrap();
    fs::write(&path, b"broken").unwrap();
    assert_eq!(check.inspect(), FileStatus::Unreadable);
    assert!(read().is_none());
    assert_eq!(fs::read(&path).unwrap(), b"broken");
    fs::remove_file(&path).unwrap();
    assert_eq!(check.inspect(), FileStatus::Changed);
    assert!(!path.exists());
    fs::write(&path, saved).unwrap();
    assert_eq!(check.inspect(), FileStatus::Saved);
    assert!(read().is_some());
}

#[test]
fn window_choice_import_reopen_and_undo_never_touch_launch_or_grants() {
    for (old, expected) in [
        ("ask", CloseAction::Ask),
        ("minimize", CloseAction::Tray),
        ("exit", CloseAction::Exit),
    ] {
        let dir = Fixture::new();
        let mut profile = dir.open();
        let prior = Preferences {
            close: if expected == CloseAction::Tray {
                CloseAction::Exit
            } else {
                CloseAction::Tray
            },
            ..profile.prefs
        };
        assert!(profile.save(prior, 10));
        let before = fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
        assert_eq!(
            before.contains("\"close\""),
            prior.close != CloseAction::Tray
        );
        fs::create_dir_all(dir.old().parent().unwrap()).unwrap();
        let legacy = format!(r#"{{"closeAction":"{old}","autoStart":true,"enableReport":true}}"#);
        fs::write(dir.old(), &legacy).unwrap();
        let preview = inspect(&dir.0).unwrap();
        assert_eq!(preview.portable.apply(prior).close, expected);
        assert!(profile.import(&preview, false, || false).is_err());
        assert_eq!(fs::read_to_string(dir.0.join(SETTINGS)).unwrap(), before);
        profile.import(&preview, false, || true).unwrap();
        assert_eq!(dir.open().prefs.close, expected);
        let after = fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
        assert!(!after.contains("autoStart") && !after.contains("enableReport"));
        dir.open().undo(false, || true).unwrap();
        assert_eq!(dir.open().prefs.close, prior.close);
        assert_eq!(fs::read_to_string(dir.old()).unwrap(), legacy);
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
    profile.import(&preview, false, || true).unwrap();
    assert!(profile.import(&preview, false, || true).is_err());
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
    restored.undo(false, || true).unwrap();
    let restored = dir.open();
    assert_eq!(restored.interval, 15);
    assert_eq!(restored.prefs, prior);
    assert_eq!(restored.rules, ["Notes.exe"]);
    assert!(!restored.imported && !restored.can_undo());
    assert_eq!(fs::read_to_string(old).unwrap(), appearance);
    assert!(preview.current());
}

#[test]
fn timed_theme_two_colors_and_custom_interval_survive_grant_reopen_and_rollback() {
    use crate::{palette::Accent, preferences::Night};
    let dir = Fixture::new();
    dir.preview();
    let legacy = r##"{"themeMode":"auto","darkModeStart":"22:00","darkModeEnd":"08:15",
        "seedColor":"#09F","customSeedColor":"0x123456","reportInterval":47,
        "deviceKey":"forbidden","enableAutoServiceStart":true,"enableScreenshot":true}"##;
    fs::write(dir.old(), legacy).unwrap();
    let review = inspect(&dir.0).unwrap();
    assert!(review.ignored.is_empty());
    let mut profile = dir.open();
    let original = profile.prefs;
    let predicted = review.portable.apply(original);
    profile.import(&review, false, || true).unwrap();
    let mut reopened = dir.open();
    assert_eq!(reopened.prefs, predicted);
    assert_eq!(reopened.prefs.mode, Mode::Scheduled);
    assert_eq!(
        reopened.prefs.night,
        Night {
            start: 1320,
            end: 495
        }
    );
    assert_eq!(reopened.prefs.accent, Accent::Custom(0x0099ff));
    assert_eq!(reopened.prefs.color_input(), "#123456");
    assert!(reopened.prepare_grant(|| true));
    assert_eq!(reopened.share_reader().unwrap()().unwrap().interval, 47);
    let data = fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
    assert!(!data.contains("forbidden") && !data.contains("enable"));
    reopened.undo(false, || true).unwrap();
    assert_eq!(dir.open().prefs, original);
    assert_eq!(dir.open().interval, 10);
    assert_eq!(fs::read_to_string(dir.old()).unwrap(), legacy);
}

#[test]
fn screenshot_preference_survives_import_restart_and_undo_without_capabilities() {
    let dir = Fixture::new();
    dir.preview();
    let mut p = dir.open();
    let mut before = p.prefs;
    before.screenshot.seconds = 345;
    assert!(p.save(before, 21));
    let old = r#"{"screenshotMode":"interval","syncScreenshotInterval":false,"screenshotInterval":283,"enableScreenshot":true,"screenshotBlur":false}"#;
    fs::write(dir.old(), old).unwrap();
    let preview = inspect(&dir.0).unwrap();
    assert_eq!(
        preview.portable.apply(before).screenshot.interval(),
        Some(283)
    );
    assert!(p.import(&preview, false, || false).is_err());
    assert_eq!(dir.open().prefs, before);
    p.import(&preview, false, || true).unwrap();
    let mut reopened = dir.open();
    assert_eq!(reopened.interval, 21);
    assert!(reopened.prepare_grant(|| true));
    assert_eq!(
        reopened.share_reader().unwrap()()
            .unwrap()
            .prefs
            .screenshot
            .interval(),
        Some(283)
    );
    let data = fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
    assert!(!data.contains("enableScreenshot") && !data.contains("screenshotBlur"));
    reopened.undo(false, || true).unwrap();
    assert_eq!(dir.open().prefs, before);
    assert_eq!(fs::read_to_string(dir.old()).unwrap(), old);
    let mut invalid = before;
    invalid.screenshot.seconds = 9;
    assert!(!reopened.save(invalid, 21));
    assert_eq!(dir.open().prefs, before);
}

#[test]
fn v2_motion_preference_is_applied_and_reversible_without_importing_identity() {
    let dir = Fixture::new();
    let folder = dir.0.join("Neko Next Electron");
    fs::create_dir(&folder).unwrap();
    let file = folder.join("profile.v1.json");
    let legacy = r#"{"version":1,"prefs":{"theme":"system","reduced":true,"channel":"beta","interval":10},
        "endpoint":"https://never.invalid","protectedKey":"never","migration":null,"excluded":[]}"#;
    fs::write(&file, legacy).unwrap();
    dir.open()
        .import(&inspect(&dir.0).unwrap(), false, || true)
        .unwrap();
    assert!(dir.open().prefs.still);
    assert!(
        !fs::read_to_string(dir.0.join(SETTINGS))
            .unwrap()
            .contains("never")
    );
    dir.open().undo(false, || true).unwrap();
    assert!(!dir.open().prefs.still);
    fs::write(&file, legacy.replace("\"interval\":10", "\"interval\":47")).unwrap();
    assert!(inspect(&dir.0).is_err());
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
    assert!(profile.import(&preview, false, || !pending()).is_err());
    assert!(!pending());
    assert!(!dir.0.join(SETTINGS).exists());
    assert!(!profile.imported);
    fs::write(dir.old(), "{}").unwrap();
    assert!(profile.import(&preview, false, || true).is_err());
    let preview = dir.preview();
    assert!(dir.open().save(Preferences::default(), 120));
    assert!(!profile.current());
    assert!(profile.import(&preview, false, || true).is_err());
    assert!(!profile.save(profile.prefs, 5));
    assert_eq!(dir.open().interval, 120);
}

#[test]
fn changed_appearance_and_malformed_settings_block_replacement() {
    let dir = Fixture::new();
    let mut first = dir.open();
    assert!(!first.save(first.prefs, 4));
    assert!(!first.save(first.prefs, 3601));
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
        ok.replace("\"interval\":5", "\"interval\":3601"),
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
fn tray_reopen_guards_loaded_or_edited_rules_even_before_first_grant() {
    let dir = Fixture::new();
    let mut edited = dir.open();
    edited.protect_missing();
    assert!(edited.available());
    edited
        .save_rules(vec!["Editor.exe".into()], || true)
        .unwrap();
    let mut loaded = dir.open();
    loaded.protect_missing();
    fs::remove_file(dir.0.join(SETTINGS)).unwrap();
    for session in [edited, loaded] {
        let mut missing = dir.open();
        missing.revisions = session.revisions;
        missing.protect_missing();
        assert!(!missing.available());
        assert!(!missing.prepare_grant(|| true));
    }
}

#[test]
fn reopen_cannot_hide_missing_or_replaced_grant_settings() {
    let dir = Fixture::new();
    let mut current = dir.open();
    assert!(current.save(current.prefs, 3600));
    let _reader = current.share_reader().unwrap();
    let reopen = || {
        let mut profile = Profile::open(dir.0.clone()).unwrap_or_default();
        profile.revisions = current.revisions.clone();
        profile.protect_missing();
        profile
    };
    assert!(reopen().matches_grant());
    dir.open().save(current.prefs, 47);
    assert!(!reopen().matches_grant());
    let file = dir.0.join(SETTINGS);
    fs::write(&file, "{").unwrap();
    assert!(!reopen().available());
    fs::remove_file(file).unwrap();
    let mut missing = reopen();
    assert!(!missing.available());
    assert!(!missing.matches_grant());
    assert!(!missing.prepare_grant(|| true));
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

#[test]
fn only_an_explicit_verified_save_clears_the_resident_warning() {
    let dir = Fixture::new();
    let mut first = dir.open();
    first.save_rules(vec!["Local.exe".into()], || true).unwrap();
    let file = dir.0.join(SETTINGS);
    let before = fs::read(&file).unwrap();
    let mut other = dir.open();
    other.revisions = first.revisions.clone();
    // Invalidate the window after writing the temporary file, before rename.
    assert!(
        first
            .save_rules(vec!["Draft.exe".into()], || {
                assert!(other.rules_pending());
                dir.0.read_dir().unwrap().count() == 1
            })
            .is_err()
    );
    assert_eq!(dir.0.read_dir().unwrap().count(), 1);
    assert_eq!(fs::read(file).unwrap(), before);
    assert_eq!(first.rules, ["Local.exe"]);
    drop(first);
    assert!(other.rules_pending());
    assert!(!dir.open().rules_pending()); // a different resident has no draft state
    assert!(other.save(other.prefs, 30));
    assert!(other.prepare_grant(|| true));
    let reader = other.share_reader().unwrap();
    assert!(reader().unwrap().rules_pending());
    other.import(&dir.preview(), false, || true).unwrap();
    assert!(other.rules_pending());
    other.undo(false, || true).unwrap();
    assert!(other.rules_pending());
    other.save_rules(other.rules.clone(), || true).unwrap();
    assert!(!other.rules_pending());
    assert!(!reader().unwrap().rules_pending());
}

#[test]
fn editing_an_existing_v1_import_updates_rollback_without_resurrecting_rules() {
    let dir = Fixture::new();
    fs::write(dir.0.join(SETTINGS), concat!(
        r#"{"version":1,"active":{"appearance":"light 0 false false\n","interval":60,"rules":["Notes.exe","Reader.exe","Σ.exe"]},"#,
        r#""undo":{"appearance":"dark 0 false true\n","interval":15,"rules":["Notes.exe"]}}"#,
    )).unwrap();
    let mut profile = dir.open();
    let edit = |profile: &mut Profile, list: &[&str]| {
        profile
            .save_rules(list.iter().map(|s| s.to_string()).collect(), || true)
            .unwrap();
    };
    // Storage distinguishes final sigma from sigma, unlike the runtime matcher.
    edit(&mut profile, &["READER.EXE", "Local.exe", "ς.exe", "Σ.exe"]);
    let mut profile = dir.open();
    assert_eq!(profile.rules, ["Local.exe", "ς.exe", "READER.EXE", "Σ.exe"]);
    assert_eq!(profile.undo.as_ref().unwrap().rules, ["Local.exe", "ς.exe"]);
    // Removing an imported rule and adding it again later makes it local.
    edit(&mut profile, &["Local.exe", "ς.exe", "Σ.exe"]);
    edit(&mut profile, &["Local.exe", "ς.exe", "Σ.exe", "Reader.exe"]);
    dir.open().undo(false, || true).unwrap();
    let restored = dir.open();
    assert_eq!(restored.rules, ["Local.exe", "ς.exe", "Reader.exe"]);
    assert_eq!(restored.interval, 15);
    assert_eq!(restored.prefs.mode, Mode::Dark);
    assert!(restored.prefs.still);
}

#[test]
fn invalid_duplicate_stale_and_poisoned_edits_fail_closed() {
    let dir = Fixture::new();
    let mut profile = dir.open();
    assert!(
        profile
            .save_rules(vec!["X.exe".into(), "x.EXE".into()], || true)
            .is_err()
    );
    assert!(profile.rules_pending());
    assert!(!dir.0.join(SETTINGS).exists());
    profile.save_rules(vec![], || true).unwrap();
    assert!(!profile.rules_pending());
    dir.open()
        .save_rules(vec!["Other.exe".into()], || true)
        .unwrap();
    assert!(profile.save_rules(vec![], || true).is_err());
    assert!(profile.rules_pending());
    assert_eq!(dir.open().rules, ["Other.exe"]);
    let mut fresh = dir.open();
    let revisions = fresh.revisions.clone();
    let _ = std::panic::catch_unwind(|| {
        let _held = revisions.0.rules_pending.lock().unwrap();
        panic!("simulated interrupted edit");
    });
    assert!(fresh.rules_pending());
    assert!(fresh.save_rules(vec![], || true).is_err());
    assert_eq!(dir.open().rules, ["Other.exe"]);
}

#[test]
fn a_restored_settings_file_cannot_resurrect_a_revoked_startup_choice() {
    use crate::{
        privacy::{AppMode, Scope},
        vault::{Vault, startup::Plan},
    };
    let dir = Fixture::new();
    let mut p = dir.open();
    assert!(p.prepare_grant(|| true));
    let mut v = Vault::fixture();
    v.save("https://fixture.example", "synthetic-only", || true)
        .unwrap();
    let plan = Plan {
        scope: Scope {
            app: AppMode::WithTitle,
            screen: true,
        },
        minutes: 15,
        device_id: 7,
    };
    let original = v.remember_startup(plan, &p, || true).unwrap();
    let prefs = Preferences {
        layout: crate::preferences::Layout::Sidebar,
        reopen: crate::preferences::Reopen::Overview,
        mode: Mode::Dark,
        ..p.prefs
    };
    assert!(p.save(prefs, p.interval));
    assert!(p.remember_page(crate::preferences::Reopen::System));
    assert!(v.startup_current(&original));
    assert!(original.plan(&dir.open()) == Some(plan));
    let preview = dir.preview();
    {
        let _edit = v.invalidate_startup().unwrap();
        p.import(&preview, false, || true).unwrap();
    }
    {
        let _edit = v.invalidate_startup().unwrap();
        p.undo(false, || true).unwrap();
    }
    assert!(p.remember_page(crate::preferences::Reopen::Overview));
    assert!(v.startup().unwrap().is_none());
    assert!(!v.startup_current(&original));
    let next = v.remember_startup(plan, &p, || true).unwrap();
    {
        let _edit = v.invalidate_startup().unwrap();
        assert!(p.save_rules(vec!["Private.exe".into()], || false).is_err());
    }
    assert!(p.rules_pending());
    assert!(!dir.open().rules_pending());
    assert!(!v.startup_current(&next));
    assert!(v.startup().unwrap().is_none());
}

#[test]
fn navigation_keeps_canonical_v1_bytes_and_round_trips_import_and_undo() {
    use crate::preferences::{Layout, Reopen};
    let dir = Fixture::new();
    let mut profile = dir.open();
    profile
        .save_rules(vec!["Private.exe".into()], || true)
        .unwrap();
    let read = || fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
    let initial = read();
    assert!(!initial.contains("layout") && !initial.contains("reopen"));
    assert!(!profile.remember_page(Reopen::System));
    assert_eq!(initial, read());
    let prior = Preferences {
        layout: Layout::Sidebar,
        ..profile.prefs
    };
    assert!(profile.save(prior, 15));
    let before = read();
    fs::create_dir_all(dir.old().parent().unwrap()).unwrap();
    let old = r#"{"restoreLastState":true,"lastPage":"page-device-status","dashboardLayout":[{"key":"old"}],"enableReport":true,"enableScreenshot":true,"autoStart":true,"deviceKey":"synthetic-only"}"#;
    fs::write(dir.old(), old).unwrap();
    let preview = inspect(&dir.0).unwrap();
    assert_eq!(preview.ignored, ["旧版卡片排列"]);
    assert!(profile.import(&preview, false, || false).is_err());
    assert_eq!(read(), before);
    profile.import(&preview, false, || true).unwrap();
    let mut after = dir.open();
    assert_eq!(
        after.prefs,
        Preferences {
            reopen: Reopen::System,
            ..prior
        }
    );
    assert_eq!(after.interval, 15);
    assert_eq!(after.rules, ["Private.exe"]);
    assert_eq!(after.rollback_settings(), Some((prior, 15, 1)));
    for word in [
        "enable",
        "autoStart",
        "deviceKey",
        "synthetic-only",
        "page-device-status",
    ] {
        assert!(!read().contains(word));
    }
    assert!(after.remember_page(Reopen::Overview));
    assert!(after.save(
        Preferences {
            layout: Layout::Workbench,
            ..after.prefs
        },
        15
    ));
    let mut reopened = dir.open();
    assert_eq!(reopened.prefs.layout, Layout::Workbench);
    assert_eq!(reopened.prefs.reopen, Reopen::Overview);
    reopened.undo(false, || true).unwrap();
    assert_eq!(before, read());
    assert!(reopened.save(Preferences::default(), 10));
    assert_eq!(initial, read());
    assert_eq!(fs::read_to_string(dir.old()).unwrap(), old);
}

#[test]
fn page_flush_skips_busy_readers_and_preserves_newer_privacy_rules() {
    use crate::preferences::Reopen;
    let dir = Fixture::new();
    let mut p = dir.open();
    assert!(p.save(
        Preferences {
            reopen: Reopen::Overview,
            ..p.prefs
        },
        30
    ));
    let read = p.share_reader().unwrap();
    let previous = fs::read(dir.0.join(SETTINGS)).unwrap();
    let revisions = p.revisions.clone();
    {
        let _busy = revisions.0.expected.lock().unwrap();
        assert!(!p.remember_page(Reopen::System));
    }
    assert_eq!(previous, fs::read(dir.0.join(SETTINGS)).unwrap());
    assert!(p.remember_page(Reopen::System));
    assert!(p.matches_grant());
    assert_eq!(read().unwrap().prefs.reopen, Reopen::System);
    let mut external = dir.open();
    external
        .save_rules(vec!["Private.exe".into()], || true)
        .unwrap();
    let changed = fs::read(dir.0.join(SETTINGS)).unwrap();
    assert!(!p.remember_page(Reopen::Overview));
    p.mark_missed_page();
    assert!(p.missed_page());
    assert!(!p.missed_page());
    assert_eq!(fs::read(dir.0.join(SETTINGS)).unwrap(), changed);
    assert!(read().is_none());
    let mut reopened = dir.open();
    assert_eq!(reopened.rules, ["Private.exe"]);
    assert!(reopened.save_rules(vec![], || false).is_err());
    assert!(!reopened.remember_page(Reopen::Overview));
    assert_eq!(fs::read(dir.0.join(SETTINGS)).unwrap(), changed);
}

#[test]
fn notification_import_and_rollback_require_independent_approval_to_enable() {
    use crate::preferences::Notifications;
    let dir = Fixture::new();
    let mut profile = dir.open();
    assert!(!profile.prefs.notifications.allowed());
    assert!(profile.save(profile.prefs, 10));
    let original = fs::read_to_string(dir.0.join(SETTINGS)).unwrap();
    assert!(!original.contains("notifications"));
    fs::create_dir_all(dir.old().parent().unwrap()).unwrap();
    let data = r#"{"reportInterval":25,"enableNotification":true,"doNotDisturb":false}"#;
    fs::write(dir.old(), data).unwrap();
    let preview = inspect(&dir.0).unwrap();
    assert!(profile.import(&preview, true, || false).is_err());
    assert_eq!(fs::read_to_string(dir.0.join(SETTINGS)).unwrap(), original);
    profile.import(&preview, false, || true).unwrap();
    let mut profile = dir.open();
    assert_eq!(profile.interval, 25);
    assert!(!profile.prefs.notifications.enabled);
    profile.undo(false, || true).unwrap();
    profile.import(&preview, true, || true).unwrap();
    let mut profile = dir.open();
    assert!(profile.prefs.notifications.allowed());
    profile.undo(false, || true).unwrap();
    assert_eq!(fs::read_to_string(dir.0.join(SETTINGS)).unwrap(), original);
    assert_eq!(fs::read_to_string(dir.old()).unwrap(), data);

    let active = Notifications {
        enabled: true,
        quiet: false,
    };
    let quiet = Notifications {
        quiet: true,
        ..active
    };
    assert!(profile.save_notifications(active, || true));
    fs::write(dir.old(), r#"{"doNotDisturb":true,"reportInterval":30}"#).unwrap();
    assert!(profile.import(&preview, true, || true).is_err());
    let preview = inspect(&dir.0).unwrap();
    profile.import(&preview, false, || true).unwrap();
    assert_eq!(dir.open().prefs.notifications, quiet);
    assert!(profile.undo(true, || false).is_err());
    assert_eq!(dir.open().prefs.notifications, quiet);
    profile.undo(false, || true).unwrap();
    assert_eq!(profile.interval, 10);
    assert_eq!(dir.open().prefs.notifications, quiet);
    assert!(profile.save_notifications(active, || true));
    profile.import(&preview, false, || true).unwrap();
    dir.open().undo(true, || true).unwrap();
    assert_eq!(dir.open().prefs.notifications, active);
}

#[test]
fn failed_notification_changes_hold_across_tray_reopen_without_clobbering_other_sessions() {
    use crate::preferences::Notifications;
    let dir = Fixture::new();
    let mut p = dir.open();
    let quiet = Notifications {
        enabled: true,
        quiet: true,
    };
    let active = Notifications {
        quiet: false,
        ..quiet
    };
    assert!(p.save_notifications(quiet, || true));
    let read = p.share_reader().unwrap();
    assert!(p.save_notifications(active, || true));
    assert!(read().unwrap().prefs.notifications.allowed());
    assert!(!p.save_notifications(quiet, || false));
    assert!(p.notices_muted());
    assert_eq!(dir.open().prefs.notifications, active);
    assert!(p.save(p.prefs, 15));
    assert!(p.notices_muted());
    let mut reopened = dir.open();
    reopened.revisions = p.revisions.clone();
    assert!(reopened.notices_muted());
    assert!(reopened.save_notifications(quiet, || true));
    assert!(!reopened.notices_muted());
    assert!(!read().unwrap().prefs.notifications.allowed());
    assert!(!p.save_notifications(active, || true));
    assert!(reopened.notices_muted());
    assert_eq!(dir.open().prefs.notifications, quiet);
    assert_eq!(dir.open().interval, 15);
}

#[test]
fn cancelling_a_cadence_change_before_replace_preserves_both_intervals() {
    let dir = Fixture::new();
    let mut profile = dir.open();
    assert!(profile.save(profile.prefs, 10));
    let original = fs::read(dir.0.join(SETTINGS)).unwrap();
    let mut next = profile.prefs;
    next.screenshot.timed = true;
    next.screenshot.seconds = 45;
    assert!(!profile.save_if(next, 30, || dir.0.read_dir().unwrap().count() == 1));
    assert_eq!(fs::read(dir.0.join(SETTINGS)).unwrap(), original);
    assert!(profile.current());
    assert_eq!(dir.0.read_dir().unwrap().count(), 1);
    let mut other = dir.open();
    assert!(other.save(other.prefs, 60));
    assert!(!profile.save_if(next, 30, || true));
    assert_eq!(dir.open().interval, 60);
}

#[test]
fn a_cancelled_credential_check_keeps_the_resident_exclusions_unconfirmed() {
    let dir = Fixture::new();
    let profile = dir.open();
    profile.mark_rules_pending();
    let mut reopened = dir.open();
    reopened.revisions = profile.revisions.clone();
    assert!(reopened.rules_pending());
    assert!(!dir.0.join(SETTINGS).exists());
    reopened
        .save_rules(vec!["Writer.exe".into()], || true)
        .unwrap();
    assert!(!profile.rules_pending());
}
