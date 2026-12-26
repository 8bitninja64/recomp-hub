//! Reads the resources of a Windows program (PE32+) to check what `build.rs` embedded: the icon
//! group, the version information and the application manifest. Bounds-checked; no writes.

use std::collections::BTreeMap;

pub const RT_ICON: u32 = 3;
pub const RT_GROUP_ICON: u32 = 14;
pub const RT_VERSION: u32 = 16;
pub const RT_MANIFEST: u32 = 24;

/// Resources by type id, then (name id, data) with the first language of each.
pub type Resources = BTreeMap<u32, Vec<(u32, Vec<u8>)>>;

fn u16_at(b: &[u8], o: usize) -> Result<u16, String> {
    b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).ok_or_else(|| format!("truncated at {o:#x}"))
}

fn u32_at(b: &[u8], o: usize) -> Result<u32, String> {
    b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])).ok_or_else(|| format!("truncated at {o:#x}"))
}

/// The resources of a PE32+ file.
pub fn resources(exe: &[u8]) -> Result<Resources, String> {
    if exe.get(0..2) != Some(b"MZ") {
        return Err("not a Windows program (no MZ header)".into());
    }
    let pe = u32_at(exe, 0x3C)? as usize;
    if exe.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err("not a PE file".into());
    }
    let coff = pe + 4;
    let sections = u16_at(exe, coff + 2)? as usize;
    let optional_size = u16_at(exe, coff + 16)? as usize;
    let optional = coff + 20;
    if u16_at(exe, optional)? != 0x20B {
        return Err("not a 64-bit (PE32+) program".into());
    }
    // Data directory 2 (resources) of a PE32+ optional header.
    let resource_rva = u32_at(exe, optional + 112 + 2 * 8)?;
    if resource_rva == 0 {
        return Err("the program has no resources".into());
    }
    let table = optional + optional_size;
    let mut map = Vec::new();
    for i in 0..sections {
        let s = table + 40 * i;
        map.push((u32_at(exe, s + 12)?, u32_at(exe, s + 8)?.max(u32_at(exe, s + 16)?), u32_at(exe, s + 20)?));
    }
    let to_offset = |rva: u32| -> Result<usize, String> {
        map.iter()
            .find(|(va, size, _)| rva >= *va && rva < va + size)
            .map(|(va, _, raw)| (rva - va + raw) as usize)
            .ok_or_else(|| format!("address {rva:#x} is in no section"))
    };
    let root = to_offset(resource_rva)?;
    let entries = |dir: usize| -> Result<Vec<(u32, u32)>, String> {
        let count = u16_at(exe, dir + 12)? as usize + u16_at(exe, dir + 14)? as usize;
        if count > 4096 {
            return Err("implausible resource directory".into());
        }
        (0..count).map(|i| Ok((u32_at(exe, dir + 16 + 8 * i)?, u32_at(exe, dir + 20 + 8 * i)?))).collect()
    };
    let mut out = Resources::new();
    for (kind, kind_off) in entries(root)? {
        if kind & 0x8000_0000 != 0 || kind_off & 0x8000_0000 == 0 {
            continue; // named types are not used by build.rs
        }
        for (name, name_off) in entries(root + (kind_off & 0x7FFF_FFFF) as usize)? {
            if name_off & 0x8000_0000 == 0 {
                continue;
            }
            let langs = entries(root + (name_off & 0x7FFF_FFFF) as usize)?;
            let Some((_, leaf)) = langs.first() else { continue };
            let leaf = root + (leaf & 0x7FFF_FFFF) as usize;
            let (rva, size) = (u32_at(exe, leaf)?, u32_at(exe, leaf + 4)? as usize);
            let start = to_offset(rva)?;
            let data = exe.get(start..start + size).ok_or("resource data outside the file")?.to_vec();
            out.entry(kind).or_default().push((name & 0x7FFF_FFFF, data));
        }
    }
    Ok(out)
}

/// What was found in a Recomp Hub program.
#[derive(Debug)]
pub struct Report {
    pub icon_sizes: Vec<u32>,
    pub product_version: String,
    pub file_description: String,
    pub manifest: String,
}

/// The UTF-16 value of a `StringFileInfo` entry in VS_VERSIONINFO data (simple scan: the key,
/// its terminator, padding, then the value).
fn version_string(data: &[u8], key: &str) -> Option<String> {
    let needle: Vec<u8> = key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    let at = data.windows(needle.len()).position(|w| w == needle.as_slice())?;
    let mut i = at + needle.len();
    while !i.is_multiple_of(4) {
        i += 1;
    }
    let mut units = Vec::new();
    while let Some(b) = data.get(i..i + 2) {
        let u = u16::from_le_bytes([b[0], b[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
        i += 2;
    }
    String::from_utf16(&units).ok()
}

/// Checks a built `recomp-hub.exe`: an icon group whose images all exist and include 16, 32,
/// 48 and 256; version information with the expected version; a manifest with per-monitor v2
/// DPI awareness and long-path awareness.
pub fn check(exe: &[u8], expected_version: &str) -> Result<Report, String> {
    let res = resources(exe)?;
    let groups = res.get(&RT_GROUP_ICON).ok_or("no icon group")?;
    let (_, group) = groups.first().ok_or("no icon group")?;
    let count = u16_at(group, 4)? as usize;
    let icons = res.get(&RT_ICON).ok_or("no icon images")?;
    let mut icon_sizes = Vec::new();
    for i in 0..count {
        let e = 6 + 14 * i;
        let dim = *group.get(e).ok_or("truncated icon group")?;
        let id = u32::from(u16_at(group, e + 12)?);
        let len = u32_at(group, e + 8)? as usize;
        let (_, data) = icons.iter().find(|(n, _)| *n == id).ok_or_else(|| format!("icon image {id} is missing"))?;
        if data.len() != len {
            return Err(format!("icon image {id} has {} bytes, the group says {len}", data.len()));
        }
        icon_sizes.push(if dim == 0 { 256 } else { u32::from(dim) });
    }
    for size in [16, 32, 48, 256] {
        if !icon_sizes.contains(&size) {
            return Err(format!("the icon has no {size}x{size} image"));
        }
    }
    let (_, version) = res.get(&RT_VERSION).and_then(|v| v.first()).ok_or("no version information")?;
    let product_version = version_string(version, "ProductVersion").ok_or("no ProductVersion")?;
    let file_version = version_string(version, "FileVersion").ok_or("no FileVersion")?;
    let file_description = version_string(version, "FileDescription").ok_or("no FileDescription")?;
    if file_version != expected_version || !product_version.starts_with(expected_version) {
        return Err(format!("version information says {file_version} / {product_version}, expected {expected_version}"));
    }
    let (_, manifest) = res.get(&RT_MANIFEST).and_then(|v| v.first()).ok_or("no application manifest")?;
    let manifest = String::from_utf8(manifest.clone()).map_err(|_| "the manifest is not UTF-8")?;
    for must in ["PerMonitorV2", "<longPathAware", ">true</longPathAware>", "asInvoker"] {
        if !manifest.contains(must) {
            return Err(format!("the manifest lacks {must}"));
        }
    }
    Ok(Report { icon_sizes, product_version, file_description, manifest })
}
