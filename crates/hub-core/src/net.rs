//! This PC's IPv4 addresses, for the online setup page's address row (docs/PHASE4_DESIGN.md
//! "Online setup"). Read-only: listing adapters sends no traffic, opens no socket and changes
//! nothing. Addresses are never sent anywhere.
//!
//! Windows: `GetAdaptersAddresses` (IPv4, interfaces that are up, no loopback). Unix:
//! `getifaddrs` (IPv4, `IFF_UP`, no `IFF_LOOPBACK`). Link-local 169.254.0.0/16 addresses are
//! skipped (no DHCP answer, unusable), as the game does. IPv6 addresses and interfaces that are
//! down are never listed.
//!
//! Two lists: [`game_list`] is what the game itself lists (used for "what automatic picks"),
//! [`adapters`] is the choices offered (also without loopback and 0.0.0.0 addresses, which only
//! odd setups put on a non-loopback interface).

use std::net::Ipv4Addr;

/// One IPv4 address of this PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adapter {
    /// The adapter's name (Windows: its friendly name; Unix: the interface name).
    pub name: String,
    pub address: Ipv4Addr,
    /// A VPN adapter by [`is_vpn`] (on Windows also when the adapter's description matches a
    /// VPN name, as the game checks).
    pub vpn: bool,
}

/// An IPv4 CIDR range (`100.64.0.0/10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    pub network: Ipv4Addr,
    /// 0-32.
    pub prefix: u8,
}

impl Cidr {
    fn mask(&self) -> u32 {
        match self.prefix {
            0 => 0,
            p => u32::MAX << (32 - u32::from(p.min(32))),
        }
    }

    /// Whether `addr` lies in the range.
    pub fn contains(&self, addr: Ipv4Addr) -> bool {
        let mask = self.mask();
        u32::from(addr) & mask == u32::from(self.network) & mask
    }
}

/// Parses `a.b.c.d/n` (n 0-32; dotted quad with four decimal parts). Host bits set in the
/// network part are accepted and ignored by [`Cidr::contains`]. `None` when invalid.
pub fn parse_cidr(text: &str) -> Option<Cidr> {
    let (network, prefix) = text.split_once('/')?;
    // Ipv4Addr's parser takes exactly four decimal parts of 0-255 (no leading zeros, no signs).
    let network: Ipv4Addr = network.parse().ok()?;
    if prefix.is_empty() || prefix.len() > 2 || !prefix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let prefix: u8 = prefix.parse().ok()?;
    (prefix <= 32).then_some(Cidr { network, prefix })
}

/// Whether an address can be offered: not loopback (127/8), not link-local (169.254/16), not
/// unspecified (0.0.0.0).
pub fn is_usable(addr: Ipv4Addr) -> bool {
    !addr.is_loopback() && !addr.is_link_local() && !addr.is_unspecified()
}

/// The game's VPN name rule: the lower-cased (ASCII) `name` starts with an entry, or contains
/// an entry longer than 3 characters. Empty entries never match.
fn vpn_name(name: &str, names: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    names
        .iter()
        .filter(|entry| !entry.is_empty())
        .any(|entry| lower.starts_with(entry.as_str()) || (entry.len() > 3 && lower.contains(entry.as_str())))
}

/// Whether `addr` lies in one of `ranges` (CIDR text, invalid entries ignored).
fn vpn_address(addr: Ipv4Addr, ranges: &[String]) -> bool {
    ranges.iter().filter_map(|r| parse_cidr(r)).any(|c| c.contains(addr))
}

/// The game's VPN rule: the lower-cased `name` starts with an entry of `names`, or contains an
/// entry longer than 3 characters; or `addr` lies in one of `ranges` (CIDR text, invalid
/// entries ignored).
pub fn is_vpn(name: &str, addr: Ipv4Addr, names: &[String], ranges: &[String]) -> bool {
    vpn_name(name, names) || vpn_address(addr, ranges)
}

/// This PC's usable IPv4 addresses (see the module docs), in the system's order, each with its
/// VPN flag from `vpn_names` / `vpn_ranges` (the manifest's `[online.address]`). Empty when the
/// system cannot list them. The offered choices: [`game_list`] without loopback and unspecified
/// addresses ([`is_usable`]).
pub fn adapters(vpn_names: &[String], vpn_ranges: &[String]) -> Vec<Adapter> {
    usable(game_list(vpn_names, vpn_ranges))
}

/// The addresses exactly as the game lists them (for [`automatic`]): every IPv4 address of an
/// up, non-loopback interface except 169.254/16. Unlike [`adapters`] this keeps a loopback or
/// unspecified address that a non-loopback interface carries, because the game keeps it too.
pub fn game_list(vpn_names: &[String], vpn_ranges: &[String]) -> Vec<Adapter> {
    classify(system::list(), vpn_names, vpn_ranges)
}

/// [`game_list`] filtered to the addresses that can be offered ([`is_usable`]).
pub fn usable(list: Vec<Adapter>) -> Vec<Adapter> {
    list.into_iter().filter(|a| is_usable(a.address)).collect()
}

/// The game's filter and VPN flag over the system's list: 169.254/16 skipped; a VPN by name, by
/// the adapter's description (Windows), or by address range. One entry per address, so an
/// adapter with several addresses appears once for each.
fn classify(found: Vec<Found>, vpn_names: &[String], vpn_ranges: &[String]) -> Vec<Adapter> {
    found
        .into_iter()
        .filter(|found| !found.address.is_link_local())
        .map(|found| {
            let vpn = is_vpn(&found.name, found.address, vpn_names, vpn_ranges)
                || found.description.as_deref().is_some_and(|d| vpn_name(d, vpn_names));
            Adapter { name: found.name, address: found.address, vpn }
        })
        .collect()
}

/// Every adapter name and (Windows) adapter description the system lists, each once, in the
/// system's order. For hiding them in diagnostic reports; empty when the system cannot list them.
pub fn labels() -> Vec<String> {
    labels_of(system::list())
}

fn labels_of(found: Vec<Found>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for found in found {
        for label in std::iter::once(found.name).chain(found.description) {
            let label = label.trim().to_string();
            if !label.is_empty() && !out.contains(&label) {
                out.push(label);
            }
        }
    }
    out
}

/// What the game's "automatic" address would pick from [`game_list`]: the first VPN adapter,
/// else the first adapter; `None` for an empty list.
pub fn automatic(list: &[Adapter]) -> Option<&Adapter> {
    list.iter().find(|a| a.vpn).or_else(|| list.first())
}

/// One IPv4 address as the system lists it, before filtering.
struct Found {
    name: String,
    /// Windows: the adapter's description (also checked against the VPN names, as the game does).
    description: Option<String>,
    address: Ipv4Addr,
}

#[cfg(windows)]
mod system {
    use super::Found;
    use std::net::Ipv4Addr;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
        IF_TYPE_SOFTWARE_LOOPBACK, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    /// A NUL-terminated UTF-16 string (lossy).
    unsafe fn wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        // SAFETY: the system gives NUL-terminated strings that live as long as the buffer.
        unsafe {
            while *p.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
        }
    }

    pub(super) fn list() -> Vec<Found> {
        let mut out = Vec::new();
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        // u64 elements keep the buffer aligned for IP_ADAPTER_ADDRESSES_LH.
        let mut buffer: Vec<u64> = Vec::new();
        let mut rc = ERROR_BUFFER_OVERFLOW;
        for _ in 0..3 {
            buffer = vec![0u64; (size as usize).div_ceil(8)];
            // SAFETY: the buffer holds `size` bytes; the call fills it or asks for more.
            rc = unsafe {
                GetAdaptersAddresses(
                    u32::from(AF_INET),
                    flags,
                    std::ptr::null(),
                    buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                    &mut size,
                )
            };
            if rc != ERROR_BUFFER_OVERFLOW {
                break;
            }
        }
        if rc != NO_ERROR {
            return out;
        }
        let mut adapter = buffer.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // SAFETY: a linked list inside `buffer`, valid until `buffer` is dropped.
        unsafe {
            while let Some(a) = adapter.as_ref() {
                adapter = a.Next;
                if a.OperStatus != IfOperStatusUp || a.IfType == IF_TYPE_SOFTWARE_LOOPBACK {
                    continue;
                }
                let name = wide(a.FriendlyName);
                let description = wide(a.Description);
                let mut unicast = a.FirstUnicastAddress;
                while let Some(u) = unicast.as_ref() {
                    unicast = u.Next;
                    let sockaddr = u.Address.lpSockaddr;
                    if sockaddr.is_null() || (*sockaddr).sa_family != AF_INET {
                        continue;
                    }
                    let sin = &*sockaddr.cast::<SOCKADDR_IN>();
                    // S_addr is in network order: its bytes in memory are a.b.c.d.
                    let address = Ipv4Addr::from(sin.sin_addr.S_un.S_addr.to_ne_bytes());
                    out.push(Found { name: name.clone(), description: Some(description.clone()), address });
                }
            }
        }
        out
    }
}

#[cfg(unix)]
mod system {
    use super::Found;
    use std::ffi::CStr;
    use std::net::Ipv4Addr;

    pub(super) fn list() -> Vec<Found> {
        let mut out = Vec::new();
        let mut all: *mut libc::ifaddrs = std::ptr::null_mut();
        // SAFETY: getifaddrs fills `all` with a list freed below with freeifaddrs.
        if unsafe { libc::getifaddrs(&mut all) } != 0 {
            return out;
        }
        let mut entry = all;
        // SAFETY: walking the list getifaddrs returned, before freeing it.
        unsafe {
            while let Some(a) = entry.as_ref() {
                entry = a.ifa_next;
                if a.ifa_addr.is_null() || i32::from((*a.ifa_addr).sa_family) != libc::AF_INET {
                    continue;
                }
                let flags = a.ifa_flags as libc::c_int;
                if flags & libc::IFF_LOOPBACK != 0 || flags & libc::IFF_UP == 0 {
                    continue;
                }
                let sin = &*a.ifa_addr.cast::<libc::sockaddr_in>();
                // s_addr is in network order: its bytes in memory are a.b.c.d.
                let address = Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes());
                let name = if a.ifa_name.is_null() { String::new() } else { CStr::from_ptr(a.ifa_name).to_string_lossy().into_owned() };
                out.push(Found { name, description: None, address });
            }
            libc::freeifaddrs(all);
        }
        out
    }
}

#[cfg(not(any(windows, unix)))]
mod system {
    pub(super) fn list() -> Vec<super::Found> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn names() -> Vec<String> {
        strings(&["tailscale", "zerotier", "radmin", "hamachi", "wireguard", "wg0", "ztn", "zt"])
    }

    fn ranges() -> Vec<String> {
        strings(&["100.64.0.0/10", "26.0.0.0/8", "25.0.0.0/8"])
    }

    fn ip(text: &str) -> Ipv4Addr {
        text.parse().unwrap()
    }

    #[test]
    fn cidr_parsing() {
        assert_eq!(parse_cidr("100.64.0.0/10"), Some(Cidr { network: ip("100.64.0.0"), prefix: 10 }));
        assert_eq!(parse_cidr("0.0.0.0/0"), Some(Cidr { network: ip("0.0.0.0"), prefix: 0 }));
        assert_eq!(parse_cidr("10.1.2.3/32").map(|c| c.prefix), Some(32));
        for bad in ["", "10.0.0.0", "10.0.0.0/", "10.0.0.0/33", "10.0.0/8", "10.0.0.0.0/8", "256.0.0.0/8", "10.0.0.0/+8", "10.0.0.0/ 8", "10.0.0.0/008", " 10.0.0.0/8", "a.b.c.d/8", "10.0.0.0/-1"] {
            assert_eq!(parse_cidr(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn cidr_contains() {
        let cgnat = parse_cidr("100.64.0.0/10").unwrap();
        assert!(cgnat.contains(ip("100.64.0.1")));
        assert!(cgnat.contains(ip("100.127.255.255")));
        assert!(!cgnat.contains(ip("100.128.0.0")));
        assert!(!cgnat.contains(ip("100.63.255.255")));
        // Host bits in the network part are ignored.
        assert!(parse_cidr("26.1.2.3/8").unwrap().contains(ip("26.200.0.1")));
        assert!(parse_cidr("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
        let one = parse_cidr("192.168.1.5/32").unwrap();
        assert!(one.contains(ip("192.168.1.5")) && !one.contains(ip("192.168.1.6")));
    }

    #[test]
    fn usable_addresses() {
        assert!(is_usable(ip("192.168.1.20")));
        assert!(is_usable(ip("100.101.102.103")));
        assert!(!is_usable(ip("127.0.0.1")));
        assert!(!is_usable(ip("127.8.0.1")));
        assert!(!is_usable(ip("169.254.10.1")));
        assert!(!is_usable(ip("0.0.0.0")));
        assert!(is_usable(ip("169.253.0.1")));
    }

    #[test]
    fn vpn_name_rule_matches_the_game() {
        let lan = ip("192.168.1.20");
        let n = names();
        // Starts with an entry (any length), ignoring ASCII case.
        for name in ["Tailscale", "tailscale0", "ZeroTier One [abcd]", "Radmin VPN", "wg0", "ZT1234", "ztn5", "Hamachi"] {
            assert!(is_vpn(name, lan, &n, &[]), "{name}");
        }
        // Contains an entry longer than 3 characters.
        assert!(is_vpn("My Tailscale Tunnel", lan, &n, &[]));
        assert!(is_vpn("LogMeIn Hamachi Virtual Ethernet Adapter", lan, &n, &[]));
        assert!(is_vpn("Mullvad WireGuard", lan, &n, &[]));
        // Contains a short entry (3 characters or less) but does not start with it: not a VPN.
        for name in ["Ethernet", "Wi-Fi", "eth0", "enp3s0", "my wg0 link", "Intel(R) ztn", "Blitz", "Local Area Connection"] {
            assert!(!is_vpn(name, lan, &n, &[]), "{name}");
        }
        // Exactly 4 characters is "longer than 3".
        assert!(is_vpn("my abcd link", lan, &strings(&["abcd"]), &[]));
        assert!(!is_vpn("my abc link", lan, &strings(&["abc"]), &[]));
        // Empty entries never match everything.
        assert!(!is_vpn("Ethernet", lan, &strings(&[""]), &[]));
        // Non-ASCII names are compared as bytes after ASCII lower-casing.
        assert!(is_vpn("TAILSCALE-Ä", lan, &n, &[]));
    }

    /// The game's `vpnName` (runtime/net/config.cpp), byte for byte: `std::tolower` on each byte
    /// in the "C" locale (ASCII only), then `rfind(key, 0) == 0 || (strlen(key) > 3 && find)`.
    fn game_vpn_name(name: &str, keys: &[String]) -> bool {
        let lower: Vec<u8> = name.bytes().map(|b| if b.is_ascii_uppercase() { b + 32 } else { b }).collect();
        keys.iter().any(|key| {
            let k = key.as_bytes();
            let starts = lower.len() >= k.len() && &lower[..k.len()] == k;
            let contains = lower.windows(k.len().max(1)).any(|w| w == k);
            starts || (k.len() > 3 && contains)
        })
    }

    #[test]
    fn vpn_name_rule_equals_the_game_for_tricky_names() {
        let lan = ip("192.168.1.20");
        let keys = names();
        let corpus = [
            "wg0", "wg0x", "WG0X", "xwg0", "wg", "wg1", "my-wg0", "zt", "Zt", "zt0", "ztabc", "aztec", "Blitz", "zT9",
            "ztn", "ztnfoo", "foo-ztn", "ztN", "zerotier", "my-zerotier-one", "ZEROTIER", "zero tier", "tailscale",
            "TailScale0", "tail scale", "xtailscalex", "Tailscalé", "TAİLSCALE", "ＴＡＩＬＳＣＡＬＥ", "tailsca",
            "Radmin VPN", "radmi", "Hamachi", "hamach", "LogMeIn Hamachi", "WireGuard Tunnel", "wireguar",
            "", " ", " zt", "eth0", "Ethernet", "Wi-Fi", "Ζt", "zt\u{0}x", "ztü", "üzt", "Ä-zerotier",
        ];
        for name in corpus {
            assert_eq!(is_vpn(name, lan, &keys, &[]), game_vpn_name(name, &keys), "{name:?}");
        }
        // Spot checks of what the corpus pins down.
        assert!(is_vpn("wg0x", lan, &keys, &[]), "starts with wg0");
        assert!(!is_vpn("xwg0", lan, &keys, &[]), "wg0 is 3 characters: prefix only");
        assert!(is_vpn("ztabc", lan, &keys, &[]) && !is_vpn("aztec", lan, &keys, &[]), "zt: prefix only");
        assert!(!is_vpn("TAİLSCALE", lan, &keys, &[]), "only ASCII letters are lower-cased");
        assert!(!is_vpn("ＴＡＩＬＳＣＡＬＥ", lan, &keys, &[]));
        assert!(is_vpn("Ä-zerotier", lan, &keys, &[]), "contains zerotier after a non-ASCII letter");
    }

    fn found(name: &str, description: Option<&str>, address: &str) -> Found {
        Found { name: name.into(), description: description.map(str::to_string), address: ip(address) }
    }

    #[test]
    fn labels_are_names_and_descriptions_once_each() {
        let system = vec![
            found("Ethernet", Some("Intel(R) Ethernet"), "192.168.1.20"),
            found("Ethernet", Some("Intel(R) Ethernet"), "10.0.0.5"),
            found("Alice Home LAN", Some("Realtek PCIe GbE"), "192.168.2.3"),
            found("wlan0", None, "192.168.3.4"),
            found("x", Some("  "), "192.168.4.5"),
        ];
        assert_eq!(
            labels_of(system),
            ["Ethernet", "Intel(R) Ethernet", "Alice Home LAN", "Realtek PCIe GbE", "wlan0", "x"]
        );
        // The real list can be read without error (its content depends on the PC).
        let _ = labels();
    }

    #[test]
    fn the_game_list_and_the_offered_choices() {
        let system = vec![
            // An adapter with several addresses: one entry each, in order.
            found("Ethernet", Some("Intel(R) Ethernet"), "192.168.1.20"),
            found("Ethernet", Some("Intel(R) Ethernet"), "169.254.3.4"),
            found("Ethernet", Some("Intel(R) Ethernet"), "10.0.0.5"),
            // A VPN known only by its description (Windows).
            found("Ethernet 3", Some("ZeroTier Virtual Port"), "10.147.17.4"),
            // A VPN by address range.
            found("Local Area Connection", None, "100.101.1.2"),
            // A loopback address on a non-loopback interface: the game lists it, Recomp Hub
            // does not offer it.
            found("zt-dummy", None, "127.0.0.5"),
            found("unconfigured", None, "0.0.0.0"),
        ];
        let list = classify(system, &names(), &ranges());
        let shown: Vec<(&str, String, bool)> = list.iter().map(|a| (a.name.as_str(), a.address.to_string(), a.vpn)).collect();
        assert_eq!(
            shown,
            [
                ("Ethernet", "192.168.1.20".to_string(), false),
                ("Ethernet", "10.0.0.5".to_string(), false),
                ("Ethernet 3", "10.147.17.4".to_string(), true),
                ("Local Area Connection", "100.101.1.2".to_string(), true),
                ("zt-dummy", "127.0.0.5".to_string(), true),
                ("unconfigured", "0.0.0.0".to_string(), false),
            ]
        );
        assert_eq!(automatic(&list).unwrap().name, "Ethernet 3");
        let offered = usable(list);
        assert_eq!(offered.len(), 4);
        assert!(offered.iter().all(|a| is_usable(a.address)));

        // Automatic is decided on the game's list: a loopback VPN-named address first wins
        // there, as in the game, even though it is not offered as a choice.
        let odd = classify(vec![found("zt-dummy", None, "127.0.0.5"), found("Tailscale", None, "100.64.1.1")], &names(), &ranges());
        assert_eq!(automatic(&odd).unwrap().address, ip("127.0.0.5"));
        assert_eq!(usable(odd).len(), 1);
        // Only 169.254 addresses: nothing to pick, as the game ("No network connection").
        assert!(automatic(&classify(vec![found("Wi-Fi", None, "169.254.9.9")], &names(), &ranges())).is_none());
    }

    #[test]
    fn vpn_range_rule() {
        let n = names();
        let r = ranges();
        assert!(is_vpn("Ethernet 2", ip("100.101.1.2"), &n, &r));
        assert!(is_vpn("Ethernet 2", ip("26.1.2.3"), &n, &r));
        assert!(is_vpn("Ethernet 2", ip("25.1.2.3"), &n, &r));
        assert!(!is_vpn("Ethernet 2", ip("192.168.1.2"), &n, &r));
        assert!(!is_vpn("Ethernet 2", ip("100.128.0.1"), &n, &r));
        // Invalid ranges are ignored, valid ones still apply.
        let mixed = strings(&["nonsense", "10.0.0.0/99", "10.0.0.0/8"]);
        assert!(is_vpn("eth0", ip("10.1.1.1"), &[], &mixed));
        assert!(!is_vpn("eth0", ip("11.1.1.1"), &[], &mixed));
    }

    #[test]
    fn automatic_prefers_the_first_vpn() {
        let a = |name: &str, addr: &str, vpn: bool| Adapter { name: name.into(), address: ip(addr), vpn };
        assert_eq!(automatic(&[]), None);
        let list = [a("Ethernet", "192.168.1.2", false), a("Tailscale", "100.64.1.2", true), a("Radmin VPN", "26.1.1.1", true)];
        assert_eq!(automatic(&list).unwrap().name, "Tailscale");
        let lan = [a("Wi-Fi", "192.168.1.3", false), a("Ethernet", "10.0.0.2", false)];
        assert_eq!(automatic(&lan).unwrap().name, "Wi-Fi");
    }

    #[test]
    fn lists_this_pcs_addresses_without_error() {
        // Smoke test: whatever this machine has, the list holds only usable IPv4 addresses.
        let list = adapters(&names(), &ranges());
        for a in &list {
            assert!(is_usable(a.address), "{a:?}");
            if is_vpn(&a.name, a.address, &names(), &ranges()) {
                assert!(a.vpn, "{a:?}");
            }
        }
    }
}
