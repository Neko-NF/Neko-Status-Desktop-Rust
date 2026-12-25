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
    let review = inspect(&fixture.0).unwrap();
    assert_eq!(review.source, SOURCES[0].1[0]);
    assert_eq!(review.appearance.theme, Some(Mode::Dark));
    assert_eq!(review.appearance.reduced, Some(true));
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
    assert!(inspect(&fixture.0).is_err());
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
    assert_eq!(review.appearance.theme, Some(Mode::Scheduled));
    assert_eq!(
        review.appearance.night,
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
    let review = inspect(&fixture.0).unwrap();
    fixture.put(V1, r#"{"reportInterval":120}"#);
    assert!(!review.current());
    assert_eq!(inspect(&fixture.0).unwrap().interval, Some(120));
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
        assert!(inspect(&fixture.0).is_err());
    }
    fixture.put(V1, vec![b' '; LEGACY + 1]);
    assert!(inspect(&fixture.0).is_err());
    fixture.put(V2, vec![b' '; PROFILE + 1]);
    assert!(inspect(&fixture.0).is_err());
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
fn ambiguous_v2_root_cannot_fall_back_to_older_rules() {
    let fixture = Fixture::new();
    fixture.put(&format!("{V2}.bak"), V2_DATA);
    fixture.put(V2, format!("{V2_DATA} {{}}"));
    assert!(inspect(&fixture.0).is_err());
    fixture.put(V2, "{\"version\":");
    assert_eq!(inspect(&fixture.0).unwrap().source, SOURCES[0].1[1]);
}
