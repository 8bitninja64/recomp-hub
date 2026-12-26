//! Build script: compiles the Slint UI (with the bundled translations), passes the CI commit id
//! through, and on Windows embeds the icon, version information and application manifest.
//!
//! The Windows resources are written as a `.res` file by the small writer below (no resource
//! compiler and no extra crate needed); the MSVC linker takes `.res` files directly.

use std::path::{Path, PathBuf};

fn main() {
    compile_ui();
    pass_commit();
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources();
    }
}

/// The gettext domain Slint uses for bundled translations: the crate name.
const DOMAIN: &str = "recomp-hub";

fn compile_ui() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let translations = manifest_dir.join("translations");
    // A msgid means the same in Slint and Rust: no implicit per-component context.
    let mut config = slint_build::CompilerConfiguration::new()
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    // Debug builds (and so `cargo test`) carry the element debug info that the UI harness's
    // accessibility and focus queries need. Release builds do not.
    if std::env::var("PROFILE").as_deref() == Ok("debug") {
        config = config.with_debug_info(true);
    }
    println!("cargo:rerun-if-changed=translations");
    println!("cargo:rerun-if-changed=ui");
    if has_catalogs(&translations) {
        // The bundle is a copy of the catalogs plus the generated pseudo-locale (`x-pseudo`,
        // development only: RECOMP_HUB_PSEUDO_LOCALE=1 and the layout snapshots). It is never in
        // the language list.
        let bundle = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("translations");
        write_bundle(&translations, &bundle);
        config = config.with_bundled_translations(&bundle);
    } else {
        // Slint refuses an empty translations folder. Without catalogs the UI is English only.
        println!(
            "cargo:warning=no translations found in {}/<lang>/LC_MESSAGES/{DOMAIN}.po; the UI is built in English only",
            translations.display()
        );
    }
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");
}

/// Copies `<lang>/LC_MESSAGES/recomp-hub.po` for every language into `out` and adds the
/// pseudo-locale catalog made from the template. Files are written only when their content
/// changed: Slint reports the bundled files to Cargo, and a fresh timestamp on every run would
/// make Cargo run this script again on every build.
fn write_bundle(translations: &Path, out: &Path) {
    let file_name = format!("{DOMAIN}.po");
    let mut catalogs: Vec<(std::ffi::OsString, Vec<u8>)> = Vec::new();
    let entries = std::fs::read_dir(translations).unwrap_or_else(|e| panic!("{}: {e}", translations.display()));
    for entry in entries.flatten() {
        let po = entry.path().join("LC_MESSAGES").join(&file_name);
        if po.is_file() {
            let bytes = std::fs::read(&po).unwrap_or_else(|e| panic!("{}: {e}", po.display()));
            catalogs.push((entry.file_name(), bytes));
        }
    }
    let pot_path = translations.join(format!("{DOMAIN}.pot"));
    let pot = std::fs::read_to_string(&pot_path).unwrap_or_else(|e| panic!("{}: {e}", pot_path.display()));
    let pseudo = hub_i18n::pseudo_po(&pot).unwrap_or_else(|e| panic!("{}: {e}", pot_path.display()));
    catalogs.push((hub_i18n::PSEUDO_LOCALE.into(), pseudo.into_bytes()));

    // A language folder that no longer exists in the sources is removed from the bundle.
    if let Ok(existing) = std::fs::read_dir(out) {
        for entry in existing.flatten() {
            if !catalogs.iter().any(|(name, _)| *name == entry.file_name()) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    for (lang, bytes) in catalogs {
        let dir = out.join(lang).join("LC_MESSAGES");
        std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        let path = dir.join(&file_name);
        if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
            std::fs::write(&path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
}

fn has_catalogs(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().any(|e| e.path().join("LC_MESSAGES").join(format!("{DOMAIN}.po")).is_file()))
        .unwrap_or(false)
}

/// `RECOMP_HUB_COMMIT` (set by CI) is shown in Settings > About. Only a plain id is accepted.
fn pass_commit() {
    println!("cargo:rerun-if-env-changed=RECOMP_HUB_COMMIT");
    if let Ok(commit) = std::env::var("RECOMP_HUB_COMMIT") {
        let commit = commit.trim();
        let plain = !commit.is_empty() && commit.len() <= 64 && commit.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        assert!(plain, "RECOMP_HUB_COMMIT must be 1-64 characters of [0-9A-Za-z._-], got {commit:?}");
        println!("cargo:rustc-env=RECOMP_HUB_COMMIT={commit}");
    }
}

// ---------------------------------------------------------------------------------------------
// Windows resources
// ---------------------------------------------------------------------------------------------

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;
const CODEPAGE_UNICODE: u16 = 1200;

fn windows_resources() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let ico_path = manifest_dir.join("../../assets/icon/recomp-hub.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());
    let ico = std::fs::read(&ico_path).unwrap_or_else(|e| panic!("cannot read {}: {e}", ico_path.display()));
    let version = Version::from_env();

    let mut res = ResFile::new();
    let images = parse_ico(&ico).unwrap_or_else(|e| panic!("{}: {e}", ico_path.display()));
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(images.len() as u16).to_le_bytes());
    for (i, image) in images.iter().enumerate() {
        let id = (i + 1) as u16;
        // GRPICONDIRENTRY: the ICONDIRENTRY fields with a resource id instead of a file offset.
        group.extend_from_slice(&image.entry[..12]);
        group.extend_from_slice(&id.to_le_bytes());
        res.add(RT_ICON, id, 0x1010, &image.data);
    }
    res.add(RT_GROUP_ICON, 1, 0x1030, &group);
    res.add(RT_VERSION, 1, 0x0030, &version_info(&version));
    res.add(RT_MANIFEST, 1, 0x0030, app_manifest(&version).as_bytes());

    let out = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("recomp-hub.res");
    std::fs::write(&out, &res.bytes).unwrap_or_else(|e| panic!("cannot write {}: {e}", out.display()));
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins={}", out.display());
        // Reproducible program: without /Brepro the linker writes the current time into the PE
        // header (and the debug directory), so two builds of the same commit differ.
        println!("cargo:rustc-link-arg-bins=/Brepro");
    } else {
        println!("cargo:warning=Windows resources (icon, version, manifest) are embedded only with the MSVC toolchain");
    }
}

struct Version {
    text: String,
    numbers: [u16; 4],
    prerelease: bool,
    commit: Option<String>,
}

impl Version {
    fn from_env() -> Self {
        let num = |key: &str| std::env::var(key).ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(0);
        Version {
            text: std::env::var("CARGO_PKG_VERSION").expect("set by cargo"),
            numbers: [num("CARGO_PKG_VERSION_MAJOR"), num("CARGO_PKG_VERSION_MINOR"), num("CARGO_PKG_VERSION_PATCH"), 0],
            prerelease: !std::env::var("CARGO_PKG_VERSION_PRE").unwrap_or_default().is_empty(),
            commit: std::env::var("RECOMP_HUB_COMMIT").ok().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
        }
    }

    fn dotted(&self) -> String {
        let [a, b, c, d] = self.numbers;
        format!("{a}.{b}.{c}.{d}")
    }
}

struct IcoImage {
    /// The 16-byte ICONDIRENTRY (its last 4 bytes, the file offset, are not used).
    entry: Vec<u8>,
    data: Vec<u8>,
}

fn parse_ico(bytes: &[u8]) -> Result<Vec<IcoImage>, String> {
    let u16_at = |o: usize| bytes.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |o: usize| bytes.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if u16_at(0) != Some(0) || u16_at(2) != Some(1) {
        return Err("not an ICO file".into());
    }
    let count = u16_at(4).ok_or("truncated")? as usize;
    if count == 0 {
        return Err("the ICO holds no image".into());
    }
    (0..count)
        .map(|i| {
            let e = 6 + 16 * i;
            let entry = bytes.get(e..e + 16).ok_or("truncated directory")?.to_vec();
            let (len, offset) = (u32_at(e + 8).ok_or("truncated")?, u32_at(e + 12).ok_or("truncated")?);
            let data = bytes.get(offset..offset + len).ok_or("image outside the file")?.to_vec();
            Ok(IcoImage { entry, data })
        })
        .collect()
}

/// A `.res` file: a sequence of resource headers and data, each aligned to 4 bytes, starting
/// with the empty 32-byte entry every `.res` file has.
struct ResFile {
    bytes: Vec<u8>,
}

impl ResFile {
    fn new() -> Self {
        let mut r = ResFile { bytes: Vec::new() };
        r.entry(0, 0, 0, 0, &[]);
        r
    }

    fn add(&mut self, kind: u16, id: u16, flags: u16, data: &[u8]) {
        self.entry(kind, id, flags, LANG_EN_US, data);
    }

    fn entry(&mut self, kind: u16, id: u16, flags: u16, lang: u16, data: &[u8]) {
        let b = &mut self.bytes;
        b.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
        b.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize: ordinal type and name
        b.extend_from_slice(&[0xFF, 0xFF]);
        b.extend_from_slice(&kind.to_le_bytes());
        b.extend_from_slice(&[0xFF, 0xFF]);
        b.extend_from_slice(&id.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
        b.extend_from_slice(&flags.to_le_bytes()); // MemoryFlags
        b.extend_from_slice(&lang.to_le_bytes()); // LanguageId
        b.extend_from_slice(&0u32.to_le_bytes()); // Version
        b.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
        b.extend_from_slice(data);
        pad4(b);
    }
}

fn pad4(b: &mut Vec<u8>) {
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()
}

/// One node of a VS_VERSIONINFO tree: wLength, wValueLength, wType, key, value, children.
fn version_node(key: &str, value: &[u8], value_length: u16, text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0u8; 6];
    b[2..4].copy_from_slice(&value_length.to_le_bytes());
    b[4..6].copy_from_slice(&u16::from(text).to_le_bytes());
    b.extend_from_slice(&utf16z(key));
    pad4(&mut b);
    b.extend_from_slice(value);
    for child in children {
        pad4(&mut b);
        b.extend_from_slice(child);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b
}

fn version_info(v: &Version) -> Vec<u8> {
    let [a, b, c, d] = v.numbers.map(u32::from);
    let mut fixed = Vec::new();
    for word in [
        0xFEEF_04BDu32,                         // dwSignature
        0x0001_0000,                            // dwStrucVersion
        (a << 16) | b,                          // dwFileVersionMS
        (c << 16) | d,                          // dwFileVersionLS
        (a << 16) | b,                          // dwProductVersionMS
        (c << 16) | d,                          // dwProductVersionLS
        0x3F,                                   // dwFileFlagsMask
        if v.prerelease { 0x02 } else { 0 },    // dwFileFlags: VS_FF_PRERELEASE
        0x0004_0004,                            // dwFileOS: VOS_NT_WINDOWS32
        0x1,                                    // dwFileType: VFT_APP
        0,                                      // dwFileSubtype
        0,                                      // dwFileDateMS
        0,                                      // dwFileDateLS
    ] {
        fixed.extend_from_slice(&word.to_le_bytes());
    }
    let product_version = match &v.commit {
        Some(commit) => format!("{} ({commit})", v.text),
        None => v.text.clone(),
    };
    let description = std::env::var("CARGO_PKG_DESCRIPTION").unwrap_or_default();
    let strings = [
        ("Comments", description.as_str()),
        ("CompanyName", "Recomp Hub contributors"),
        ("FileDescription", "Recomp Hub"),
        ("FileVersion", v.text.as_str()),
        ("InternalName", "recomp-hub"),
        ("LegalCopyright", "Recomp Hub contributors. License: GPL-3.0-or-later"),
        ("OriginalFilename", "recomp-hub.exe"),
        ("ProductName", "Recomp Hub"),
        ("ProductVersion", product_version.as_str()),
    ];
    let string_nodes: Vec<Vec<u8>> = strings
        .iter()
        .map(|(key, value)| {
            let chars = value.encode_utf16().count() as u16 + 1;
            version_node(key, &utf16z(value), chars, true, &[])
        })
        .collect();
    let table_key = format!("{LANG_EN_US:04X}{CODEPAGE_UNICODE:04X}");
    let table = version_node(&table_key, &[], 0, true, &string_nodes);
    let string_file_info = version_node("StringFileInfo", &[], 0, true, &[table]);
    let mut translation = Vec::new();
    translation.extend_from_slice(&LANG_EN_US.to_le_bytes());
    translation.extend_from_slice(&CODEPAGE_UNICODE.to_le_bytes());
    let var = version_node("Translation", &translation, 4, false, &[]);
    let var_file_info = version_node("VarFileInfo", &[], 0, true, &[var]);
    version_node("VS_VERSION_INFO", &fixed, fixed.len() as u16, false, &[string_file_info, var_file_info])
}

fn app_manifest(v: &Version) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <assemblyIdentity type="win32" name="io.github._8bitninja64.RecompHub" version="{version}"/>
  <description>Recomp Hub</description>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows 10 and 11 -->
      <supportedOS Id="{{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}}"/>
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#,
        version = v.dotted()
    )
}
