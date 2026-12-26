//! What this computer is: for the diagnostics report and to notice graphics driver changes
//! (shader caches built by another driver are cleared). Read-only, no network, nothing is
//! spawned except where noted; every field is best effort (None/empty when unknown).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Gpu {
    pub name: String,
    /// PCI vendor id as hex ("10de", "1002", "8086") when known.
    pub vendor_id: Option<String>,
    /// Driver name ("nvidia", "amdgpu", "i915", or the Windows provider).
    pub driver: Option<String>,
    /// Driver version as the system reports it.
    pub driver_version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemInfo {
    /// "Windows 11 (10.0.26100)", "SteamOS 3.6.19", "Ubuntu 24.04.1 LTS".
    pub os: String,
    pub kernel: Option<String>,
    pub arch: String,
    pub cpu: Option<String>,
    pub cpu_threads: usize,
    pub memory_mb: Option<u64>,
    pub gpus: Vec<Gpu>,
    /// Steam Deck hardware (DMI board/product "Jupiter" or "Galileo").
    pub steam_deck: bool,
    /// Running inside gamescope (Steam Deck Game Mode / Big Picture session).
    pub gamescope: bool,
    /// Started by Steam (SteamAppId / SteamGameId set).
    pub steam: bool,
    /// Wayland or X11 session on Linux; None on Windows.
    pub session: Option<String>,
}

/// Gathers [`SystemInfo`]. Windows: registry (OS version, CPU name, display adapters with
/// DriverDesc/DriverVersion/ProviderName), GlobalMemoryStatusEx. Linux: /etc/os-release,
/// /proc/sys/kernel/osrelease, /proc/cpuinfo, /proc/meminfo, /sys/class/drm/card*/device
/// (vendor, uevent DRIVER), /sys/module/<driver>/version, /proc/driver/nvidia/version,
/// /sys/class/dmi/id/{board_name,product_name}, env XDG_SESSION_TYPE, GAMESCOPE_WAYLAND_DISPLAY.
pub fn info() -> SystemInfo {
    let mut info = SystemInfo {
        arch: std::env::consts::ARCH.to_string(),
        cpu_threads: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        steam: env_set("SteamAppId") || env_set("SteamGameId"),
        ..Default::default()
    };
    platform::fill(&mut info);
    if info.os.is_empty() {
        info.os = std::env::consts::OS.to_string();
    }
    info
}

/// A short text that changes when the graphics driver changes: GPU names + driver versions,
/// plus on Linux the kernel release and the Mesa / NVIDIA version where readable (Mesa: from
/// the newest modification time and size of the Vulkan ICD JSON files in
/// /usr/share/vulkan/icd.d and /etc/vulkan/icd.d is acceptable). Stable across reboots.
pub fn driver_fingerprint(info: &SystemInfo) -> String {
    let mut gpus: Vec<String> = info
        .gpus
        .iter()
        .map(|g| {
            format!(
                "{}|{}|{}",
                g.name.trim(),
                g.driver.as_deref().unwrap_or("").trim(),
                g.driver_version.as_deref().unwrap_or("").trim()
            )
        })
        .collect();
    gpus.sort();
    let mut out = format!("gpu={}", gpus.join(";"));
    for extra in platform::fingerprint_extras(info) {
        out.push(' ');
        out.push_str(&extra);
    }
    out
}

/// The system's accessibility preferences, for a new settings file (docs/PHASE5_DESIGN.md
/// section 2). `None`: not known on this system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Accessibility {
    /// A high-contrast theme is on (Windows: high contrast / contrast themes).
    pub high_contrast: Option<bool>,
}

/// Reads [`Accessibility`]. Windows: `SystemParametersInfoW` with `SPI_GETHIGHCONTRAST`
/// (read-only). Other systems: not detected (`None`, a documented gap). Reduced motion is not
/// taken from the system: it starts off and is the player's choice in Settings.
pub fn system_accessibility() -> Accessibility {
    platform::accessibility()
}

/// The main screen without the taskbar as (left, top, width, height) in physical pixels. `None`:
/// not known, or (Linux) the window manager places windows itself.
pub fn work_area() -> Option<(i32, i32, i32, i32)> {
    platform::work_area()
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

#[cfg(windows)]
mod platform {
    use super::{Gpu, SystemInfo};
    use winreg::RegKey;
    use winreg::HKLM;

    const DISPLAY_CLASS: &str = r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

    pub fn fill(info: &mut SystemInfo) {
        let (os, kernel) = os_version();
        info.os = os;
        info.kernel = kernel;
        info.cpu = HKLM
            .open_subkey(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0")
            .ok()
            .and_then(|k| string(&k, "ProcessorNameString"));
        info.memory_mb = memory_mb();
        info.gpus = gpus();
    }

    pub fn fingerprint_extras(_info: &SystemInfo) -> Vec<String> {
        Vec::new()
    }

    pub fn accessibility() -> super::Accessibility {
        use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPI_GETHIGHCONTRAST,
        };
        let mut contrast = HIGHCONTRASTW { cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
        // SAFETY: SPI_GETHIGHCONTRAST fills a HIGHCONTRASTW whose cbSize is set; uiParam is its
        // size as documented. lpszDefaultScheme then points to system memory that is not freed
        // or kept here.
        let contrast_ok =
            unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, (&raw mut contrast).cast(), 0) } != 0;
        super::Accessibility {
            high_contrast: contrast_ok.then_some(contrast.dwFlags & HCF_HIGHCONTRASTON != 0),
        }
    }

    pub fn work_area() -> Option<(i32, i32, i32, i32)> {
        use windows_sys::Win32::Foundation::RECT;
        use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
        let mut r = RECT::default();
        // SAFETY: SPI_GETWORKAREA writes one RECT to the given pointer; fWinIni 0 (read only).
        let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut r).cast(), 0) } != 0;
        (ok && r.right > r.left && r.bottom > r.top).then(|| (r.left, r.top, r.right - r.left, r.bottom - r.top))
    }

    fn string(key: &RegKey, name: &str) -> Option<String> {
        key.get_value::<String, _>(name).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    fn os_version() -> (String, Option<String>) {
        let Ok(key) = HKLM.open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion") else {
            return ("Windows".to_string(), None);
        };
        let build = string(&key, "CurrentBuildNumber");
        let build_number: u32 = build.as_deref().and_then(|b| b.parse().ok()).unwrap_or(0);
        let major: u32 = key.get_value("CurrentMajorVersionNumber").unwrap_or(10);
        let minor: u32 = key.get_value("CurrentMinorVersionNumber").unwrap_or(0);
        let ubr: Option<u32> = key.get_value("UBR").ok();
        let mut name = string(&key, "ProductName").unwrap_or_else(|| "Windows".to_string());
        // ProductName still says "Windows 10" on Windows 11.
        if build_number >= 22000
            && let Some(rest) = name.strip_prefix("Windows 10")
        {
            name = format!("Windows 11{rest}");
        }
        if let Some(display) = string(&key, "DisplayVersion") {
            name = format!("{name} {display}");
        }
        let version = build.as_ref().map(|b| format!("{major}.{minor}.{b}"));
        let os = match &version {
            Some(v) => format!("{name} ({v})"),
            None => name,
        };
        let kernel = version.map(|v| match ubr {
            Some(u) => format!("{v}.{u}"),
            None => v,
        });
        (os, kernel)
    }

    fn memory_mb() -> Option<u64> {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        // SAFETY: MEMORYSTATUSEX is plain data; dwLength is set as the API requires and the
        // pointer is valid for the duration of the call.
        unsafe {
            let mut status: MEMORYSTATUSEX = std::mem::zeroed();
            status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
            if GlobalMemoryStatusEx(&mut status) == 0 {
                return None;
            }
            Some(status.ullTotalPhys / (1024 * 1024))
        }
    }

    fn gpus() -> Vec<Gpu> {
        let Ok(class) = HKLM.open_subkey(DISPLAY_CLASS) else { return Vec::new() };
        let mut found: Vec<Gpu> = Vec::new();
        for name in class.enum_keys().map_while(Result::ok) {
            if name.len() != 4 || !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(key) = class.open_subkey(&name) else { continue };
            let Some(desc) = string(&key, "DriverDesc") else { continue };
            let gpu = Gpu {
                name: desc,
                vendor_id: string(&key, "MatchingDeviceId").and_then(|id| super::vendor_from_device_id(&id)),
                driver: string(&key, "ProviderName"),
                driver_version: string(&key, "DriverVersion"),
            };
            if !found.contains(&gpu) {
                found.push(gpu);
            }
        }
        let basic = |g: &Gpu| {
            let n = g.name.to_ascii_lowercase();
            n.starts_with("microsoft basic display") || n.starts_with("microsoft basic render")
        };
        if found.iter().any(|g| !basic(g)) {
            found.retain(|g| !basic(g));
        }
        found
    }
}

#[cfg(not(windows))]
mod platform {
    use super::{env_set, Gpu, SystemInfo};
    use std::path::Path;

    pub fn work_area() -> Option<(i32, i32, i32, i32)> {
        None
    }

    fn read(path: impl AsRef<Path>) -> Option<String> {
        let text = std::fs::read_to_string(path).ok()?;
        let text = text.trim();
        (!text.is_empty()).then(|| text.to_string())
    }

    /// Not detected on Linux and other Unix systems (documented gap).
    pub fn accessibility() -> super::Accessibility {
        super::Accessibility::default()
    }

    pub fn fill(info: &mut SystemInfo) {
        info.os = os_name().unwrap_or_else(|| std::env::consts::OS.to_string());
        info.kernel = read("/proc/sys/kernel/osrelease");
        info.cpu = cpu_name();
        info.memory_mb = memory_mb();
        info.gpus = gpus();
        let dmi = |f: &str| read(format!("/sys/class/dmi/id/{f}")).unwrap_or_default();
        info.steam_deck = ["board_name", "product_name"].iter().any(|f| {
            let v = dmi(f);
            v.eq_ignore_ascii_case("Jupiter") || v.eq_ignore_ascii_case("Galileo")
        });
        info.gamescope = env_set("GAMESCOPE_WAYLAND_DISPLAY")
            || std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.eq_ignore_ascii_case("gamescope"));
        info.session = std::env::var("XDG_SESSION_TYPE")
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s == "wayland" || s == "x11")
            .or_else(|| env_set("WAYLAND_DISPLAY").then(|| "wayland".to_string()))
            .or_else(|| env_set("DISPLAY").then(|| "x11".to_string()));
    }

    fn os_name() -> Option<String> {
        let text = read("/etc/os-release").or_else(|| read("/usr/lib/os-release"))?;
        let field = |name: &str| {
            text.lines().find_map(|l| {
                let v = l.strip_prefix(name)?.strip_prefix('=')?;
                let v = v.trim().trim_matches('"').trim_matches('\'').trim();
                (!v.is_empty()).then(|| v.to_string())
            })
        };
        let version = field("VERSION_ID");
        let pretty = field("PRETTY_NAME").or_else(|| field("NAME"))?;
        Some(match version {
            Some(v) if !pretty.contains(&v) => format!("{pretty} {v}"),
            _ => pretty,
        })
    }

    fn cpu_name() -> Option<String> {
        let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
        ["model name", "Hardware", "Model", "cpu model"].iter().find_map(|key| {
            text.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                (k.trim() == *key && !v.trim().is_empty()).then(|| v.trim().to_string())
            })
        })
    }

    fn memory_mb() -> Option<u64> {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
        let kb: u64 = line.trim_start_matches("MemTotal:").split_whitespace().next()?.parse().ok()?;
        Some(kb / 1024)
    }

    fn vendor_name(id: &str) -> &'static str {
        match id {
            "10de" => "NVIDIA",
            "1002" => "AMD",
            "8086" => "Intel",
            "13b5" => "Arm",
            "5143" => "Qualcomm",
            _ => "Unknown",
        }
    }

    fn nvidia_version() -> Option<String> {
        let text = std::fs::read_to_string("/proc/driver/nvidia/version").ok()?;
        let line = text.lines().find(|l| l.contains("Kernel Module"))?;
        let rest = line.split("Kernel Module").nth(1)?;
        rest.split_whitespace().find(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit())).map(str::to_string)
    }

    fn gpus() -> Vec<Gpu> {
        let Ok(entries) = std::fs::read_dir("/sys/class/drm") else { return Vec::new() };
        let mut cards: Vec<(u32, std::path::PathBuf)> = entries
            .filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let n: u32 = name.strip_prefix("card")?.parse().ok()?;
                Some((n, e.path()))
            })
            .collect();
        cards.sort();
        let mut seen = Vec::new();
        let mut out = Vec::new();
        for (_, card) in cards {
            let device = card.join("device");
            if let Ok(real) = std::fs::canonicalize(&device) {
                if seen.contains(&real) {
                    continue;
                }
                seen.push(real);
            }
            let hex = |f: &str| read(device.join(f)).map(|v| v.trim_start_matches("0x").to_ascii_lowercase());
            let vendor = hex("vendor");
            let device_id = hex("device");
            let driver = read(device.join("uevent"))
                .and_then(|u| u.lines().find_map(|l| l.strip_prefix("DRIVER=").map(|d| d.trim().to_string())));
            let driver_version = match driver.as_deref() {
                Some("nvidia") => nvidia_version().or_else(|| read("/sys/module/nvidia/version")),
                Some(d) => read(format!("/sys/module/{d}/version")),
                None => None,
            };
            let name = read(device.join("product_name")).unwrap_or_else(|| {
                let v = vendor.as_deref().unwrap_or("");
                match (&vendor, &device_id) {
                    (Some(v_id), Some(d_id)) => format!("{} GPU {v_id}:{d_id}", vendor_name(v)),
                    _ => format!("{} GPU", vendor_name(v)),
                }
            });
            out.push(Gpu { name, vendor_id: vendor, driver, driver_version });
        }
        out
    }

    pub fn fingerprint_extras(info: &SystemInfo) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(kernel) = &info.kernel {
            out.push(format!("kernel={kernel}"));
        }
        if let Some(v) = nvidia_version() {
            out.push(format!("nvidia={v}"));
        }
        // Mesa: the Vulkan ICD files change with every driver package update.
        let mut newest = 0u64;
        let mut total = 0u64;
        let mut count = 0u64;
        for dir in ["/usr/share/vulkan/icd.d", "/etc/vulkan/icd.d"] {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            for entry in entries.filter_map(Result::ok) {
                if entry.path().extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                newest = newest.max(modified);
                total += meta.len();
                count += 1;
            }
        }
        if count > 0 {
            out.push(format!("icd={count}/{total}/{newest}"));
        }
        out
    }
}

/// The vendor id of a PnP id such as `PCI\VEN_10DE&DEV_2684&...` ("10de").
#[cfg_attr(not(windows), allow(dead_code))]
fn vendor_from_device_id(id: &str) -> Option<String> {
    let lower = id.to_ascii_lowercase();
    let at = lower.find("ven_")?;
    let hex: String = lower[at + 4..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
    (hex.len() == 4).then_some(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_is_filled_and_fast() {
        let start = std::time::Instant::now();
        let i = info();
        eprintln!("{i:#?} in {:?}", start.elapsed());
        assert!(start.elapsed() < std::time::Duration::from_secs(2), "took {:?}", start.elapsed());
        assert_eq!(i.arch, std::env::consts::ARCH);
        assert!(i.cpu_threads > 0);
        assert!(!i.os.is_empty());
        if cfg!(windows) {
            assert!(i.os.starts_with("Windows"), "{}", i.os);
            assert!(i.session.is_none());
            assert!(i.memory_mb.is_some_and(|m| m > 0));
        }
    }

    #[test]
    fn fingerprint_is_stable() {
        let a = driver_fingerprint(&info());
        let b = driver_fingerprint(&info());
        assert_eq!(a, b);
        assert!(a.starts_with("gpu="));
    }

    #[test]
    fn fingerprint_changes_with_driver_version() {
        let gpu = |v: &str| Gpu { name: "GPU".into(), vendor_id: None, driver: Some("d".into()), driver_version: Some(v.into()) };
        let a = SystemInfo { gpus: vec![gpu("1.0")], ..Default::default() };
        let b = SystemInfo { gpus: vec![gpu("1.1")], ..Default::default() };
        assert_ne!(driver_fingerprint(&a), driver_fingerprint(&b));
    }

    #[test]
    fn accessibility_preferences() {
        let a = system_accessibility();
        eprintln!("{a:?}");
        if cfg!(windows) {
            // The setting exists on every supported Windows; reading it cannot fail.
            assert!(a.high_contrast.is_some(), "{a:?}");
        } else {
            assert_eq!(a, Accessibility::default(), "not detected outside Windows (documented gap)");
        }
        assert_eq!(Accessibility::default(), Accessibility { high_contrast: None });
    }

    #[test]
    fn vendor_ids() {
        assert_eq!(vendor_from_device_id(r"PCI\VEN_10DE&DEV_2684&SUBSYS_1").as_deref(), Some("10de"));
        assert_eq!(vendor_from_device_id(r"pci\ven_1002&dev_73bf").as_deref(), Some("1002"));
        assert_eq!(vendor_from_device_id("ROOT\\BasicDisplay"), None);
    }
}
