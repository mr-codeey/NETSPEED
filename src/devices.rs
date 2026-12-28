//! Local-network device discovery, names, notes and presence history.
//! No root needed: a burst of tiny UDP packets makes the kernel ARP the whole
//! subnet, /proc/net/arp is read, then mDNS and UPnP add friendly names.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::mpsc::{self, Receiver};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use crate::discovery::{self, Found};
use crate::sys::{default_gateway, iface_mac, iface_subnet, local_ipv4};
use crate::util::{data_dir, local_now, run_cmd};

#[derive(Clone, Debug)]
pub struct RawDevice {
    pub ip: Ipv4Addr,
    pub mac: String,
    pub name: String,
    pub is_gateway: bool,
    pub is_me: bool,
    pub found: Option<Found>,
}

pub struct ScanResult {
    pub devices: Vec<RawDevice>,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Device {
    pub ip: Ipv4Addr,
    pub mac: String,
    pub vendor: String,
    /// reverse-DNS name
    pub name: String,
    /// name announced through mDNS / UPnP
    pub friendly: String,
    pub kind: String,
    pub model: String,
    pub services: Vec<String>,
    pub nick: String,
    pub note: String,
    pub first_seen: i64,
    pub last_seen: i64,
    pub is_gateway: bool,
    pub is_me: bool,
    pub online: bool,
    pub new_until: Option<Instant>,
    pub misses: u32,
}

impl Device {
    pub fn blank(ip: Ipv4Addr, mac: String) -> Device {
        Device {
            ip,
            mac,
            vendor: String::new(),
            name: String::new(),
            friendly: String::new(),
            kind: String::new(),
            model: String::new(),
            services: Vec::new(),
            nick: String::new(),
            note: String::new(),
            first_seen: 0,
            last_seen: 0,
            is_gateway: false,
            is_me: false,
            online: false,
            new_until: None,
            misses: 0,
        }
    }

    pub fn is_new(&self) -> bool {
        self.new_until.map_or(false, |t| Instant::now() < t)
    }

    /// nickname > mDNS/UPnP name > reverse DNS > manufacturer
    pub fn display_name(&self) -> String {
        [&self.nick, &self.friendly, &self.name, &self.vendor]
            .into_iter()
            .find(|s| !s.is_empty())
            .cloned()
            .unwrap_or_default()
    }

    /// Stable pseudo-random value used to place the device on the radar.
    pub fn hash(&self) -> u64 {
        self.mac.bytes().fold(1469598103934665603u64, |h, b| (h ^ b as u64).wrapping_mul(1099511628211))
    }

    pub fn matches(&self, q: &str) -> bool {
        if q.is_empty() {
            return true;
        }
        let q = q.to_lowercase();
        [self.ip.to_string(), self.mac.clone(), self.display_name(), self.vendor.clone(), self.kind.clone(), self.model.clone(), self.note.clone()]
            .iter()
            .any(|f| f.to_lowercase().contains(&q))
    }
}

// ───────────── OUI vendor database (optional, from hwdata / ieee-data) ─────────────

const OUI_PATHS: [&str; 5] = [
    "/usr/share/hwdata/oui.txt",
    "/usr/share/ieee-data/oui.txt",
    "/var/lib/ieee-data/oui.txt",
    "/usr/share/misc/oui.txt",
    "/usr/share/nmap/nmap-mac-prefixes",
];

pub fn parse_oui(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        if line.contains("(base 16)") {
            continue;
        }
        let (prefix, vendor) = if let Some((p, v)) = line.split_once("(hex)") {
            (p.trim().replace('-', ""), v.trim())
        } else {
            let mut it = line.splitn(2, char::is_whitespace);
            (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").trim())
        };
        if prefix.len() == 6 && prefix.chars().all(|c| c.is_ascii_hexdigit()) && !vendor.is_empty() {
            map.insert(prefix.to_uppercase(), vendor.to_string());
        }
    }
    map
}

fn oui() -> &'static HashMap<String, String> {
    static OUI: OnceLock<HashMap<String, String>> = OnceLock::new();
    OUI.get_or_init(|| {
        for p in OUI_PATHS {
            if let Ok(t) = fs::read_to_string(p) {
                let m = parse_oui(&t);
                if !m.is_empty() {
                    return m;
                }
            }
        }
        HashMap::new()
    })
}

/// A MAC with the "locally administered" bit set is randomised (phones do this).
pub fn is_private_mac(mac: &str) -> bool {
    u8::from_str_radix(mac.get(0..2).unwrap_or("00"), 16).map_or(false, |b| b & 0x02 != 0)
}

pub fn vendor_of(mac: &str) -> String {
    if is_private_mac(mac) {
        return "Private / random MAC".into();
    }
    let key: String = mac.chars().filter(|c| *c != ':').take(6).collect::<String>().to_uppercase();
    oui().get(&key).cloned().unwrap_or_default()
}

// ───────────── scanning ─────────────

pub fn parse_arp(text: &str, iface: &str) -> Vec<(Ipv4Addr, String)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 || f[5] != iface || f[2] == "0x0" || f[3] == "00:00:00:00:00:00" {
                return None;
            }
            Some((f[0].parse().ok()?, f[3].to_lowercase()))
        })
        .collect()
}

fn mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix as u32)
    }
}

fn scan(iface: &str) -> ScanResult {
    let me_ip = local_ipv4();
    let (net, prefix) = match (iface_subnet(iface), me_ip) {
        (Some(x), _) => x,
        (None, Some(ip)) => (ip, 24),
        (None, None) => return ScanResult { devices: vec![], error: Some(format!("{iface} has no IPv4 network")) },
    };
    // Never sweep more than a /24 (254 hosts), centred on our own address.
    let eff = prefix.max(24);
    let anchor = me_ip.unwrap_or(net);
    let base = u32::from(anchor) & mask(eff);
    let hosts = (1u32 << (32 - eff as u32)).saturating_sub(2);

    // friendly names (mDNS + UPnP) are collected while the ARP table fills
    let disc = thread::spawn(discovery::discover);

    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        for i in 1..=hosts {
            let ip = Ipv4Addr::from(base + i);
            if Some(ip) != me_ip {
                let _ = sock.send_to(&[0u8], (ip, 9));
            }
            if i % 64 == 0 {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    thread::sleep(Duration::from_millis(1500));

    let arp = fs::read_to_string("/proc/net/arp").unwrap_or_default();
    let gateway = default_gateway();
    let mut devices: Vec<RawDevice> = parse_arp(&arp, iface)
        .into_iter()
        .map(|(ip, mac)| RawDevice { ip, mac, name: String::new(), is_gateway: Some(ip) == gateway, is_me: false, found: None })
        .collect();
    if let (Some(ip), Some(mac)) = (me_ip, iface_mac(iface)) {
        devices.retain(|d| d.ip != ip);
        devices.push(RawDevice { ip, mac: mac.to_lowercase(), name: String::new(), is_gateway: false, is_me: true, found: None });
    }

    // Reverse-DNS names, in parallel, with a hard deadline.
    let (tx, rx) = mpsc::channel();
    for d in &devices {
        let (tx, ip) = (tx.clone(), d.ip);
        thread::spawn(move || {
            let name = run_cmd("getent", &["hosts", &ip.to_string()])
                .and_then(|o| o.split_whitespace().nth(1).map(|s| s.to_string()));
            let _ = tx.send((ip, name));
        });
    }
    drop(tx);
    let deadline = Instant::now() + Duration::from_millis(2500);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok((ip, Some(name))) => {
                if let Some(d) = devices.iter_mut().find(|d| d.ip == ip) {
                    d.name = name;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let found = disc.join().unwrap_or_default();
    for d in &mut devices {
        d.found = found.get(&d.ip).cloned();
    }
    ScanResult { devices, error: None }
}

// ───────────── state, persistence, history ─────────────

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

pub struct DevicesState {
    pub list: Vec<Device>,
    pub scanning: bool,
    pub last_scan: Option<Instant>,
    pub error: Option<String>,
    pub sel: usize,
    pub query: String,
    /// 0 ip, 1 name, 2 status, 3 last seen
    pub sort: u8,
    pub have_vendor_db: bool,
    rx: Option<Receiver<ScanResult>>,
    baseline: bool,
    /// online periods per MAC as (start, end); end 0 = still online
    intervals: HashMap<String, Vec<(i64, i64)>>,
}

pub const SORT_NAMES: [&str; 4] = ["IP", "name", "status", "last seen"];

impl DevicesState {
    pub fn new() -> Self {
        let mut s = DevicesState {
            list: Vec::new(),
            scanning: false,
            last_scan: None,
            error: None,
            sel: 0,
            query: String::new(),
            sort: 0,
            have_vendor_db: OUI_PATHS.iter().any(|p| fs::metadata(p).is_ok()),
            rx: None,
            baseline: false,
            intervals: HashMap::new(),
        };
        s.load();
        s
    }

    fn path() -> std::path::PathBuf {
        data_dir().join("devices.tsv")
    }

    fn load(&mut self) {
        let old_known = fs::read_to_string(data_dir().join("devices.txt")).ok();
        let text = fs::read_to_string(Self::path()).ok();
        self.baseline = text.is_some() || old_known.is_some();
        if let Some(t) = &old_known {
            for mac in t.lines().map(str::trim).filter(|m| !m.is_empty()) {
                let mut d = Device::blank(Ipv4Addr::UNSPECIFIED, mac.to_string());
                d.vendor = vendor_of(mac);
                self.list.push(d);
            }
        }
        let Some(text) = text else { return };
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            match f.as_slice() {
                ["D", mac, ip, nick, note, first, last] => {
                    self.list.retain(|d| d.mac != *mac);
                    let mut d = Device::blank(ip.parse().unwrap_or(Ipv4Addr::UNSPECIFIED), mac.to_string());
                    d.nick = nick.to_string();
                    d.note = note.to_string();
                    d.first_seen = first.parse().unwrap_or(0);
                    d.last_seen = last.parse().unwrap_or(0);
                    d.vendor = vendor_of(mac);
                    self.list.push(d);
                }
                ["I", mac, on, off] => {
                    if let (Ok(on), Ok(off)) = (on.parse(), off.parse()) {
                        self.intervals.entry(mac.to_string()).or_default().push((on, off));
                    }
                }
                _ => {}
            }
        }
        // a run that ended without closing its interval ends at the last time we saw the device
        for d in &self.list {
            if let Some(v) = self.intervals.get_mut(&d.mac) {
                for iv in v.iter_mut().filter(|iv| iv.1 == 0) {
                    iv.1 = d.last_seen.max(iv.0);
                }
            }
        }
        self.list.sort_by_key(|d| u32::from(d.ip));
    }

    pub fn save(&self) {
        let mut out = String::new();
        let cutoff = local_now() - 30 * 86_400;
        for d in &self.list {
            out += &format!("D\t{}\t{}\t{}\t{}\t{}\t{}\n", d.mac, d.ip, clean(&d.nick), clean(&d.note), d.first_seen, d.last_seen);
        }
        for (mac, v) in &self.intervals {
            let recent: Vec<&(i64, i64)> = v.iter().filter(|iv| iv.1 == 0 || iv.1 >= cutoff).collect();
            for (on, off) in recent.iter().rev().take(300).rev() {
                out += &format!("I\t{mac}\t{on}\t{off}\n");
            }
        }
        let _ = fs::create_dir_all(data_dir());
        let _ = fs::write(Self::path(), out);
    }

    pub fn start_scan(&mut self, iface: &str) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let iface = iface.to_string();
        thread::spawn(move || {
            let _ = tx.send(scan(&iface));
        });
    }

    /// Collect a finished scan. Returns one message per newly seen device.
    pub fn poll(&mut self) -> Vec<String> {
        let result = match &self.rx {
            Some(rx) => match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return vec![],
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scanning = false;
                    self.rx = None;
                    return vec![];
                }
            },
            None => return vec![],
        };
        self.rx = None;
        self.scanning = false;
        self.last_scan = Some(Instant::now());
        self.error = result.error;
        if self.error.is_none() {
            self.merge(result.devices)
        } else {
            vec![]
        }
    }

    fn merge(&mut self, raws: Vec<RawDevice>) -> Vec<String> {
        let now = local_now();
        let mut alerts = Vec::new();
        let seen: HashSet<String> = raws.iter().map(|r| r.mac.clone()).collect();
        for raw in raws {
            let found = raw.found.clone().unwrap_or_default();
            let idx = match self.list.iter().position(|d| d.mac == raw.mac) {
                Some(i) => i,
                None => {
                    let mut d = Device::blank(raw.ip, raw.mac.clone());
                    d.vendor = vendor_of(&raw.mac);
                    d.first_seen = now;
                    if self.baseline && !raw.is_me {
                        d.new_until = Some(Instant::now() + Duration::from_secs(120));
                        let who = [&found.name, &raw.name, &d.vendor, &raw.mac].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
                        alerts.push(format!("New device on the network: {} ({})", raw.ip, who));
                    }
                    self.list.push(d);
                    self.list.len() - 1
                }
            };
            let d = &mut self.list[idx];
            if !d.online {
                self.intervals.entry(d.mac.clone()).or_default().push((now, 0));
            }
            d.ip = raw.ip;
            d.online = true;
            d.misses = 0;
            d.last_seen = now;
            d.is_gateway = raw.is_gateway;
            d.is_me = raw.is_me;
            if !raw.name.is_empty() {
                d.name = raw.name;
            }
            if !found.name.is_empty() {
                d.friendly = found.name;
            }
            if !found.kind.is_empty() {
                d.kind = found.kind;
            }
            if !found.model.is_empty() {
                d.model = found.model;
            }
            if !found.services.is_empty() {
                d.services = found.services;
            }
            if d.is_gateway && d.kind.is_empty() {
                d.kind = "Router".into();
            }
        }
        // two missed scans in a row = gone (phones nap and miss single ARP probes)
        for d in &mut self.list {
            if !seen.contains(&d.mac) && d.online {
                d.misses += 1;
                if d.misses >= 2 {
                    d.online = false;
                    if let Some(iv) = self.intervals.get_mut(&d.mac).and_then(|v| v.last_mut()) {
                        if iv.1 == 0 {
                            iv.1 = d.last_seen.max(iv.0);
                        }
                    }
                }
            }
        }
        self.baseline = true;
        self.list.sort_by_key(|d| u32::from(d.ip));
        self.save();
        alerts
    }

    pub fn online_count(&self) -> usize {
        self.list.iter().filter(|d| d.online).count()
    }

    /// Indices into `list` after search and sort.
    pub fn visible(&self) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.list.len()).filter(|&i| self.list[i].matches(&self.query)).collect();
        let l = &self.list;
        match self.sort {
            1 => v.sort_by_key(|&i| (l[i].display_name().to_lowercase().is_empty(), l[i].display_name().to_lowercase())),
            2 => v.sort_by_key(|&i| (!l[i].online, u32::from(l[i].ip))),
            3 => v.sort_by_key(|&i| std::cmp::Reverse(l[i].last_seen)),
            _ => v.sort_by_key(|&i| u32::from(l[i].ip)),
        }
        v
    }

    pub fn selected(&self) -> Option<&Device> {
        self.visible().get(self.sel).map(|&i| &self.list[i])
    }

    pub fn selected_mac(&self) -> Option<String> {
        self.selected().map(|d| d.mac.clone())
    }

    pub fn move_sel(&mut self, delta: isize) {
        let n = self.visible().len();
        if n > 0 {
            self.sel = (self.sel as isize + delta).clamp(0, n as isize - 1) as usize;
        }
    }

    pub fn set_nick(&mut self, mac: &str, v: &str) {
        if let Some(d) = self.list.iter_mut().find(|d| d.mac == mac) {
            d.nick = clean(v.trim());
        }
        self.save();
    }

    pub fn set_note(&mut self, mac: &str, v: &str) {
        if let Some(d) = self.list.iter_mut().find(|d| d.mac == mac) {
            d.note = clean(v.trim());
        }
        self.save();
    }

    /// Fraction of each cell (over the last 24 h, oldest first) the device was online.
    pub fn presence(&self, mac: &str, cells: usize, now: i64) -> Vec<f64> {
        let window = 86_400i64;
        let start = now - window;
        let cell = window as f64 / cells.max(1) as f64;
        let ivs = self.intervals.get(mac).cloned().unwrap_or_default();
        (0..cells)
            .map(|c| {
                let (a, b) = (start as f64 + c as f64 * cell, start as f64 + (c + 1) as f64 * cell);
                let on: f64 = ivs
                    .iter()
                    .map(|&(s, e)| {
                        let e = if e == 0 { now } else { e } as f64;
                        (e.min(b) - (s as f64).max(a)).max(0.0)
                    })
                    .sum();
                (on / cell).min(1.0)
            })
            .collect()
    }

    /// (times seen online in 24 h, total seconds online in 24 h)
    pub fn day_summary(&self, mac: &str, now: i64) -> (usize, i64) {
        let start = now - 86_400;
        let ivs = self.intervals.get(mac).cloned().unwrap_or_default();
        let mut n = 0;
        let mut secs = 0;
        for (s, e) in ivs {
            let e = if e == 0 { now } else { e };
            if e > start {
                n += 1;
                secs += e.min(now) - s.max(start);
            }
        }
        (n, secs.max(0))
    }

    #[cfg(test)]
    pub fn test_intervals(&mut self, mac: &str, v: Vec<(i64, i64)>) {
        self.intervals.insert(mac.to_string(), v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(ip: &str, mac: &str) -> RawDevice {
        RawDevice { ip: ip.parse().unwrap(), mac: mac.into(), name: String::new(), is_gateway: false, is_me: false, found: None }
    }

    fn state() -> DevicesState {
        DevicesState {
            list: vec![],
            scanning: false,
            last_scan: None,
            error: None,
            sel: 0,
            query: String::new(),
            sort: 0,
            have_vendor_db: false,
            rx: None,
            baseline: true,
            intervals: HashMap::new(),
        }
    }

    #[test]
    fn parses_arp_table() {
        let t = "IP address       HW type     Flags       HW address            Mask     Device\n192.168.1.1      0x1         0x2         AA:BB:CC:00:11:22     *        wlan0\n192.168.1.9      0x1         0x0         00:00:00:00:00:00     *        wlan0\n10.0.0.2         0x1         0x2         AA:BB:CC:00:11:33     *        eth0\n";
        let v = parse_arp(t, "wlan0");
        assert_eq!(v, vec![("192.168.1.1".parse().unwrap(), "aa:bb:cc:00:11:22".to_string())]);
    }

    #[test]
    fn detects_random_macs_and_parses_oui() {
        assert!(is_private_mac("da:a1:19:00:00:01"));
        assert!(!is_private_mac("28:6f:b9:00:00:01"));
        let m = parse_oui("28-6F-B9   (hex)\t\tNokia\n286FB9     (base 16)\t\tNokia\n");
        assert_eq!(m.get("286FB9").map(|s| s.as_str()), Some("Nokia"));
    }

    #[test]
    fn new_devices_alert_and_nicknames_win() {
        let mut s = state();
        let alerts = s.merge(vec![raw("192.168.1.5", "aa:bb:cc:00:00:05")]);
        assert_eq!(alerts.len(), 1);
        assert!(s.list[0].is_new());
        s.list[0].name = "host.lan".into();
        assert_eq!(s.list[0].display_name(), "host.lan");
        s.list[0].friendly = "Kitchen TV".into();
        assert_eq!(s.list[0].display_name(), "Kitchen TV");
        s.list[0].nick = "Mum's TV".into();
        assert_eq!(s.list[0].display_name(), "Mum's TV");
        assert!(s.list[0].matches("kitchen") || s.list[0].matches("mum"));
        assert!(!s.list[0].matches("zzz"));
    }

    #[test]
    fn goes_offline_after_two_missed_scans_and_records_history() {
        let mut s = state();
        s.merge(vec![raw("192.168.1.5", "aa:bb:cc:00:00:05")]);
        s.merge(vec![]);
        assert!(s.list[0].online, "one miss is tolerated");
        s.merge(vec![]);
        assert!(!s.list[0].online);
        let iv = &s.intervals["aa:bb:cc:00:00:05"];
        assert_eq!(iv.len(), 1);
        assert!(iv[0].1 != 0);
        s.merge(vec![raw("192.168.1.5", "aa:bb:cc:00:00:05")]);
        assert_eq!(s.intervals["aa:bb:cc:00:00:05"].len(), 2);
    }

    #[test]
    fn presence_bar_and_summary() {
        let mut s = state();
        let now = 1_000_000;
        s.test_intervals("m", vec![(now - 3600 * 12, now - 3600 * 6), (now - 3600, 0)]);
        let bar = s.presence("m", 24, now);
        assert_eq!(bar.len(), 24);
        assert!(bar[12] > 0.99 && bar[17] > 0.99); // now-12h .. now-6h
        assert!(bar[3] < 0.01 && bar[19] < 0.01);
        assert!(bar[23] > 0.99);
        let (n, secs) = s.day_summary("m", now);
        assert_eq!(n, 2);
        assert_eq!(secs, 3600 * 6 + 3600);
    }

    #[test]
    fn search_and_sort() {
        let mut s = state();
        s.merge(vec![raw("192.168.1.9", "aa:00:00:00:00:09"), raw("192.168.1.2", "aa:00:00:00:00:02")]);
        assert_eq!(s.list[s.visible()[0]].ip.to_string(), "192.168.1.2");
        s.query = "192.168.1.9".into();
        assert_eq!(s.visible().len(), 1);
    }

    #[test]
    fn scan_of_the_sandbox_network_does_not_panic() {
        let _ = scan("eth0");
    }
}
