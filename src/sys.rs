//! Linux system information read from /proc and /sys.

use std::fs;
use std::net::{Ipv4Addr, UdpSocket};

/// (interface, rx_bytes, tx_bytes) for every interface in /proc/net/dev.
pub fn read_counters() -> Vec<(String, u64, u64)> {
    let Ok(text) = fs::read_to_string("/proc/net/dev") else {
        return Vec::new();
    };
    parse_proc_net_dev(&text)
}

pub fn parse_proc_net_dev(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .skip(2)
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let f: Vec<&str> = rest.split_whitespace().collect();
            if f.len() < 9 {
                return None;
            }
            Some((name.trim().to_string(), f[0].parse().ok()?, f[8].parse().ok()?))
        })
        .collect()
}

struct Route {
    iface: String,
    dest: u32,
    gateway: u32,
    mask: u32,
}

fn routes() -> Vec<Route> {
    let Ok(text) = fs::read_to_string("/proc/net/route") else {
        return Vec::new();
    };
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 8 {
                return None;
            }
            let h = |s: &str| u32::from_str_radix(s, 16).ok();
            Some(Route { iface: f[0].to_string(), dest: h(f[1])?, gateway: h(f[2])?, mask: h(f[7])? })
        })
        .collect()
}

/// /proc/net/route stores addresses as host-order (little-endian) hex.
fn route_ip(v: u32) -> Ipv4Addr {
    Ipv4Addr::from(v.to_le_bytes())
}

pub fn default_iface() -> Option<String> {
    routes().into_iter().find(|r| r.dest == 0).map(|r| r.iface)
}

pub fn default_gateway() -> Option<Ipv4Addr> {
    routes().into_iter().find(|r| r.dest == 0 && r.gateway != 0).map(|r| route_ip(r.gateway))
}

/// Network address and prefix length of the subnet attached to `iface`.
pub fn iface_subnet(iface: &str) -> Option<(Ipv4Addr, u8)> {
    routes()
        .into_iter()
        .find(|r| r.iface == iface && r.dest != 0 && r.gateway == 0)
        .map(|r| (route_ip(r.dest), r.mask.count_ones() as u8))
}

pub fn first_real_iface() -> Option<String> {
    read_counters().into_iter().map(|c| c.0).find(|n| n != "lo")
}

pub fn iface_is_up(iface: &str) -> bool {
    fs::read_to_string(format!("/sys/class/net/{iface}/operstate"))
        .map(|s| matches!(s.trim(), "up" | "unknown"))
        .unwrap_or(false)
}

pub fn iface_mac(iface: &str) -> Option<String> {
    fs::read_to_string(format!("/sys/class/net/{iface}/address")).ok().map(|s| s.trim().to_string())
}

/// Local IPv4 address of the default route. Connecting a UDP socket sends no packets.
pub fn local_ip() -> String {
    local_ipv4().map(|i| i.to_string()).unwrap_or_else(|| "-".into())
}

pub fn local_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("1.1.1.1:80").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v4) => Some(v4),
        _ => None,
    }
}

/// Real network cards (they have a `device` link in /sys), not docker/veth/bridges.
pub fn physical_ifaces() -> Vec<String> {
    let Ok(rd) = fs::read_dir("/sys/class/net") else {
        return Vec::new();
    };
    rd.flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n != "lo" && fs::metadata(format!("/sys/class/net/{n}/device")).is_ok())
        .collect()
}

/// Total (rx, tx) bytes over all physical interfaces; falls back to the default one.
pub fn sum_physical() -> (u64, u64) {
    let counters = read_counters();
    let phys = physical_ifaces();
    let pick: Vec<&(String, u64, u64)> = if phys.is_empty() {
        let d = default_iface().unwrap_or_default();
        counters.iter().filter(|c| c.0 == d).collect()
    } else {
        counters.iter().filter(|c| phys.contains(&c.0)).collect()
    };
    pick.iter().fold((0, 0), |a, c| (a.0 + c.1, a.1 + c.2))
}

pub fn boot_time() -> u64 {
    fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| l.strip_prefix("btime ").and_then(|v| v.trim().parse().ok()))
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_net_dev() {
        let sample = "Inter-|   Receive\n face |bytes packets errs drop fifo frame compressed multicast|bytes\n  eth0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0\n";
        assert_eq!(parse_proc_net_dev(sample), vec![("eth0".to_string(), 1000, 2000)]);
    }

    #[test]
    fn route_addresses_are_little_endian() {
        assert_eq!(route_ip(0x0102_00C0), Ipv4Addr::new(192, 0, 2, 1));
    }
}
