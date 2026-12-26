use super::*;
use crate::inventory::{key_path, shortcut};
use msi::{
    Column, Insert,
    Value::{Int as I, Null as N},
};
fn s(v: impl Into<String>) -> Value {
    Value::Str(v.into())
}
fn key(name: &str, len: usize) -> Column {
    Column::build(name).primary_key().string(len)
}
fn text(name: &str, len: usize) -> Column {
    Column::build(name).string(len)
}
fn optional(name: &str, len: usize) -> Column {
    Column::build(name).nullable().string(len)
}
fn label(name: &str, len: usize) -> Column {
    Column::build(name).localizable().string(len)
}
fn small(name: &str) -> Column {
    Column::build(name).int16()
}
fn number(name: &str) -> Column {
    Column::build(name).nullable().int16()
}
fn data(name: &str) -> Column {
    Column::build(name).int32()
}
type Table = Package<Cursor<Vec<u8>>>;
fn table(pkg: &mut Table, name: &str, columns: Vec<Column>, rows: Vec<Vec<Value>>) -> Result<()> {
    pkg.create_table(name, columns)?;
    pkg.insert_rows(Insert::into(name).rows(rows))
}

pub(super) fn author(pkg: &mut Table, b: &Build) -> Result<()> {
    let title = format!("Neko Desktop 开发版 {}（未签名）", b.tag);
    let path = key_path(&b.tag);
    let short = &b.product[1..9];
    let properties = [
        ("ProductCode", &*b.product),
        ("ProductVersion", &*b.version),
        ("ProductName", &*title),
        ("ProductLanguage", "2052"),
        ("UpgradeCode", UPGRADE),
        ("Manufacturer", "Neko-NF"),
        ("NekoPayload", &*b.fingerprint),
        ("NekoRecipe", &*b.recipe),
        ("NekoGuard", &*b.guard_hash),
        ("NekoTag", &*b.tag),
        ("SecureCustomProperties", "NEKO_OLDER;NEKO_OTHER"),
        ("MSIRESTARTMANAGERCONTROL", "DisableShutdown"),
        ("ARPNOMODIFY", "1"),
        ("INSTALLLEVEL", "1"),
    ];
    table(
        pkg,
        "Property",
        vec![key("Property", 72), label("Value", 0)],
        properties
            .into_iter()
            .map(|(k, v)| vec![s(k), s(v)])
            .collect(),
    )?;
    table(
        pkg,
        "Directory",
        vec![
            key("Directory", 72),
            optional("Directory_Parent", 72),
            label("DefaultDir", 255),
        ],
        vec![
            vec![s("TARGETDIR"), N, s("SourceDir")],
            vec![s("LocalAppDataFolder"), s("TARGETDIR"), s(".")],
            vec![s("NekoPrograms"), s("LocalAppDataFolder"), s("Programs")],
            vec![
                s("NekoRoot"),
                s("NekoPrograms"),
                s(format!("NEKODEV|{APP}")),
            ],
            vec![
                s("NekoFolder"),
                s("NekoRoot"),
                s(format!("{short}|{}", b.tag)),
            ],
            vec![s("ProgramMenuFolder"), s("TARGETDIR"), s(".")],
        ],
    )?;
    table(
        pkg,
        "Feature",
        vec![
            key("Feature", 38),
            optional("Feature_Parent", 38),
            optional("Title", 64),
            optional("Description", 255),
            number("Display"),
            small("Level"),
            optional("Directory_", 72),
            small("Attributes"),
        ],
        vec![vec![
            s("Desktop"),
            N,
            s(APP),
            N,
            I(1),
            I(1),
            s("NekoFolder"),
            I(24),
        ]],
    )?;
    let mut components = Vec::new();
    let mut features = Vec::new();
    let mut registry = Vec::new();
    let mut files = Vec::new();
    for (index, (key, short, name)) in FILES.iter().enumerate() {
        let component = format!("Cmp{key}");
        let marker = format!("Owned{key}");
        let code = guid(&format!("{}:file:{name}", b.product));
        components.push(vec![
            s(&component),
            s(code),
            s("NekoFolder"),
            I(260),
            N,
            s(&marker),
        ]);
        features.push(vec![s("Desktop"), s(&component)]);
        registry.push(vec![
            s(&marker),
            I(1),
            s(&path),
            s(&marker),
            s(hex(&b.hashes[index])),
            s(&component),
        ]);
        files.push(vec![
            s(*key),
            s(&component),
            s(format!("{short}|{name}")),
            I(b.payload[index].len() as i32),
            N,
            N,
            I(16384),
            I(1 + index as i32),
        ]);
    }
    for (name, value) in [
        ("ShortcutHash", "[NekoShortcut]"),
        ("Inventory", "[NekoPayload]"),
        ("Recipe", "[NekoRecipe]"),
        ("Guard", "[NekoGuard]"),
        ("Owner", "[ProductCode]"),
        ("Location", "[NekoFolder]"),
        ("PackageVersion", "[ProductVersion]"),
    ] {
        registry.push(vec![
            s(name),
            I(1),
            s(&path),
            s(name),
            s(value),
            s("CmpNekoExe"),
        ]);
    }
    table(
        pkg,
        "Component",
        vec![
            key("Component", 72),
            optional("ComponentId", 38),
            text("Directory_", 72),
            small("Attributes"),
            optional("Condition", 255),
            optional("KeyPath", 72),
        ],
        components,
    )?;
    table(
        pkg,
        "FeatureComponents",
        vec![key("Feature_", 38), key("Component_", 72)],
        features,
    )?;
    table(
        pkg,
        "Registry",
        vec![
            key("Registry", 72),
            small("Root"),
            label("Key", 255),
            optional("Name", 255),
            optional("Value", 0),
            text("Component_", 72),
        ],
        registry,
    )?;
    table(
        pkg,
        "File",
        vec![
            key("File", 72),
            text("Component_", 72),
            label("FileName", 255),
            data("FileSize"),
            optional("Version", 72),
            optional("Language", 20),
            number("Attributes"),
            small("Sequence"),
        ],
        files,
    )?;
    table(
        pkg,
        "Media",
        vec![
            Column::build("DiskId").primary_key().int16(),
            small("LastSequence"),
            optional("DiskPrompt", 64),
            optional("Cabinet", 255),
            optional("VolumeLabel", 32),
            optional("Source", 72),
        ],
        vec![vec![
            I(1),
            I(FILES.len() as i32),
            N,
            s(format!("#{CAB}")),
            N,
            N,
        ]],
    )?;
    table(
        pkg,
        "Shortcut",
        vec![
            key("Shortcut", 72),
            text("Directory_", 72),
            label("Name", 128),
            text("Component_", 72),
            text("Target", 72),
            optional("Arguments", 255),
            optional("Description", 255),
            number("Hotkey"),
            optional("Icon_", 72),
            number("IconIndex"),
            number("ShowCmd"),
            optional("WkDir", 72),
            optional("DisplayResourceDLL", 255),
            number("DisplayResourceId"),
            optional("DescriptionResourceDLL", 255),
            number("DescriptionResourceId"),
        ],
        vec![vec![
            s("Menu"),
            s("ProgramMenuFolder"),
            s(format!("{short}|{}", shortcut(&b.tag))),
            s("CmpNekoExe"),
            s("[#NekoExe]"),
            N,
            s(APP),
            N,
            N,
            N,
            I(1),
            s("NekoFolder"),
            N,
            N,
            N,
            N,
        ]],
    )?;
    let version = |name: &str, len| Column::build(name).primary_key().nullable().string(len);
    table(
        pkg,
        "Upgrade",
        vec![
            key("UpgradeCode", 38),
            version("VersionMin", 20),
            version("VersionMax", 20),
            version("Language", 255),
            Column::build("Attributes").primary_key().int32(),
            optional("Remove", 255),
            text("ActionProperty", 72),
        ],
        vec![
            vec![s(UPGRADE), N, s(&b.version), N, I(0), N, s("NEKO_OLDER")],
            vec![s(UPGRADE), s(&b.version), N, N, I(258), N, s("NEKO_OTHER")],
        ],
    )?;
    table(
        pkg,
        "LaunchCondition",
        vec![key("Condition", 255), label("Description", 255)],
        vec![
            vec![s("NOT ALLUSERS"), s("请仅为当前用户安装。")],
            vec![s("VersionNT64"), s("请使用 64 位 Windows。")],
            vec![
                s("Installed OR NOT NEKO_OTHER"),
                s("已安装同一版本或更高版本。请先核对当前版本。"),
            ],
            vec![
                s("NOT RollbackDisabled AND NOT DISABLEROLLBACK"),
                s("系统已禁用安装回退，请先恢复后再试。"),
            ],
        ],
    )?;
    table(
        pkg,
        "Binary",
        vec![key("Name", 72), Column::build("Data").binary()],
        vec![vec![s("Guard"), Value::Binary]],
    )?;
    table(
        pkg,
        "CustomAction",
        vec![
            key("Action", 72),
            small("Type"),
            optional("Source", 72),
            optional("Target", 255),
            data_opt("ExtendedType"),
        ],
        vec![
            vec![s("RepairFiles"), I(51), s("REINSTALL"), s("ALL"), N],
            vec![s("InspectNeko"), I(1), s("Guard"), s("InspectNeko"), N],
            vec![s("VerifyChanges"), I(1), s("Guard"), s("VerifyChanges"), N],
            vec![s("CheckResult"), I(1), s("Guard"), s("CheckResult"), N],
            vec![s("ReportCleanup"), I(1), s("Guard"), s("ReportCleanup"), N],
            vec![
                s("VerifyInstalled"),
                I(1),
                s("Guard"),
                s("VerifyInstalled"),
                N,
            ],
        ],
    )?;
    let sequence = [
        ("FindRelatedProducts", 25),
        ("LaunchConditions", 100),
        ("ValidateProductID", 700),
        ("RepairFiles", 750),
        ("CostInitialize", 800),
        ("FileCost", 900),
        ("CostFinalize", 1000),
        ("InstallValidate", 1400),
        ("InspectNeko", 1450),
        ("InstallInitialize", 1500),
        ("ProcessComponents", 1600),
        ("UnpublishFeatures", 1800),
        ("RemoveRegistryValues", 2600),
        ("RemoveShortcuts", 3200),
        ("RemoveFiles", 3500),
        ("InstallFiles", 4000),
        ("CreateShortcuts", 4500),
        ("InstallExecute", 4700),
        ("VerifyInstalled", 4800),
        ("WriteRegistryValues", 5000),
        ("RegisterUser", 6000),
        ("RegisterProduct", 6100),
        ("PublishFeatures", 6300),
        ("PublishProduct", 6400),
        ("InstallExecuteAgain", 6500),
        ("VerifyChanges", 6550),
        ("InstallFinalize", 6600),
        // Only retire the old, separately registered tree after the new
        // transaction commits. A late cleanup error can leave two versions.
        ("RemoveExistingProducts", 6700),
        ("CheckResult", 6800),
        ("ReportCleanup", -3),
    ];
    table(
        pkg,
        "InstallExecuteSequence",
        vec![
            key("Action", 72),
            optional("Condition", 255),
            number("Sequence"),
        ],
        sequence
            .into_iter()
            .map(|(name, n)| {
                let condition = if name == "RepairFiles" {
                    s("Installed AND NOT REMOVE AND NOT UPGRADINGPRODUCTCODE")
                } else if name == "ReportCleanup" {
                    s("NEKO_OLDER AND NOT NekoResultChecked")
                } else {
                    N
                };
                vec![s(name), condition, I(n)]
            })
            .collect(),
    )?;
    Ok(())
}
fn data_opt(name: &str) -> Column {
    Column::build(name).nullable().int32()
}
