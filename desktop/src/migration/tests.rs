use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("neko-import-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn put(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let file = self.0.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, content).unwrap();
        file
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const V2: &str = "Neko Next Electron/profile.v1.json";
const V1: &str = "neko-status-desktop/neko-config.json";

#[test]
fn only_an_explicit_default_or_local_family_can_replace_the_current_font() {
    use crate::preferences::UiFont;
    let dir = Fixture::new();
    let family = UiFont::try_from("Microsoft YaHei".to_string()).unwrap();
    assert!(family.matches("雅黑") && family.matches("yahei"));
    let current = Preferences {
        font: UiFont::try_from("Noto Sans SC".to_string()).unwrap(),
        ..Preferences::default()
    };
    let preview = |raw: &str| {
        dir.put(V1, format!(r#"{{"uiFont":{raw},"themeMode":"dark"}}"#));
        inspect_with_fonts(&dir.0, &[family]).unwrap()
    };
    for raw in [
        "null",
        "42",
        "false",
        r#""\u202e继承""#,
        r#""../file""#,
        r#""@微软雅黑""#,
        r#"" Microsoft YaHei""#,
        r#""A\u0000B""#,
        &format!(r#""{}""#, "N".repeat(97)),
    ] {
        let bad = preview(raw);
        assert_eq!(bad.ignored, ["界面字体"]);
        assert_eq!(bad.portable.apply(current).font, current.font);
    }
    let missing = preview(r#""Not Installed""#);
    assert_eq!(missing.ignored, ["界面字体（本机不可用）"]);
    assert_eq!(missing.portable.apply(current).font, current.font);
    assert!(missing.current());
    for input in [
        r#""微软雅黑""#,
        r#""Microsoft YaHei""#,
        r#""MICROSOFT YAHEI""#,
    ] {
        let approved = preview(input);
        assert_eq!(approved.portable.apply(current).font, family);
        assert!(approved.current());
    }
    let reset = preview(r#""""#);
    assert_eq!(reset.portable.apply(current).font, UiFont::default());
    dir.put(V1, r#"{"themeMode":"dark"}"#);
    assert!(!reset.current());
    let absent = inspect(&dir.0).unwrap();
    assert_eq!(absent.portable.apply(current).font, current.font);
    assert!(absent.ignored.is_empty());
}

#[test]
fn only_exact_legacy_scale_values_override_the_current_preference() {
    let dir = Fixture::new();
    let current = Preferences {
        scale: crate::preferences::UiScale::try_from(125).unwrap(),
        ..Preferences::default()
    };
    for source in [
        "null", r#""100""#, "100.0", "-90", "0", "50", "145", "201", "300", "true",
    ] {
        dir.put(V1, format!(r#"{{"themeMode":"light","uiScale":{source}}}"#));
        let preview = inspect(&dir.0).unwrap();
        assert_eq!(preview.ignored, ["界面缩放"]);
        assert_eq!(preview.portable.apply(current).scale, current.scale);
    }
    dir.put(V1, r#"{"uiScale":100}"#);
    assert_eq!(
        inspect(&dir.0)
            .unwrap()
            .portable
            .apply(current)
            .scale
            .percent(),
        100
    );
    dir.put(V1, r#"{"themeMode":"dark"}"#);
    let missing = inspect(&dir.0).unwrap();
    assert!(missing.ignored.is_empty());
    assert_eq!(missing.portable.apply(current).scale, current.scale);
}

#[test]
fn screenshot_migration_never_uses_legacy_capture_or_stale_manual_flags() {
    let fixture = Fixture::new();
    let parse = |raw: &str| {
        fixture.put(
            V1,
            format!(r#"{{"reportInterval":15,"enableScreenshot":true,{raw}}}"#),
        );
        inspect(&fixture.0).unwrap()
    };
    for input in [
        r#""screenshotMode":"manual","syncScreenshotInterval":false,"screenshotInterval":30"#,
        r#""screenshotMode":"interval","syncScreenshotInterval":true"#,
        r#""screenshotMode":"auto","syncScreenshotInterval":false"#,
        r#""screenshotMode":"interval","screenshotInterval":9"#,
        r#""screenshotMode":"interval","screenshotInterval":4294967296"#,
        r#""screenshotInterval":60"#,
        r#""syncScreenshotInterval":"false""#,
    ] {
        let preview = parse(input);
        assert_eq!(preview.portable.screenshot, None);
        assert_eq!(preview.ignored.len(), 1);
    }
    for (input, expected, timed) in [
        (r#""syncScreenshotInterval":false"#, 60, true),
        (
            r#""screenshotMode":"interval","screenshotInterval":4294967295"#,
            u32::MAX,
            true,
        ),
        (
            r#""screenshotMode":"auto","screenshotInterval":3600"#,
            3600,
            false,
        ),
    ] {
        let preview = parse(input);
        assert!(preview.ignored.is_empty());
        let pref = preview.portable.screenshot.unwrap();
        assert_eq!(pref.seconds, expected);
        assert_eq!(pref.timed, timed);
    }
}
const V2_DATA: &str = r#"{
    "version":1,
    "prefs":{"theme":"dark","reduced":true,"channel":"beta","interval":30},
    "endpoint":"https://synthetic.invalid","protectedKey":"synthetic",
    "migration":null,"excluded":["Notes.exe"]
}"#;

#[test]
fn only_portable_settings_survive_and_original_bytes_stay_untouched() {
    let fixture = Fixture::new();
    let file = fixture.put(V2, V2_DATA);
    fixture.put(
        &format!("{V2}.bak"),
        V2_DATA.replace("Notes.exe", "Retired.exe"),
    );
    let review = sources::list(&fixture.0).unwrap()[0].preview().unwrap();
    assert_eq!(review.source, SOURCES[0].1[0]);
    assert_eq!(review.portable.theme, Some(Mode::Dark));
    assert_eq!(review.portable.reduced, Some(true));
    assert_eq!(review.interval, Some(30));
    assert_eq!(review.rules, ["Notes.exe"]);
    assert!(review.current());
    assert!(fs::read_to_string(file).unwrap() == V2_DATA);

    // Changes even to ignored data invalidate an open confirmation.
    fixture.put(V2, V2_DATA.replace("synthetic.invalid", "other.invalid"));
    assert!(!review.current());
    fixture.put(
        V2,
        V2_DATA.replace("\"version\":1", "\"version\":1,\"extra\":0"),
    );
    assert!(sources::list(&fixture.0).unwrap()[0].preview().is_err());
}

#[test]
fn legacy_merges_first_spelling_and_backup_expires_when_a_primary_appears() {
    let fixture = Fixture::new();
    fixture.put(
        &format!("{V1}.bak"),
        r#"{
        "themeMode":"auto","closeAction":"unsafe","reportInterval":"30","deviceKey":"synthetic",
        "privacyRules":["NOTES.exe","日记.exe","notes.exe"],
        "misc":[{"ignored":"[,\",},]"},{"ignored":0}]
    }"#,
    );
    let review = inspect(&fixture.0).unwrap();
    assert_eq!(review.source, SOURCES[1].1[1]);
    assert_eq!(review.portable.theme, Some(Mode::Scheduled));
    assert_eq!(
        review.portable.night,
        Some(crate::preferences::Night {
            start: 1080,
            end: 420
        })
    );
    assert_eq!(review.ignored, ["关闭方式", "上报间隔"]);
    assert_eq!(review.interval, None);
    assert_eq!(review.rules, ["NOTES.exe", "日记.exe"]);
    assert_eq!(
        review.merged_rules(&["Notes.exe".into()]).unwrap(),
        ["Notes.exe", "日记.exe"]
    );
    let full = (0..64).map(|i| format!("{i}.exe")).collect::<Vec<_>>();
    assert!(review.merged_rules(&full).is_err());
    assert!(review.current());
    fixture.put(V1, "{");
    assert!(!review.current());
    let choices = sources::list(&fixture.0).unwrap();
    assert!(choices[0].preview().is_err());
    let review = choices[1].preview().unwrap();
    fixture.put(V1, r#"{"reportInterval":120}"#);
    assert!(!review.current());
    assert_eq!(
        sources::list(&fixture.0).unwrap()[0]
            .preview()
            .unwrap()
            .interval,
        Some(120)
    );
}

#[test]
fn v1_previews_only_unambiguous_executable_names_and_leaves_the_source_untouched() {
    let fixture = Fixture::new();
    let raw = r#"{"privacyRules":["\"C:\\Program Files\\Notes.EXE\"","D:/Tools/notes.exe","手帐","'Player.exe'"]}"#;
    fixture.put(V1, raw);
    let review = inspect(&fixture.0).unwrap();
    assert_eq!(review.rules, ["Notes.EXE", "手帐.exe", "Player.exe"]);
    assert_eq!(std::fs::read_to_string(fixture.0.join(V1)).unwrap(), raw);
    assert!(review.current());
    for value in [
        "C:/archive.exe/other.exe",
        "C:/app.exe /run",
        "item.exe.old.exe",
        "app.exe --send",
        "C:/foo.lnk",
        "C:/../app.exe",
        r"\\host\share\tool.exe",
        r"C:relative.exe",
        "C:/hidden\u{200d}/app.exe",
        "../app.exe",
        "a.exe:app.exe",
        "C:/old/CON.exe",
        "'app.exe",
        "app.exe\n",
        "bad name",
        "",
    ] {
        let data = serde_json::json!({"themeMode":"light","privacyRules":["ok.exe",value]});
        let Err(reason) = parse::settings(data.to_string().as_bytes(), false) else {
            panic!("ambiguous rules must block the whole import");
        };
        assert!(reason.contains("核对旧名单"));
        assert!(!reason.contains("ok.exe"));
    }
    for value in ["D:/Tools/Notes.exe", "Notes"] {
        let bytes = V2_DATA.replace("Notes.exe", value);
        assert!(parse::settings(bytes.as_bytes(), true).is_err());
    }
}

#[test]
fn ambiguity_bad_rules_invalid_utf8_and_oversize_never_fall_back() {
    let fixture = Fixture::new();
    fixture.put(&format!("{V1}.bak"), r#"{"themeMode":"light"}"#);
    for data in [
        br#"{"themeMode":"light","ignored":{"a":1,"\u0061":0}}"#.as_slice(),
        br#"{"privacyRules":["ok.exe","bad/path.exe"]}"#,
        br#"{"privacyRules":["\ud800.exe"]}"#,
        br#"{"privacyRules":null}"#,
        br#"{"themeMode":"light"} {}"#,
        br#"{"themeMode":_,}"#,
        br#"[]"#,
        br#"{}"#,
        b"\xff",
    ] {
        fixture.put(V1, data);
        assert!(sources::list(&fixture.0).unwrap()[0].preview().is_err());
    }
    fixture.put(V1, vec![b' '; LEGACY + 1]);
    assert!(sources::list(&fixture.0).unwrap()[0].preview().is_err());
    fixture.put(V2, vec![b' '; PROFILE + 1]);
    assert!(sources::list(&fixture.0).unwrap()[0].preview().is_err());
    assert!(parse::settings("[".repeat(129).as_bytes(), false).is_err());
    assert!(parse::settings(",".repeat(65_537).as_bytes(), false).is_err());
}

#[cfg(unix)]
#[test]
fn linked_file_or_directory_is_not_an_import_source() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let target = fixture.put("elsewhere/source", V2_DATA);
    let path = fixture.0.join(V2);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    symlink(&target, &path).unwrap();
    assert!(inspect(&fixture.0).is_err());
    let fixture = Fixture::new();
    let target = fixture.put("elsewhere/profile.v1.json", V2_DATA);
    symlink(
        target.parent().unwrap(),
        fixture.0.join("Neko Next Electron"),
    )
    .unwrap();
    assert!(inspect(&fixture.0).is_err());
}

#[test]
fn ambiguous_or_incomplete_primary_never_selects_a_backup_implicitly() {
    let fixture = Fixture::new();
    fixture.put(&format!("{V2}.bak"), V2_DATA);
    for damaged in [format!("{V2_DATA} {{}}"), "{\"version\":".to_owned()] {
        fixture.put(V2, damaged);
        let choices = sources::list(&fixture.0).unwrap();
        assert_eq!(choices.len(), 2);
        assert!(!choices[0].backup);
        assert!(choices[0].preview().is_err());
        assert!(choices[1].backup);
        let backup = choices[1].preview().unwrap();
        assert_eq!(backup.source, SOURCES[0].1[1]);
        assert!(backup.current());
    }
}

#[test]
fn every_existing_slot_can_be_reviewed_in_isolation() {
    let fixture = Fixture::new();
    for (index, (folder, _)) in SOURCES.iter().enumerate() {
        for (copy, suffix) in ["", ".bak"].iter().enumerate() {
            let slot = index * 2 + copy;
            if index == 0 {
                fixture.put(
                    &format!("{V2}{suffix}"),
                    V2_DATA.replace("Notes", &slot.to_string()),
                );
            } else {
                fixture.put(
                    &format!("{folder}/neko-config.json{suffix}"),
                    format!(r#"{{"privacyRules":["{slot}.exe"],"deviceKey":"unused"}}"#),
                );
            }
        }
    }
    let choices = sources::list(&fixture.0).unwrap();
    assert_eq!(choices.len(), MAX_SOURCES);
    let checks = std::cell::Cell::new(0);
    assert!(
        sources::list_while(&fixture.0, || {
            checks.set(checks.get() + 1);
            checks.get() < 3
        })
        .is_err()
    );
    assert_eq!(checks.replace(0), 3);
    assert!(
        choices
            .last()
            .unwrap()
            .preview_while(&[], || {
                checks.set(checks.get() + 1);
                checks.get() <= 4
            })
            .is_err()
    );
    assert_eq!(checks.get(), 5);
    for (slot, source) in choices.into_iter().enumerate() {
        assert_eq!(source.label, SOURCES[slot / 2].1[slot % 2]);
        assert_eq!(source.backup, slot % 2 == 1);
        assert!(source.modified.is_some());
        let review = source.preview().unwrap();
        assert_eq!(review.source, source.label);
        assert_eq!(review.rules, [format!("{slot}.exe")]);
        assert_eq!(review.interval, (slot < 2).then_some(30));
        assert!(review.current());
    }
}

#[test]
fn listing_never_enters_dev_agent_or_quarantine_folders() {
    let fixture = Fixture::new();
    for name in [
        "Neko Next Electron Dev/profile.v1.json",
        "NekoStatus Dev/neko-config.json",
        "NekoStatus/presence-agent/profile.v1.json",
        "legacy/neko-config.json",
        "neko-status-desktop/neko-config.json.corrupt-123",
        "Neko Next Electron/profile.v1.json.tmp",
    ] {
        fixture.put(name, V2_DATA);
    }
    assert!(sources::list(&fixture.0).is_err());
    fixture.put(
        "Neko Status/neko-config.json.bak",
        r#"{"reportInterval":41}"#,
    );
    let choices = sources::list(&fixture.0).unwrap();
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].label, SOURCES[3].1[1]);
}

#[test]
fn replaced_sources_and_edits_with_restored_timestamps_expire_the_review() {
    let fixture = Fixture::new();
    let path = fixture.put(V2, V2_DATA);
    fixture.put(V1, r#"{"themeMode":"light"}"#);
    let choices = sources::list(&fixture.0).unwrap();
    let v2 = choices[0].preview().unwrap();
    let v1 = choices[1].preview().unwrap();
    let timestamp = choices[0].modified.unwrap();
    let restore_time = || {
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(timestamp)
            .unwrap();
    };
    // Same byte length and timestamp, only an ignored endpoint changed.
    fixture.put(
        V2,
        V2_DATA.replace("synthetic.invalid", "different.invalid"),
    );
    restore_time();
    assert!(!v2.current());
    assert!(!v1.current());
    // A different file with the original bytes and time is still stale.
    fs::rename(&path, fixture.0.join("previous")).unwrap();
    fixture.put(V2, V2_DATA);
    restore_time();
    assert!(choices[0].preview().is_err());
    assert!(!v2.current());
    assert!(!v1.current());
}

#[test]
fn hard_links_are_not_sources_and_do_not_hide_other_candidates() {
    let fixture = Fixture::new();
    let file = fixture.put(V2, V2_DATA);
    let review = inspect(&fixture.0).unwrap();
    fs::hard_link(file, fixture.0.join("other-name")).unwrap();
    assert!(!review.current());
    assert!(sources::list(&fixture.0).is_err());
    fixture.put(V1, r#"{"themeMode":"dark"}"#);
    let choices = sources::list(&fixture.0).unwrap();
    assert_eq!(choices.len(), 1);
    assert_eq!(
        choices[0].preview().unwrap().portable.theme,
        Some(Mode::Dark)
    );
}

#[cfg(windows)]
#[test]
fn the_confirmation_guard_locks_only_while_committing() {
    let fixture = Fixture::new();
    let file = fixture.put(V2, V2_DATA);
    let review = inspect(&fixture.0).unwrap();
    let writable = || OpenOptions::new().write(true).open(&file).is_ok();
    assert!(writable());
    let pin = review.pin().unwrap();
    assert!(review.current());
    assert!(!writable());
    assert!(fs::rename(&file, fixture.0.join("moved")).is_err());
    drop(pin);
    assert!(writable());
}

// Windows denies reads through another handle while an exclusive byte-range
// lock is held. An unrelated backup must still be independently selectable.
#[cfg(windows)]
#[test]
fn locked_contents_only_block_the_selected_file() {
    let fixture = Fixture::new();
    let path = fixture.put(V2, V2_DATA);
    fixture.put(&format!("{V2}.bak"), V2_DATA);
    let guard = std::fs::File::open(path).unwrap();
    guard.try_lock().unwrap();
    let choices = sources::list(&fixture.0).unwrap();
    assert_eq!(choices.len(), 2);
    assert!(choices[0].preview().is_err());
    let review = choices[1].preview().unwrap();
    assert!(review.current());
    guard.unlock().unwrap();
    assert!(!review.current());
    assert!(choices[0].preview().is_ok());
}

#[test]
fn only_explicit_v1_page_restore_maps_known_local_destinations() {
    use crate::preferences::{Layout, Reopen};
    let dir = Fixture::new();
    let parse = |fields: &str| {
        dir.put(V1, format!(r#"{{"themeMode":"dark",{fields}}}"#));
        inspect(&dir.0).unwrap()
    };
    let enabled = Preferences {
        reopen: Reopen::System,
        layout: Layout::Sidebar,
        ..Preferences::default()
    };
    for fields in [
        r#""lastPage":"page-device-status""#,
        r#""restoreLastState":"true","lastPage":"mainDashboardArea""#,
        r#""restoreLastState":1"#,
        r#""restoreLastState":null"#,
    ] {
        let preview = parse(fields);
        assert_eq!(preview.portable.reopen, None);
        assert_eq!(preview.portable.apply(enabled).reopen, enabled.reopen);
        assert_eq!(
            preview.portable.apply(Preferences::default()).reopen,
            Reopen::Off
        );
    }
    let disabled = parse(r#""restoreLastState":false,"lastPage":"page-device-status""#);
    assert_eq!(disabled.portable.apply(enabled).reopen, Reopen::Off);
    for (name, page, skipped) in [
        ("mainDashboardArea", Reopen::Overview, false),
        ("page-device-status", Reopen::System, false),
        ("page-account", Reopen::Overview, true),
        ("page-screenshot", Reopen::Overview, true),
        ("page-settings", Reopen::Overview, true),
        ("page-activity", Reopen::Overview, true),
        ("page-services", Reopen::Overview, true),
        ("consoleArea", Reopen::Overview, true),
        ("page-stream", Reopen::Overview, true),
        ("page-update", Reopen::Overview, true),
        ("page-about", Reopen::Overview, true),
        ("page-announcement", Reopen::Overview, true),
        ("page-ui-lab", Reopen::Overview, true),
        ("https://fixture.invalid", Reopen::Overview, true),
    ] {
        let preview = parse(&format!(r#""restoreLastState":true,"lastPage":"{name}""#));
        assert_eq!(preview.portable.reopen, Some(page));
        assert_eq!(preview.portable.apply(enabled).layout, Layout::Sidebar);
        assert_eq!(!preview.ignored.is_empty(), skipped);
    }
}

#[test]
fn only_literal_v1_notification_flags_migrate_and_missing_fields_preserve_local_choices() {
    use crate::preferences::Notifications;
    let fixture = Fixture::new();
    let current = Preferences {
        notifications: Notifications {
            enabled: true,
            quiet: true,
        },
        ..Preferences::default()
    };
    fixture.put(
        V1,
        r#"{"themeMode":"dark","enableNotification":1,"doNotDisturb":"false","notificationsEnabled":true}"#,
    );
    let review = inspect(&fixture.0).unwrap();
    assert_eq!(review.ignored, ["系统推送通知", "勿扰模式"]);
    assert_eq!(
        review.portable.apply(current).notifications,
        current.notifications
    );

    fixture.put(V1, r#"{"enableNotification":false}"#);
    let changed = inspect(&fixture.0).unwrap().portable.apply(current);
    assert!(!changed.notifications.enabled);
    assert!(changed.notifications.quiet);
    fixture.put(V1, r#"{"doNotDisturb":false}"#);
    let proposed = inspect(&fixture.0).unwrap().portable.apply(current);
    assert!(proposed.notifications.allowed());
    assert!(
        !proposed
            .notifications
            .reviewed(current.notifications, false)
            .allowed()
    );

    let other = Fixture::new();
    other.put(V2, V2_DATA);
    let review = inspect(&other.0).unwrap();
    assert_eq!(
        review.portable.apply(current).notifications,
        current.notifications
    );
}
