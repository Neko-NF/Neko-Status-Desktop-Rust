use cab::{Cabinet, CabinetBuilder, CompressionType};
use msi::{CodePage, LanguageId, Package, PackageType, Select, Value};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Cursor, Read, Seek, Write},
    path::{Path, PathBuf},
};
use time::{Date, Month};
use uuid::Uuid;
#[path = "../inventory.rs"]
mod inventory;
mod source;
mod tables;
use inventory::{APP, FILES, LIMIT, UPGRADE, digest, fingerprint, guid, hex, id, version};

const CAB: &str = "Payload.cab";
const GUARD: &str = "Binary.Guard";
type Result<T> = io::Result<T>;
fn fail(reason: &str) -> io::Error {
    io::Error::other(reason.to_owned())
}
fn require(test: bool, reason: &str) -> Result<()> {
    if test { Ok(()) } else { Err(fail(reason)) }
}

struct Build {
    tag: String,
    version: String,
    product: String,
    package: Uuid,
    payload: Vec<Vec<u8>>,
    hashes: Vec<[u8; 32]>,
    fingerprint: String,
    recipe: String,
    guard_hash: String,
    guard: Vec<u8>,
}

fn members<'a>(dir: &Path, names: impl IntoIterator<Item = &'a str>) -> Result<()> {
    plain(dir, None)?;
    let files = fs::read_dir(dir)?
        .map(|entry| entry.map(|item| item.file_name()))
        .collect::<Result<std::collections::BTreeSet<_>>>()?;
    require(
        files == names.into_iter().map(std::ffi::OsString::from).collect(),
        "unexpected candidate files",
    )
}

fn plain(path: &Path, maximum: Option<u64>) -> Result<()> {
    require(
        path.is_absolute()
            && !path
                .components()
                .any(|p| matches!(p, std::path::Component::ParentDir)),
        "ambiguous candidate path",
    )?;
    for item in path.ancestors() {
        let meta = item.symlink_metadata()?;
        require(!meta.file_type().is_symlink(), "linked input")?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            require(meta.file_attributes() & 0x400 == 0, "reparse point")?;
        }
        if let Some(limit) = maximum.filter(|_| item == path) {
            require(
                meta.is_file() && meta.len() > 0 && meta.len() <= limit,
                "input is not a bounded ordinary file",
            )?;
        } else {
            require(meta.is_dir(), "invalid parent")?;
        }
    }
    Ok(())
}

fn regular(path: &Path, limit: u64) -> Result<Vec<u8>> {
    plain(path, Some(limit))?;
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    require(
        !bytes.is_empty() && bytes.len() as u64 <= limit,
        "size changed",
    )?;
    Ok(bytes)
}
fn pe(data: &[u8], dll: bool) -> Result<()> {
    require(
        data.len() > 0x40 && data.starts_with(b"MZ"),
        "invalid DOS header",
    )?;
    let start = u32::from_le_bytes(data[60..64].try_into().unwrap()) as usize;
    let header = data
        .get(start..)
        .filter(|d| d.len() >= 176)
        .ok_or_else(|| fail("invalid PE header"))?;
    let flags = u16::from_le_bytes([header[22], header[23]]);
    require(
        header.starts_with(b"PE\0\0\x64\x86")
            && header[24..26] == [11, 2]
            && u16::from_le_bytes([header[20], header[21]]) >= 152
            && header[168..176] == [0; 8]
            && flags & 2 != 0
            && (flags & 0x2000 != 0) == dll
            && (dll || header[92..94] == [2, 0]),
        "expected unsigned x64 DLL or unsigned x64 Windows GUI",
    )?;
    Ok(())
}
impl Build {
    fn load(input: &Path, tag: &str, guard_path: &Path) -> Result<Self> {
        require(
            input.is_absolute() && guard_path.is_absolute(),
            "use absolute paths",
        )?;
        let version = version(tag)
            .ok_or_else(|| fail("only vX.Y.Z-dev.N is supported, each field 0–255, N > 0"))?
            .to_string();
        members(input, FILES.map(|(_, _, name)| name))?;
        let mut total = 0u64;
        let mut payload = Vec::new();
        let mut hashes = Vec::new();
        for (i, (_, _, name)) in FILES.iter().enumerate() {
            let bytes = regular(&input.join(name), LIMIT - total)?;
            total += bytes.len() as u64;
            if i == 0 {
                pe(&bytes, false)?;
            } else {
                let s =
                    std::str::from_utf8(&bytes).map_err(|_| fail("text member is not UTF-8"))?;
                require(
                    !s.trim().is_empty() && !s.contains('\0'),
                    "invalid text member",
                )?;
                if *name == "DISTRIBUTION.txt" {
                    require(
                        s.contains("禁止公开分发"),
                        "missing development distribution warning",
                    )?;
                }
                if *name == "THIRD-PARTY.txt" {
                    require(
                        s.starts_with("Neko Desktop / ")
                            && s.lines().nth(1).is_some_and(|line| {
                                line.starts_with("Cargo x86_64-pc-windows-msvc")
                            }),
                        "missing Windows notices",
                    )?;
                }
                if *name == "NOTES.md" {
                    require(
                        s.len() <= 60000
                            && s.contains("未签名")
                            && s.lines().next() == Some(format!("# Neko Desktop {tag}").as_str()),
                        "version mismatch",
                    )?;
                }
            }
            hashes.push(digest(bytes.as_slice())?);
            payload.push(bytes);
        }
        let fingerprint = fingerprint(&hashes)?;
        let guard = regular(guard_path, 16 * 1024 * 1024)?;
        pe(&guard, true)?;
        let guard_hash = hex(&digest(&guard[..])?);
        let mut recipe = Sha256::new();
        for bytes in [
            include_bytes!("main.rs").as_slice(),
            include_bytes!("source.rs").as_slice(),
            include_bytes!("tables.rs").as_slice(),
            include_bytes!("../inventory.rs").as_slice(),
            include_bytes!("../Cargo.toml").as_slice(),
            include_bytes!("../guard/Cargo.toml").as_slice(),
            include_bytes!("../Cargo.lock").as_slice(),
        ] {
            recipe.update(Sha256::digest(bytes));
        }
        let recipe = hex(&recipe.finalize());
        let product = inventory::product_code(tag, &fingerprint, &recipe, &guard_hash);
        let package = id(&format!("package:{product}"));
        Ok(Self {
            tag: tag.into(),
            version,
            product,
            package,
            payload,
            hashes,
            fingerprint,
            recipe,
            guard_hash,
            guard,
        })
    }
    fn cabinet(&self) -> Result<Vec<u8>> {
        let mut b = CabinetBuilder::new();
        let folder = b.add_folder(CompressionType::MsZip);
        let date = Date::from_calendar_date(2020, Month::January, 1)
            .unwrap()
            .midnight();
        for (key, _, _) in FILES {
            folder.add_file(key).set_datetime(date);
        }
        let mut writer = b.build(Cursor::new(Vec::new()))?;
        for ((id, _, _), data) in FILES.iter().zip(&self.payload) {
            let mut element = writer
                .next_file()?
                .ok_or_else(|| fail("missing CAB entry"))?;
            require(element.file_name() == *id, "CAB order changed")?;
            element.write_all(data)?;
        }
        Ok(writer.finish()?.into_inner())
    }
    fn render(&self) -> Result<Vec<u8>> {
        let mut pkg = Package::create(PackageType::Installer, Cursor::new(Vec::new()))?;
        pkg.set_database_codepage(CodePage::Windows936);
        let si = pkg.summary_info_mut();
        si.set_codepage(CodePage::Windows936);
        si.set_title("Installation Database");
        si.set_author("Neko-NF");
        si.set_subject(format!("{APP} {}", self.tag));
        si.set_comments("Unsigned development build. Do not redistribute.");
        si.set_arch("x64");
        si.set_languages(&[LanguageId::from_id(2052)]);
        si.set_page_count(500);
        si.set_word_count(10);
        si.set_doc_security(2);
        si.set_uuid(self.package);
        tables::author(&mut pkg, self)?;
        pkg.write_stream(GUARD)?.write_all(&self.guard)?;
        pkg.write_stream(CAB)?.write_all(&self.cabinet()?)?;
        Ok(pkg.into_inner()?.into_inner())
    }
    fn create(&self, out: &Path) -> Result<()> {
        let rendered = self.render()?;
        let mut output = OpenOptions::new().write(true).create_new(true).open(out)?;
        output.write_all(&rendered)?;
        output.sync_all()?;
        drop(output);
        self.verify(out, &rendered)
    }
    fn verify(&self, out: &Path, expected: &[u8]) -> Result<()> {
        plain(out, Some(LIMIT))?;
        let mut source = File::open(out)?;
        require(
            source.metadata()?.len() == expected.len() as u64,
            "installer length differs",
        )?;
        let mut bytes = [0u8; 32768];
        for chunk in expected.chunks(bytes.len()) {
            source.read_exact(&mut bytes[..chunk.len()])?;
            require(
                &bytes[..chunk.len()] == chunk,
                "installer differs from the reconstructed development package",
            )?;
        }
        source.rewind()?;
        let mut pkg = Package::open(source)?;
        let si = pkg.summary_info();
        require(
            si.uuid() == Some(self.package)
                && si.word_count() == Some(10)
                && si.arch() == Some("x64")
                && si.page_count() == Some(500),
            "wrong MSI identity or architecture",
        )?;
        let actual: std::collections::BTreeMap<_, _> = pkg
            .select_rows(Select::table("Property"))?
            .map(|row| {
                (
                    row["Property"].as_str().unwrap().to_owned(),
                    row["Value"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        for (name, expected) in [
            ("ProductVersion", self.version.as_str()),
            ("ProductCode", &self.product),
            ("UpgradeCode", UPGRADE),
            ("NekoPayload", &self.fingerprint),
            ("NekoRecipe", &self.recipe),
            ("NekoGuard", &self.guard_hash),
            ("MSIRESTARTMANAGERCONTROL", "DisableShutdown"),
        ] {
            require(
                actual.get(name).is_some_and(|v| v == expected),
                "property mismatch",
            )?;
        }
        require(!actual.contains_key("ALLUSERS"), "wrong install context")?;
        let mut actual_files = std::collections::BTreeSet::new();
        for row in pkg.select_rows(Select::table("File"))? {
            actual_files.insert(row["File"].as_str().unwrap().to_owned());
        }
        require(
            actual_files == FILES.iter().map(|row| row.0.to_string()).collect(),
            "wrong installer file list",
        )?;
        require(
            digest(pkg.read_stream(GUARD)?)? == digest(self.guard.as_slice())?,
            "guard changed",
        )?;
        let mut cabinet = Cabinet::new(pkg.read_stream(CAB)?)?;
        require(
            cabinet
                .folder_entries()
                .flat_map(|f| f.file_entries())
                .count()
                == FILES.len(),
            "unexpected cabinet entry",
        )?;
        for ((id, _, _), hash) in FILES.iter().zip(&self.hashes) {
            require(
                digest(cabinet.read_file(id)?)? == *hash,
                "payload differs from approved candidate",
            )?;
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    require(
        args.len() == 5,
        "pack-dev|verify-dev CANDIDATE UNPACKED ZIP_SHA256 OUTPUT_DIRECTORY",
    )?;
    let candidate = Path::new(&args[1]);
    let clean = Path::new(&args[2]);
    let expected = args[3].to_str().ok_or_else(|| fail("invalid digest"))?;
    let tag = source::tag(candidate)?;
    let guard = env::current_exe()?.with_file_name("neko_msi_guard.dll");
    let b = Build::load(clean, &tag, &guard)?;
    source::verify(candidate, expected, &b)?;
    let dir = PathBuf::from(&args[4]);
    plain(&dir, None)?;
    require(
        dir.canonicalize()? != candidate.canonicalize()?
            && dir.canonicalize()? != clean.canonicalize()?,
        "use a separate absolute output directory",
    )?;
    let out = dir.join(format!("Neko-Desktop-{tag}-windows-x64-unsigned.msi"));
    if args[0] == "pack-dev" {
        require(!out.try_exists()?, "refusing to overwrite")?;
        let temp = out.with_extension("partial");
        b.create(&temp)?;
        fs::hard_link(&temp, &out)?;
        fs::remove_file(temp)?;
    } else if args[0] == "verify-dev" {
        b.verify(&out, &b.render()?)?;
    } else {
        return Err(fail("unknown command"));
    }
    println!("{} {} {} {}", b.tag, b.version, b.product, b.fingerprint);
    println!("Unsigned development build. Do not redistribute.");
    println!("ZIP SHA256 {expected}");
    println!("EXE SHA256 {}", hex(&b.hashes[0]));
    println!("Recipe SHA256 {}", b.recipe);
    println!("Guard SHA256 {}", b.guard_hash);
    println!("MSI SHA256 {}", hex(&digest(File::open(out)?)?));
    Ok(())
}

#[cfg(test)]
mod tests;
