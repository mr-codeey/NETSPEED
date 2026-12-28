//! Wi-Fi information. Uses /proc/net/wireless plus the optional `iw` and
//! `nmcli` tools (neither needs root) for SSID, channel and nearby networks.

use std::collections::VecDeque;
use std::fs;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use crate::alerts::Level;
use crate::util::{data_dir, local_now, run_cmd};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WifiInfo {
    pub iface: String,
    pub ssid: Option<String>,
    pub bssid: Option<String>,
    pub freq_mhz: Option<u32>,
    pub signal_dbm: Option<i32>,
    pub tx_mbps: Option<f64>,
    pub rx_mbps: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessPoint {
    pub in_use: bool,
    pub ssid: String,
    pub bssid: String,
    pub channel: u32,
    pub freq_mhz: u32,
    pub rate: String,
    pub signal_pct: u32,
    pub security: String,
    /// from a deep (root) scan
    pub width: Option<u32>,
    pub stations: Option<u32>,
    pub util_pct: Option<u32>,
    pub country: Option<String>,
    pub deep: bool,
}

pub fn find_wifi_iface() -> Option<String> {
    let rd = fs::read_dir("/sys/class/net").ok()?;
    let mut names: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| fs::metadata(format!("/sys/class/net/{n}/wireless")).is_ok())
        .collect();
    names.sort();
    names.into_iter().next()
}

pub fn band_of(freq: u32) -> &'static str {
    match freq {
        2400..=2500 => "2.4 GHz",
        4900..=5900 => "5 GHz",
        5925..=7125 => "6 GHz",
        _ => "?",
    }
}

pub fn channel_of(freq: u32) -> u32 {
    match freq {
        2484 => 14,
        2400..=2483 => (freq - 2407) / 5,
        5000..=5900 => (freq - 5000) / 5,
        5925..=7125 => (freq - 5950) / 5,
        _ => 0,
    }
}

pub fn quality_label(dbm: i32) -> &'static str {
    match dbm {
        d if d >= -50 => "Excellent",
        d if d >= -60 => "Good",
        d if d >= -70 => "Fair",
        d if d >= -80 => "Weak",
        _ => "Poor",
    }
}

/// Map -90..-30 dBm to 0..1 for graphs and bars.
pub fn dbm_fraction(dbm: f64) -> f64 {
    ((dbm + 90.0) / 60.0).clamp(0.0, 1.0)
}

pub fn parse_iw_link(text: &str, iface: &str) -> WifiInfo {
    let mut w = WifiInfo { iface: iface.to_string(), ..Default::default() };
    let first = |r: &str| r.split_whitespace().next().map(|s| s.to_string());
    for line in text.lines() {
        let l = line.trim();
        if let Some(r) = l.strip_prefix("Connected to ") {
            w.bssid = first(r);
        } else if let Some(r) = l.strip_prefix("SSID: ") {
            w.ssid = Some(r.to_string());
        } else if let Some(r) = l.strip_prefix("freq: ") {
            w.freq_mhz = first(r).and_then(|v| v.parse::<f64>().ok()).map(|f| f as u32);
        } else if let Some(r) = l.strip_prefix("signal: ") {
            w.signal_dbm = first(r).and_then(|v| v.parse().ok());
        } else if let Some(r) = l.strip_prefix("tx bitrate: ") {
            w.tx_mbps = first(r).and_then(|v| v.parse().ok());
        } else if let Some(r) = l.strip_prefix("rx bitrate: ") {
            w.rx_mbps = first(r).and_then(|v| v.parse().ok());
        }
    }
    w
}

/// Signal level (dBm) for `iface` from /proc/net/wireless.
pub fn parse_proc_wireless(text: &str, iface: &str) -> Option<i32> {
    text.lines().skip(2).find_map(|l| {
        let (name, rest) = l.split_once(':')?;
        if name.trim() != iface {
            return None;
        }
        let f: Vec<&str> = rest.split_whitespace().collect();
        f.get(2)?.trim_end_matches('.').parse().ok()
    })
}

/// Split nmcli's terse output on unescaped colons (`\:` is a literal colon).
pub fn split_terse(line: &str) -> Vec<String> {
    let (mut out, mut cur, mut esc) = (Vec::new(), String::new(), false);
    for ch in line.chars() {
        if esc {
            cur.push(ch);
            esc = false;
        } else if ch == '\\' {
            esc = true;
        } else if ch == ':' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    out.push(cur);
    out
}

/// Fields: IN-USE,SSID,BSSID,CHAN,FREQ,RATE,SIGNAL,SECURITY
pub fn parse_nmcli(text: &str) -> Vec<AccessPoint> {
    let mut aps: Vec<AccessPoint> = text
        .lines()
        .filter_map(|l| {
            let f = split_terse(l);
            if f.len() < 8 {
                return None;
            }
            let num = |s: &str| s.split_whitespace().next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            Some(AccessPoint {
                in_use: f[0].trim() == "*",
                ssid: if f[1].is_empty() { "(hidden)".into() } else { f[1].clone() },
                bssid: f[2].clone(),
                channel: num(&f[3]),
                freq_mhz: num(&f[4]),
                rate: f[5].clone(),
                signal_pct: num(&f[6]),
                security: if f[7].is_empty() { "open".into() } else { f[7].clone() },
                ..Default::default()
            })
        })
        .collect();
    aps.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal_pct.cmp(&a.signal_pct)));
    aps
}

fn read_info(iface: &str) -> WifiInfo {
    let mut info = run_cmd("iw", &["dev", iface, "link"])
        .map(|t| parse_iw_link(&t, iface))
        .unwrap_or_else(|| WifiInfo { iface: iface.to_string(), ..Default::default() });
    if info.signal_dbm.is_none() {
        if let Ok(t) = fs::read_to_string("/proc/net/wireless") {
            info.signal_dbm = parse_proc_wireless(&t, iface);
        }
    }
    info
}

fn list_aps(iface: &str, rescan: bool) -> Result<Vec<AccessPoint>, String> {
    if rescan {
        let _ = run_cmd("nmcli", &["dev", "wifi", "rescan", "ifname", iface]);
        thread::sleep(Duration::from_secs(3));
    }
    let args = [
        "-t", "-f", "IN-USE,SSID,BSSID,CHAN,FREQ,RATE,SIGNAL,SECURITY", "dev", "wifi", "list", "ifname", iface,
        "--rescan", "no",
    ];
    run_cmd("nmcli", &args)
        .map(|t| parse_nmcli(&t))
        .ok_or_else(|| "nearby networks need NetworkManager (nmcli)".to_string())
}

/// Parse the output of `iw dev <if> scan` (needs root).
pub fn parse_iw_scan(text: &str) -> Vec<AccessPoint> {
    let mut aps: Vec<AccessPoint> = Vec::new();
    let (mut rsn, mut wpa, mut sae, mut privacy) = (false, false, false, false);
    let finish = |aps: &mut Vec<AccessPoint>, rsn: bool, wpa: bool, sae: bool, privacy: bool| {
        if let Some(ap) = aps.last_mut() {
            ap.security = if sae {
                "WPA3".into()
            } else if rsn {
                "WPA2".into()
            } else if wpa {
                "WPA".into()
            } else if privacy {
                "WEP".into()
            } else {
                "open".into()
            };
            if ap.ssid.is_empty() {
                ap.ssid = "(hidden)".into();
            }
        }
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("BSS ") {
            finish(&mut aps, rsn, wpa, sae, privacy);
            (rsn, wpa, sae, privacy) = (false, false, false, false);
            let bssid = rest.split(|c: char| c == '(' || c.is_whitespace()).next().unwrap_or("").to_string();
            aps.push(AccessPoint { bssid, in_use: rest.contains("-- associated"), deep: true, ..Default::default() });
            continue;
        }
        let Some(ap) = aps.last_mut() else { continue };
        let l = line.trim().trim_start_matches("* ");
        if let Some(v) = l.strip_prefix("freq: ") {
            ap.freq_mhz = v.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()).map(|f| f as u32).unwrap_or(0);
            ap.channel = channel_of(ap.freq_mhz);
        } else if let Some(v) = l.strip_prefix("signal: ") {
            let dbm: f64 = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(-100.0);
            ap.signal_pct = (((dbm + 100.0) * 100.0 / 70.0).clamp(0.0, 100.0)) as u32;
        } else if let Some(v) = l.strip_prefix("SSID:") {
            ap.ssid = v.trim().to_string();
        } else if l.starts_with("capability:") && l.contains("Privacy") {
            privacy = true;
        } else if l.starts_with("RSN:") {
            rsn = true;
        } else if l.starts_with("WPA:") {
            wpa = true;
        } else if l.starts_with("Authentication suites:") && l.contains("SAE") {
            sae = true;
        } else if let Some(v) = l.strip_prefix("channel width:") {
            // "1 (80 MHz)"
            if let Some(mhz) = v.split('(').nth(1).and_then(|x| x.split_whitespace().next()).and_then(|x| x.parse().ok()) {
                ap.width = Some(mhz);
            }
        } else if l.starts_with("secondary channel offset:") && ap.width.is_none() {
            ap.width = Some(if l.contains("no secondary") { 20 } else { 40 });
        } else if let Some(v) = l.strip_prefix("station count:") {
            ap.stations = v.trim().parse().ok();
        } else if let Some(v) = l.strip_prefix("channel utilisation:") {
            if let Some((a, b)) = v.trim().split_once('/') {
                if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    ap.util_pct = Some(a * 100 / b.max(1));
                }
            }
        } else if let Some(v) = l.strip_prefix("Country:") {
            ap.country = v.split_whitespace().next().map(|c| c.to_string());
        }
    }
    finish(&mut aps, rsn, wpa, sae, privacy);
    aps.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal_pct.cmp(&a.signal_pct)));
    aps
}

fn run_deep_scan(iface: &str) -> Result<Vec<AccessPoint>, String> {
    use std::process::Command;
    let direct = Command::new("iw").args(["dev", iface, "scan"]).output().map_err(|_| "needs the `iw` tool (package iw)".to_string())?;
    if direct.status.success() {
        return Ok(parse_iw_scan(&String::from_utf8_lossy(&direct.stdout)));
    }
    match Command::new("sudo").args(["-n", "iw", "dev", iface, "scan"]).output() {
        Ok(o) if o.status.success() => Ok(parse_iw_scan(&String::from_utf8_lossy(&o.stdout))),
        _ => Err("deep scan needs root: start netspeed with sudo, or allow `iw` without a password in sudoers".into()),
    }
}

/// Name of the active Wi-Fi connection profile (NetworkManager).
pub fn active_wifi_connection() -> Option<String> {
    let out = run_cmd("nmcli", &["-t", "-f", "NAME,TYPE", "connection", "show", "--active"])?;
    out.lines().find_map(|l| {
        let f = split_terse(l);
        (f.len() >= 2 && (f[1].contains("wireless") || f[1].contains("wifi"))).then(|| f[0].clone())
    })
}

/// Saved password of the connection, when NetworkManager lets this user read it.
pub fn saved_password(connection: &str) -> Option<String> {
    let out = run_cmd("nmcli", &["-s", "-g", "802-11-wireless-security.psk", "connection", "show", connection])?;
    let p = out.trim().to_string();
    (!p.is_empty()).then_some(p)
}

type ScanMsg = Result<Vec<AccessPoint>, String>;

pub struct WifiEvent {
    pub at: i64,
    pub level: Level,
    pub msg: String,
}

fn events_path() -> std::path::PathBuf {
    data_dir().join("wifi_events.log")
}

pub const SORT_NAMES: [&str; 3] = ["signal", "name", "channel"];

pub struct WifiState {
    pub iface: Option<String>,
    pub info: Option<WifiInfo>,
    pub aps: Vec<AccessPoint>,
    pub sig_hist: VecDeque<f64>,
    pub sel: usize,
    pub note: Option<String>,
    pub scanning: bool,
    pub deep_scanning: bool,
    pub deep_note: Option<String>,
    pub events: VecDeque<WifiEvent>,
    pub show_events: bool,
    pub meter: bool,
    pub query: String,
    pub sort: u8,
    pub last_beep: Instant,
    info_at: Option<Instant>,
    ap_at: Option<Instant>,
    rx: Option<Receiver<ScanMsg>>,
    deep_rx: Option<Receiver<ScanMsg>>,
    prev: Option<(Option<String>, Option<String>, Option<i32>)>,
}

impl WifiState {
    pub fn new() -> Self {
        let mut events = VecDeque::new();
        if let Ok(t) = fs::read_to_string(events_path()) {
            for l in t.lines().rev().take(200).collect::<Vec<_>>().into_iter().rev() {
                let f: Vec<&str> = l.splitn(3, '\t').collect();
                if let (Some(at), Some(lv), Some(msg)) = (f.first().and_then(|x| x.parse().ok()), f.get(1), f.get(2)) {
                    events.push_back(WifiEvent { at, level: if *lv == "W" { Level::Warn } else { Level::Info }, msg: msg.to_string() });
                }
            }
        }
        WifiState {
            iface: find_wifi_iface(),
            info: None,
            aps: Vec::new(),
            sig_hist: VecDeque::new(),
            sel: 0,
            note: None,
            scanning: false,
            deep_scanning: false,
            deep_note: None,
            events,
            show_events: false,
            meter: false,
            query: String::new(),
            sort: 0,
            last_beep: Instant::now(),
            info_at: None,
            ap_at: None,
            rx: None,
            deep_rx: None,
            prev: None,
        }
    }

    fn log_event(&mut self, level: Level, msg: String) {
        let at = local_now();
        if self.events.len() >= 200 {
            self.events.pop_front();
        }
        let _ = fs::create_dir_all(data_dir());
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(events_path()) {
            use std::io::Write;
            let _ = writeln!(f, "{at}\t{}\t{msg}", if level == Level::Warn { "W" } else { "I" });
        }
        self.events.push_back(WifiEvent { at, level, msg });
    }

    /// Compare the new link state with the previous one and log connects,
    /// disconnects and roaming between access points.
    fn track(&mut self, info: &WifiInfo) -> Vec<(Level, String)> {
        let cur = (info.ssid.clone(), info.bssid.clone(), info.signal_dbm);
        let mut out = Vec::new();
        let short = |b: &Option<String>| b.as_deref().map(|x| x.chars().rev().take(8).collect::<String>().chars().rev().collect::<String>()).unwrap_or_default();
        match &self.prev {
            None => {
                if let Some(s) = &cur.0 {
                    out.push((Level::Info, format!("Monitoring Wi-Fi: connected to {s}")));
                }
            }
            Some(prev) => match (&prev.0, &cur.0) {
                (Some(a), None) => out.push((Level::Warn, format!("Wi-Fi disconnected from {a}"))),
                (None, Some(b)) => out.push((Level::Info, format!("Wi-Fi connected to {b} ({} dBm)", cur.2.map_or("?".to_string(), |d| d.to_string())))),
                (Some(a), Some(b)) if a != b => out.push((Level::Info, format!("Wi-Fi switched network: {a} → {b}"))),
                (Some(_), Some(_)) if prev.1.is_some() && cur.1.is_some() && prev.1 != cur.1 => out.push((
                    Level::Info,
                    format!(
                        "Roamed to another access point ...{} → ...{} (signal {} → {} dBm)",
                        short(&prev.1),
                        short(&cur.1),
                        prev.2.map_or("?".to_string(), |d| d.to_string()),
                        cur.2.map_or("?".to_string(), |d| d.to_string())
                    ),
                )),
                _ => {}
            },
        }
        self.prev = Some(cur);
        for (l, m) in &out {
            self.log_event(*l, m.clone());
        }
        out
    }

    /// Cheap to call every frame: it rate-limits itself. Returns new events.
    pub fn tick(&mut self, view_active: bool) -> Vec<(Level, String)> {
        let mut events = Vec::new();
        let Some(iface) = self.iface.clone() else { return events };
        let every = if self.meter { Duration::from_millis(500) } else { Duration::from_secs(2) };
        if self.info_at.map_or(true, |t| t.elapsed() > every) {
            let info = read_info(&iface);
            events = self.track(&info);
            if let Some(dbm) = info.signal_dbm {
                if self.sig_hist.len() >= 600 {
                    self.sig_hist.pop_front();
                }
                self.sig_hist.push_back(dbm as f64);
            }
            self.info = Some(info);
            self.info_at = Some(Instant::now());
        }
        if let Some(rx) = &self.rx {
            if let Ok(msg) = rx.try_recv() {
                self.scanning = false;
                self.rx = None;
                match msg {
                    Ok(aps) => {
                        // keep deep-scan details already learned
                        let old = std::mem::take(&mut self.aps);
                        self.aps = aps;
                        for ap in &mut self.aps {
                            if let Some(o) = old.iter().find(|o| o.deep && o.bssid.eq_ignore_ascii_case(&ap.bssid)) {
                                (ap.width, ap.stations, ap.util_pct, ap.country, ap.deep) =
                                    (o.width, o.stations, o.util_pct, o.country.clone(), true);
                            }
                        }
                        self.note = None;
                    }
                    Err(e) => self.note = Some(e),
                }
            }
        }
        if let Some(rx) = &self.deep_rx {
            if let Ok(msg) = rx.try_recv() {
                self.deep_scanning = false;
                self.deep_rx = None;
                match msg {
                    Ok(deep) => {
                        self.deep_note = Some(format!("deep scan found {} access points", deep.len()));
                        for d in deep {
                            match self.aps.iter_mut().find(|a| a.bssid.eq_ignore_ascii_case(&d.bssid)) {
                                Some(a) => {
                                    (a.width, a.stations, a.util_pct, a.country, a.deep) = (d.width, d.stations, d.util_pct, d.country, true);
                                    if a.security.is_empty() || a.security == "open" {
                                        a.security = d.security;
                                    }
                                }
                                None => self.aps.push(d),
                            }
                        }
                    }
                    Err(e) => self.deep_note = Some(e),
                }
            }
        }
        if view_active && !self.scanning && self.ap_at.map_or(true, |t| t.elapsed() > Duration::from_secs(10)) {
            self.start_list(false);
        }
        events
    }

    fn start_list(&mut self, rescan: bool) {
        let Some(iface) = self.iface.clone() else { return };
        self.scanning = true;
        self.ap_at = Some(Instant::now());
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(list_aps(&iface, rescan));
        });
    }

    pub fn rescan(&mut self) {
        if !self.scanning {
            self.start_list(true);
        }
    }

    /// Full-detail scan with `iw` (hidden networks, channel width, load). Needs root.
    pub fn deep_scan(&mut self) {
        let Some(iface) = self.iface.clone() else { return };
        if self.deep_scanning {
            return;
        }
        self.deep_scanning = true;
        self.deep_note = Some("deep scan running…".into());
        let (tx, rx) = mpsc::channel();
        self.deep_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(run_deep_scan(&iface));
        });
    }

    /// Indices into `aps` after search and sort.
    pub fn visible(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        let mut v: Vec<usize> = (0..self.aps.len())
            .filter(|&i| {
                let a = &self.aps[i];
                q.is_empty() || a.ssid.to_lowercase().contains(&q) || a.bssid.to_lowercase().contains(&q) || a.security.to_lowercase().contains(&q)
            })
            .collect();
        let a = &self.aps;
        match self.sort {
            1 => v.sort_by_key(|&i| a[i].ssid.to_lowercase()),
            2 => v.sort_by_key(|&i| a[i].channel),
            _ => v.sort_by(|&x, &y| a[y].in_use.cmp(&a[x].in_use).then(a[y].signal_pct.cmp(&a[x].signal_pct))),
        }
        v
    }

    pub fn move_sel(&mut self, delta: isize) {
        let n = self.visible().len();
        if n > 0 {
            self.sel = (self.sel as isize + delta).clamp(0, n as isize - 1) as usize;
        }
    }

    /// Number of access points per channel, for the congestion chart.
    pub fn channel_counts(&self, lo: u32, hi: u32, band: &str) -> Vec<(u32, usize)> {
        (lo..=hi)
            .map(|ch| {
                let n = self.aps.iter().filter(|a| a.channel == ch && band_of(a.freq_mhz) == band).count();
                (ch, n)
            })
            .collect()
    }

    /// 0 (poor) ..= 4 (excellent) for the walking-mode pitch.
    pub fn quality_level(dbm: i32) -> u8 {
        match dbm {
            d if d >= -50 => 4,
            d if d >= -60 => 3,
            d if d >= -70 => 2,
            d if d >= -80 => 1,
            _ => 0,
        }
    }

    /// Milliseconds between beeps in walking mode: stronger signal = faster.
    pub fn beep_interval(dbm: i32) -> u64 {
        let f = dbm_fraction(dbm as f64);
        (1600.0 - 1350.0 * f) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iw_link() {
        let t = "Connected to aa:bb:cc:dd:ee:ff (on wlan0)\n\tSSID: Home Net\n\tfreq: 5180\n\tRX: 1 bytes (2 packets)\n\tsignal: -52 dBm\n\trx bitrate: 866.7 MBit/s VHT-MCS 9\n\ttx bitrate: 780.0 MBit/s VHT-MCS 8\n";
        let w = parse_iw_link(t, "wlan0");
        assert_eq!(w.ssid.as_deref(), Some("Home Net"));
        assert_eq!(w.freq_mhz, Some(5180));
        assert_eq!(w.signal_dbm, Some(-52));
        assert_eq!(w.tx_mbps, Some(780.0));
        assert_eq!(w.rx_mbps, Some(866.7));
        assert_eq!(w.bssid.as_deref(), Some("aa:bb:cc:dd:ee:ff"));
        assert_eq!(parse_iw_link("Not connected.\n", "wlan0").ssid, None);
    }

    #[test]
    fn parses_proc_wireless() {
        let t = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\nwlan0: 0000   70.  -40.  -256        0      0      0      0      0        0\n";
        assert_eq!(parse_proc_wireless(t, "wlan0"), Some(-40));
        assert_eq!(parse_proc_wireless(t, "wlan1"), None);
    }

    #[test]
    fn parses_nmcli_terse_output() {
        let t = "*:Home\\:Net:AA\\:BB\\:CC\\:DD\\:EE\\:FF:36:5180 MHz:540 Mbit/s:78:WPA2\n :Cafe:11\\:22\\:33\\:44\\:55\\:66:1:2412 MHz:130 Mbit/s:41:WPA1 WPA2\n::99\\:99\\:99\\:99\\:99\\:99:6:2437 MHz:54 Mbit/s:30:\n";
        let aps = parse_nmcli(t);
        assert_eq!(aps.len(), 3);
        assert!(aps[0].in_use);
        assert_eq!(aps[0].ssid, "Home:Net");
        assert_eq!(aps[0].bssid, "AA:BB:CC:DD:EE:FF");
        assert_eq!(aps[0].channel, 36);
        assert_eq!(aps[0].signal_pct, 78);
        assert_eq!(aps[1].ssid, "Cafe");
        assert_eq!(aps[2].ssid, "(hidden)");
        assert_eq!(aps[2].security, "open");
    }

    #[test]
    fn channels_and_bands() {
        assert_eq!(channel_of(2412), 1);
        assert_eq!(channel_of(2484), 14);
        assert_eq!(channel_of(5180), 36);
        assert_eq!(channel_of(5955), 1);
        assert_eq!(band_of(5180), "5 GHz");
        assert_eq!(quality_label(-45), "Excellent");
        assert_eq!(quality_label(-85), "Poor");
        assert!((dbm_fraction(-60.0) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn parses_a_deep_iw_scan() {
        let t = "BSS aa:bb:cc:dd:ee:ff(on wlan0) -- associated\n\tfreq: 5180\n\tcapability: ESS Privacy SpectrumMgmt (0x1111)\n\tsignal: -52.00 dBm\n\tSSID: Home Net\n\tHT operation:\n\t\t * primary channel: 36\n\t\t * secondary channel offset: above\n\t\t * STA channel width: any\n\tRSN:\t * Version: 1\n\t\t * Authentication suites: SAE\n\tBSS Load:\n\t\t * station count: 5\n\t\t * channel utilisation: 61/255\n\tVHT operation:\n\t\t * channel width: 1 (80 MHz)\n\tCountry: DE\tEnvironment: Indoor/Outdoor\nBSS 11:22:33:44:55:66(on wlan0)\n\tfreq: 2412\n\tsignal: -80.00 dBm\n\tSSID: \n\tcapability: ESS (0x0401)\n";
        let v = parse_iw_scan(t);
        assert_eq!(v.len(), 2);
        let a = &v[0];
        assert!(a.in_use && a.deep);
        assert_eq!((a.ssid.as_str(), a.channel, a.width, a.stations, a.util_pct), ("Home Net", 36, Some(80), Some(5), Some(23)));
        assert_eq!((a.security.as_str(), a.country.as_deref()), ("WPA3", Some("DE")));
        assert_eq!(a.signal_pct, 68);
        let h = &v[1];
        assert_eq!((h.ssid.as_str(), h.security.as_str(), h.channel), ("(hidden)", "open", 1));
    }

    #[test]
    fn walking_mode_levels_and_beeps() {
        assert_eq!(WifiState::quality_level(-45), 4);
        assert_eq!(WifiState::quality_level(-85), 0);
        assert!(WifiState::beep_interval(-40) < WifiState::beep_interval(-85));
    }

    #[test]
    fn roaming_and_disconnects_are_logged() {
        let mut w = WifiState::new();
        w.iface = None;
        let mut info = WifiInfo { iface: "w".into(), ssid: Some("Home".into()), bssid: Some("aa:aa:aa:aa:aa:01".into()), signal_dbm: Some(-50), ..Default::default() };
        assert_eq!(w.track(&info).len(), 1);
        info.bssid = Some("aa:aa:aa:aa:aa:02".into());
        info.signal_dbm = Some(-60);
        let ev = w.track(&info);
        assert!(ev[0].1.contains("Roamed") && ev[0].0 == Level::Info);
        info.ssid = None;
        let ev = w.track(&info);
        assert_eq!(ev[0].0, Level::Warn);
    }
}
