use super::*;

#[test]
fn only_ordered_development_builds_share_an_upgrade_family() {
    for rejected in [
        "v1.0.0",
        "1.0.0-dev.1",
        "v1.0.0-rc.1",
        "v1.0.0-dev.0",
        "v01.0.0-dev.1",
        "v0.0.256-dev.1",
        "v0.0.0-dev.256",
        "v0.0.0-dev.1\n",
        "v1.0.0-dev.2\\a",
    ] {
        assert!(version(rejected).is_none(), "{rejected}");
    }
    let last = version("v1.2.3-dev.255").unwrap();
    assert!(last < version("v1.2.4-dev.1").unwrap());
    assert!(last > version("v1.2.3-dev.9").unwrap());
    assert_eq!(
        version("v255.255.255-dev.255").unwrap().to_string(),
        "255.255.65535"
    );
}

#[test]
fn retire_the_old_tree_only_after_the_verified_install_commits() -> Result<()> {
    let tag = "v1.2.3-dev.4";
    let sample = Build {
        tag: tag.into(),
        version: version(tag).unwrap().to_string(),
        product: inventory::product_code(tag, "synthetic", "recipe", "dll"),
        package: id("package"),
        payload: vec![vec![0u8; 1]; FILES.len()],
        hashes: vec![[0; 32]; FILES.len()],
        fingerprint: "synthetic".into(),
        recipe: "recipe".into(),
        guard_hash: "dll".into(),
        guard: vec![0],
    };
    for (payload, recipe, guard) in [
        ("changed", "recipe", "dll"),
        ("synthetic", "changed", "dll"),
        ("synthetic", "recipe", "changed"),
    ] {
        assert_ne!(
            sample.product,
            inventory::product_code(tag, payload, recipe, guard)
        );
    }
    let mut pkg = Package::open(Cursor::new(sample.render()?))?;
    let sequence: std::collections::HashMap<_, _> = pkg
        .select_rows(Select::table("InstallExecuteSequence"))?
        .map(|row| {
            (
                row["Action"].as_str().unwrap().to_owned(),
                row["Sequence"].as_int().unwrap(),
            )
        })
        .collect();
    let order = [
        "InspectNeko",
        "InstallInitialize",
        "InstallFiles",
        "InstallExecute",
        "VerifyInstalled",
        "WriteRegistryValues",
        "InstallExecuteAgain",
        "VerifyChanges",
        "InstallFinalize",
        "RemoveExistingProducts",
        "CheckResult",
    ];
    assert!(
        order
            .windows(2)
            .all(|pair| sequence[pair[0]] < sequence[pair[1]])
    );
    for row in pkg.select_rows(Select::table("Registry"))? {
        assert_eq!(row["Root"].as_int(), Some(1));
        assert_eq!(row["Key"].as_str(), Some(inventory::key_path(tag).as_str()));
    }
    Ok(())
}
