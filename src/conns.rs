//! Open network connections from /proc/net/{tcp,tcp6,udp,udp6}, matched to
//! the owning process through /proc/<pid>/fd.

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Conn {
    pub proto: &'static str,
    pub local: IpAddr,
    pub lport: u16,
    pub remote: IpAddr,
    pub rport: u16,
    pub state: &'static str,
    pub inode: u64,
    pub process: Option<(u32, String)>,
}

pub fn tcp_state(code: &str) -> &'static str {
    match code {
        "01" => "ESTABLISHED",
        "02" => "SYN_SENT",
        "03" => "SYN_RECV",
        "04" => "FIN_WAIT1",
        "05" => "FIN_WAIT2",
        "06" => "TIME_WAIT",
        "07" => "CLOSE",
        "08" => "CLOSE_WAIT",
        "09" => "LAST_ACK",
        "0A" => "LISTEN",
        "0B" => "CLOSING",
        _ => "UNKNOWN",
    }
}

/// "0100007F:1F90" -> (127.0.0.1, 8080). IPv6 is four little-endian 32-bit words.
pub fn parse_addr(s: &str) -> Option<(IpAddr, u16)> {
    let (ip, port) = s.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let ip = match ip.len() {
        8 => IpAddr::V4(Ipv4Addr::from(u32::from_str_radix(ip, 16).ok()?.to_le_bytes())),
        32 => {
            let mut b = [0u8; 16];
            for i in 0..4 {
                let w = u32::from_str_radix(&ip[i * 8..i * 8 + 8], 16).ok()?;
                b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
            }
            let v6 = Ipv6Addr::from(b);
            match v6.to_ipv4_mapped() {
                Some(v4) => IpAddr::V4(v4),
                None => IpAddr::V6(v6),
            }
        }
        _ => return None,
    };
    Some((ip, port))
}

pub fn parse_table(text: &str, proto: &'static str) -> Vec<Conn> {
    let udp = proto.starts_with("udp");
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 10 {
                return None;
            }
            let (local, lport) = parse_addr(f[1])?;
            let (remote, rport) = parse_addr(f[2])?;
            let state = if udp {
                if f[3] == "01" {
                    "ESTABLISHED"
                } else {
                    "UNCONN"
                }
            } else {
                tcp_state(f[3])
            };
            Some(Conn { proto, local, lport, remote, rport, state, inode: f[9].parse().ok()?, process: None })
        })
        .collect()
}

pub fn socket_owners() -> HashMap<u64, (u32, String)> {
    let mut map = HashMap::new();
    let Ok(rd) = fs::read_dir("/proc") else { return map };
    for e in rd.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
        let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        let mut comm: Option<String> = None;
        for fd in fds.flatten() {
            let Ok(target) = fs::read_link(fd.path()) else { continue };
            let target = target.to_string_lossy().to_string();
            let Some(inode) =
                target.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']')).and_then(|n| n.parse::<u64>().ok())
            else {
                continue;
            };
            let name = comm
                .get_or_insert_with(|| {
                    fs::read_to_string(format!("/proc/{pid}/comm")).map(|s| s.trim().to_string()).unwrap_or_default()
                })
                .clone();
            map.entry(inode).or_insert((pid, name));
        }
    }
    map
}

fn state_rank(s: &str) -> u8 {
    match s {
        "ESTABLISHED" => 0,
        "SYN_SENT" | "SYN_RECV" => 1,
        "LISTEN" => 2,
        "UNCONN" => 4,
        _ => 3,
    }
}

pub fn read_connections() -> Vec<Conn> {
    let mut all = Vec::new();
    for (proto, path) in [
        ("tcp", "/proc/net/tcp"),
        ("tcp6", "/proc/net/tcp6"),
        ("udp", "/proc/net/udp"),
        ("udp6", "/proc/net/udp6"),
    ] {
        if let Ok(text) = fs::read_to_string(path) {
            all.extend(parse_table(&text, proto));
        }
    }
    let owners = socket_owners();
    for c in &mut all {
        c.process = owners.get(&c.inode).cloned();
    }
    all.sort_by(|a, b| {
        state_rank(a.state)
            .cmp(&state_rank(b.state))
            .then_with(|| a.process.as_ref().map(|p| &p.1).cmp(&b.process.as_ref().map(|p| &p.1)))
            .then_with(|| a.rport.cmp(&b.rport))
    });
    all
}

pub fn service_name(port: u16) -> Option<&'static str> {
    if let Some(n) = crate::ports::service(port) {
        return Some(n);
    }
    Some(match port {
        22 => "ssh",
        25 | 587 => "smtp",
        53 => "dns",
        67 | 68 => "dhcp",
        80 => "http",
        110 => "pop3",
        123 => "ntp",
        143 | 993 => "imap",
        443 => "https",
        445 => "smb",
        631 => "ipp",
        853 => "dot",
        1883 => "mqtt",
        3306 => "mysql",
        5222 => "xmpp",
        5353 => "mdns",
        5432 => "postgres",
        6379 => "redis",
        8080 | 8443 => "http-alt",
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ConnFilter {
    All,
    Established,
    Listening,
    Udp,
}

impl ConnFilter {
    pub fn next(self) -> Self {
        match self {
            ConnFilter::All => ConnFilter::Established,
            ConnFilter::Established => ConnFilter::Listening,
            ConnFilter::Listening => ConnFilter::Udp,
            ConnFilter::Udp => ConnFilter::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ConnFilter::All => "all",
            ConnFilter::Established => "established",
            ConnFilter::Listening => "listening",
            ConnFilter::Udp => "udp",
        }
    }

    fn keep(self, c: &Conn) -> bool {
        match self {
            ConnFilter::All => true,
            ConnFilter::Established => c.state == "ESTABLISHED" && c.proto.starts_with("tcp"),
            ConnFilter::Listening => c.state == "LISTEN",
            ConnFilter::Udp => c.proto.starts_with("udp"),
        }
    }
}

pub struct ConnsState {
    pub all: Vec<Conn>,
    pub filter: ConnFilter,
    pub sel: usize,
    pub query: String,
    /// 0 state, 1 process, 2 remote, 3 local port
    pub sort: u8,
    at: Option<Instant>,
}

pub const SORT_NAMES: [&str; 4] = ["state", "process", "remote", "port"];

impl ConnsState {
    pub fn new() -> Self {
        ConnsState { all: Vec::new(), filter: ConnFilter::All, sel: 0, query: String::new(), sort: 0, at: None }
    }

    pub fn refresh_if_due(&mut self) {
        if self.at.map_or(true, |t| t.elapsed() > Duration::from_secs(2)) {
            self.all = read_connections();
            self.at = Some(Instant::now());
        }
    }

    pub fn visible(&self) -> Vec<&Conn> {
        let q = self.query.to_lowercase();
        let mut v: Vec<&Conn> = self
            .all
            .iter()
            .filter(|c| self.filter.keep(c))
            .filter(|c| {
                q.is_empty()
                    || c.process.as_ref().map_or(false, |p| p.1.to_lowercase().contains(&q) || p.0.to_string() == q)
                    || format!("{}:{} {}:{} {} {}", c.local, c.lport, c.remote, c.rport, c.state, c.proto).to_lowercase().contains(&q)
            })
            .collect();
        match self.sort {
            1 => v.sort_by_key(|c| c.process.as_ref().map(|p| p.1.to_lowercase()).unwrap_or_else(|| "~".into())),
            2 => v.sort_by_key(|c| (c.remote.to_string(), c.rport)),
            3 => v.sort_by_key(|c| c.lport),
            _ => {}
        }
        v
    }

    pub fn count(&self, state: &str) -> usize {
        self.all.iter().filter(|c| c.state == state && c.proto.starts_with("tcp")).count()
    }

    pub fn move_sel(&mut self, delta: isize) {
        let n = self.visible().len();
        if n == 0 {
            self.sel = 0;
            return;
        }
        self.sel = (self.sel as isize + delta).clamp(0, n as isize - 1) as usize;
    }
}

/// (exe path, command line) of a process, when readable.
pub fn proc_details(pid: u32) -> (Option<String>, Option<String>) {
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().to_string());
    let cmd = fs::read(format!("/proc/{pid}/cmdline"))
        .ok()
        .map(|b| String::from_utf8_lossy(&b).replace('\0', " ").trim().to_string())
        .filter(|s| !s.is_empty());
    (exe, cmd)
}

pub fn is_local(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local() || v.is_unspecified(),
        IpAddr::V6(v) => v.is_loopback() || v.is_unspecified() || (v.segments()[0] & 0xfe00) == 0xfc00,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipv4_and_ipv6_addresses() {
        assert_eq!(parse_addr("0100007F:1F90"), Some(("127.0.0.1".parse().unwrap(), 8080)));
        // ::1 as printed by the kernel
        assert_eq!(parse_addr("00000000000000000000000001000000:0016"), Some(("::1".parse().unwrap(), 22)));
        // ::ffff:192.168.1.5 is shown as plain IPv4
        assert_eq!(
            parse_addr("0000000000000000FFFF00000501A8C0:01BB"),
            Some(("192.168.1.5".parse().unwrap(), 443))
        );
    }

    #[test]
    fn parses_a_tcp_table() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 12345 1 0000000000000000 100 0 0 10 0\n   1: 0501A8C0:D2A0 5DB8D822:01BB 01 00000000:00000000 02:000A7214 00000000  1000        0 67890 2 0000000000000000 20 4 30 10 -1\n";
        let v = parse_table(t, "tcp");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].state, "LISTEN");
        assert_eq!(v[1].state, "ESTABLISHED");
        assert_eq!(v[1].rport, 443);
        assert_eq!(v[1].remote.to_string(), "34.216.184.93");
    }

    #[test]
    fn reads_this_machine_without_panicking() {
        let _ = read_connections();
    }
}
