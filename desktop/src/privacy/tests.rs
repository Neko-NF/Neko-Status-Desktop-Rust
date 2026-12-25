use super::*;

#[test]
fn unavailable_and_excluded_are_distinct_and_off_stays_off() {
    let rules = ["NOTES.exe".into()];
    let notes = trial(1, true, true, &rules);
    assert_eq!((notes.app, notes.screen), ("已排除", "已排除"));
    assert!(notes.cells.is_none());
    assert_eq!(trial(1, false, true, &rules).app, "未开启");
    assert_eq!(trial(1, true, false, &[]).app, "周末清单 · 便笺");
    let untitled = trial(2, true, true, &rules);
    assert_eq!(untitled.app, "无有效标题");
    assert!(untitled.cells.is_some());
    let unknown = trial(3, true, false, &rules);
    assert_eq!((unknown.app, unknown.screen), ("无法识别", "未开启"));
    assert!(unknown.cells.is_none());
    assert_ne!(trial(0, false, true, &rules).cells, untitled.cells);
}

#[test]
fn unicode_exclusions_precede_either_observation() {
    for (rule, name) in [("Σ.exe", "ς.EXE"), ("É.exe", "e\u{301}.exe")] {
        let selection: Choice<()> = choose(
            Some(name),
            &[rule.into()],
            AppMode::WithTitle,
            || panic!("caption must not be read"),
            Some(|| panic!("screen must not be read")),
        );
        assert!(selection.app == Err(Skip::Excluded));
        assert!(selection.screen == Err(Skip::Excluded));
    }
    assert!(valid_rules(&["Σ.exe".into(), "ς.exe".into()]));
    assert!(!valid_rules(&["Notes.exe".into(), "notes.EXE".into()]));
    assert!(!valid_rules(
        &(0..65).map(|i| format!("{i}.exe")).collect::<Vec<_>>()
    ));
    for bad in [
        " .exe",
        ".exe",
        "A\u{200d}.exe",
        "A\u{fe0f}.exe",
        "N*.exe",
        "a/b.exe",
        "a\\b.exe",
        "a\u{0085}b.exe",
    ] {
        assert!(!valid_rule(bad));
        assert!(trial(0, true, true, &[bad.into()]).cells.is_none());
    }
    assert!(valid_rule(&format!("{}.exe", "🐈".repeat(62))));
    assert!(!valid_rule(&format!("{}a.exe", "🐈".repeat(62))));
}

#[test]
fn invalid_caption_is_omitted_but_a_failed_read_blocks_the_image() {
    for title in [
        " __NEKO_MÉTA__ ",
        "__ＮＥＫＯ_meta__",
        "隐\u{200b}身模式",
        "\u{301}",
        "\nunsafe",
        "  ",
    ] {
        assert!(!shareable_title(title));
    }
    assert!(shareable_title(&"字".repeat(191)));
    assert!(!shareable_title(&"🐈".repeat(96)));
    let choice: Choice<()> = choose(
        Some("Editor.exe"),
        &[],
        AppMode::WithTitle,
        || None,
        Some(|| panic!("screen must not be read")),
    );
    assert!(choice.screen == Err(Skip::Unavailable));
}
