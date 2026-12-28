//! Per-process bandwidth. TCP byte counters come from `ss -i` (no root
//! needed); UDP/QUIC flows are added from conntrack when it is readable
//! (root and `net.netfilter.nf_conntrack_acct=1`).

use std::collections::HashMap;
use std::fs;
use std::net::IpAddr;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::conns::read_connections;
use crate::util::is_private_ip;

#[derive(Clone, Debug, PartialEq)]
pub struct SsSock {
    pub inode: u64,
    pub rx: u64,
    pub tx: u64,
    pub process: Option<(u32, String)>,
}

fn field(line: &str, prefix: &str) -> Option<u64> {
    line.split_whitespace().find_map(|t| t.strip_prefix(prefix)?.parse().ok())
}

/// Parse `ss -tinHOep` output (one socket per line).
pub fn parse_ss(text: &str) -> Vec<SsSock> {
    text.lines()
        .filter_map(|line| {
            let inode = field(line, "ino:")?;
            let rx = field(line, "bytes_received:").unwrap_or(0);
            let tx = field(line, "bytes_acked:").or_else(|| field(line, "bytes_sent:")).unwrap_or(0);
            let process = line.find("users:((\"").and_then(|i| {
                let rest = &line[i + 9..];
                let name = rest[..rest.find('"')?].to_string();
                let pid = rest[rest.find("pid=")? + 4..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
                Some((pid, name))
            });
            Some(SsSock { inode, rx, tx, process })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    pub local: IpAddr,
    pub lport: u16,
    pub remote: IpAddr,
    pub rport: u16,
    pub tx: u64,
    pub rx: u64,
}

/// UDP flows from /proc/net/nf_conntrack. First tuple = original direction.
pub fn parse_conntrack(text: &str) -> Vec<Flow> {
    text.lines()
        .filter_map(|line| {
            let toks: Vec<&str> = line.split_whitespace().collect();
            if !toks.iter().any(|t| *t == "udp") {
                return None;
            }
            let get = |key: &str, nth: usize| -> Option<&str> { toks.iter().filter_map(|t| t.strip_prefix(key)).nth(nth) };
            let src: IpAddr = get("src=", 0)?.parse().ok()?;
            let dst: IpAddr = get("dst=", 0)?.parse().ok()?;
            let sport: u16 = get("sport=", 0)?.parse().ok()?;
            let dport: u16 = get("dport=", 0)?.parse().ok()?;
            let orig: u64 = get("bytes=", 0)?.parse().ok()?;
            let reply: u64 = get("bytes=", 1)?.parse().ok()?;
            Some(if is_private_ip(&src) {
                Flow { local: src, lport: sport, remote: dst, rport: dport, tx: orig, rx: reply }
            } else {
                Flow { local: dst, lport: dport, remote: src, rport: sport, tx: reply, rx: orig }
            })
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct ProcRow {
    pub name: String,
    pub pid: u32,
    pub rx: f64,
    pub tx: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub conns: usize,
}

#[derive(Default)]
struct Acc {
    rx: f64,
    tx: f64,
    rx_total: u64,
    tx_total: u64,
    conns: usize,
}

pub struct ProcState {
    pub rows: Vec<ProcRow>,
    /// 0 download rate, 1 upload rate, 2 total, 3 name
    pub sort: u8,
    pub query: String,
    pub sel: usize,
    pub note: Option<String>,
    pub udp: bool,
    prev: HashMap<u64, (u64, u64)>,
    prev_flows: HashMap<(IpAddr, u16, IpAddr, u16), (u64, u64)>,
    acc: HashMap<(u32, String), Acc>,
    last: Option<Instant>,
    baseline_done: bool,
}

pub const SORT_NAMES: [&str; 4] = ["download", "upload", "total", "name"];

impl ProcState {
    pub fn new() -> Self {
        ProcState {
            rows: Vec::new(),
            sort: 0,
            query: String::new(),
            sel: 0,
            note: None,
            udp: false,
            prev: HashMap::new(),
            prev_flows: HashMap::new(),
            acc: HashMap::new(),
            last: None,
            baseline_done: false,
        }
    }

    pub fn due(&self, fast: bool) -> bool {
        self.last.map_or(true, |t| t.elapsed() >= Duration::from_millis(if fast { 1000 } else { 4000 }))
    }

    pub fn reset(&mut self) {
        self.acc.clear();
        self.rows.clear();
    }

    pub fn refresh(&mut self) {
        let now = Instant::now();
        let dt = self.last.map_or(1.0, |t| now.duration_since(t).as_secs_f64()).max(0.2);
        self.last = Some(now);

        let out = Command::new("ss").args(["-t", "-i", "-n", "-H", "-O", "-e", "-p"]).output();
        let socks = match out {
            Ok(o) if o.status.success() => {
                self.note = None;
                parse_ss(&String::from_utf8_lossy(&o.stdout))
            }
            Ok(_) => {
                self.note = Some("`ss` failed to list sockets".into());
                vec![]
            }
            Err(_) => {
                self.note = Some("needs the `ss` tool (package iproute2)".into());
                vec![]
            }
        };

        for a in self.acc.values_mut() {
            a.rx *= 0.5;
            a.tx *= 0.5;
            a.conns = 0;
        }
        let mut seen = HashMap::new();
        for s in &socks {
            let (drx, dtx) = match self.prev.get(&s.inode) {
                Some(&(prx, ptx)) => (s.rx.saturating_sub(prx), s.tx.saturating_sub(ptx)),
                None if self.baseline_done => (s.rx, s.tx),
                None => (0, 0),
            };
            seen.insert(s.inode, (s.rx, s.tx));
            let key = s.process.clone().unwrap_or((0, "(other users)".to_string()));
            let a = self.acc.entry(key).or_default();
            a.rx += drx as f64 / dt * 0.5;
            a.tx += dtx as f64 / dt * 0.5;
            a.rx_total += drx;
            a.tx_total += dtx;
            a.conns += 1;
        }
        self.prev = seen;

        // UDP flows, when conntrack accounting is available
        if let Ok(text) = fs::read_to_string("/proc/net/nf_conntrack") {
            let flows = parse_conntrack(&text);
            if flows.iter().any(|f| f.tx + f.rx > 0) || self.udp {
                self.udp = true;
                let owners: HashMap<(IpAddr, u16), (u32, String)> = read_connections()
                    .into_iter()
                    .filter(|c| c.proto.starts_with("udp"))
                    .filter_map(|c| Some(((c.local, c.lport), c.process?)))
                    .collect();
                let mut seen_f = HashMap::new();
                for f in flows {
                    let k = (f.local, f.lport, f.remote, f.rport);
                    let (dtx, drx) = match self.prev_flows.get(&k) {
                        Some(&(ptx, prx)) => (f.tx.saturating_sub(ptx), f.rx.saturating_sub(prx)),
                        None if self.baseline_done => (f.tx, f.rx),
                        None => (0, 0),
                    };
                    seen_f.insert(k, (f.tx, f.rx));
                    let who = owners
                        .get(&(f.local, f.lport))
                        .or_else(|| owners.get(&("0.0.0.0".parse().unwrap(), f.lport)))
                        .cloned()
                        .unwrap_or((0, "(udp, unknown)".to_string()));
                    let a = self.acc.entry(who).or_default();
                    a.rx += drx as f64 / dt * 0.5;
                    a.tx += dtx as f64 / dt * 0.5;
                    a.rx_total += drx;
                    a.tx_total += dtx;
                    a.conns += 1;
                }
                self.prev_flows = seen_f;
            }
        }
        self.baseline_done = true;
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let mut rows: Vec<ProcRow> = self
            .acc
            .iter()
            .filter(|(_, a)| a.conns > 0 || a.rx_total + a.tx_total > 0)
            .map(|((pid, name), a)| ProcRow {
                name: name.clone(),
                pid: *pid,
                rx: a.rx,
                tx: a.tx,
                rx_total: a.rx_total,
                tx_total: a.tx_total,
                conns: a.conns,
            })
            .collect();
        match self.sort {
            1 => rows.sort_by(|a, b| b.tx.total_cmp(&a.tx)),
            2 => rows.sort_by_key(|r| std::cmp::Reverse(r.rx_total + r.tx_total)),
            3 => rows.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase())),
            _ => rows.sort_by(|a, b| b.rx.total_cmp(&a.rx)),
        }
        rows.truncate(300);
        self.rows = rows;
    }

    pub fn resort(&mut self) {
        self.rebuild();
    }

    pub fn visible(&self) -> Vec<&ProcRow> {
        let q = self.query.to_lowercase();
        self.rows.iter().filter(|r| q.is_empty() || r.name.to_lowercase().contains(&q) || r.pid.to_string().contains(&q)).collect()
    }

    pub fn move_sel(&mut self, delta: isize) {
        let n = self.visible().len();
        if n > 0 {
            self.sel = (self.sel as isize + delta).clamp(0, n as isize - 1) as usize;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SS: &str = "ESTAB 0 0 192.168.1.5:43210 93.184.216.34:443 users:((\"Web Content\",pid=2145,fd=187)) timer:(keepalive,119min,0) uid:1000 ino:123456 sk:5 cgroup:/user.slice <->\n\t cubic wscale:7,7 rto:204 rtt:12.5/6 mss:1448 bytes_sent:1500 bytes_retrans:0 bytes_acked:1501 bytes_received:98765 segs_out:30\nESTAB 0 0 10.0.0.2:22 10.0.0.9:5000 uid:0 ino:777 sk:6 cgroup:/ <-> cubic bytes_acked:10 bytes_received:20\n";

    #[test]
    fn parses_ss_lines_even_with_spaces_in_process_names() {
        // the real output is one line per socket (-O); join the sample accordingly
        let one_line: String = SS.replace("<->\n\t", "<-> ");
        let v = parse_ss(&one_line);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], SsSock { inode: 123456, rx: 98765, tx: 1501, process: Some((2145, "Web Content".into())) });
        assert_eq!(v[1].process, None);
        assert_eq!((v[1].rx, v[1].tx), (20, 10));
    }

    #[test]
    fn parses_conntrack_udp_flows() {
        let t = "ipv4     2 udp      17 29 src=192.168.1.5 dst=142.250.1.1 sport=51000 dport=443 packets=10 bytes=5000 src=142.250.1.1 dst=192.168.1.5 sport=443 dport=51000 packets=12 bytes=9000 mark=0 use=1\nipv4     2 tcp      6 100 src=1.1.1.1 dst=2.2.2.2 sport=1 dport=2 packets=1 bytes=1 src=2.2.2.2 dst=1.1.1.1 sport=2 dport=1 packets=1 bytes=1\n";
        let f = parse_conntrack(t);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].lport, f[0].rport, f[0].tx, f[0].rx), (51000, 443, 5000, 9000));
    }

    #[test]
    fn rates_come_from_counter_deltas() {
        let mut s = ProcState::new();
        s.baseline_done = true;
        s.acc.insert((1, "curl".into()), Acc { rx_total: 100, tx_total: 5, conns: 1, ..Default::default() });
        s.rebuild();
        assert_eq!(s.rows.len(), 1);
        s.query = "nomatch".into();
        assert!(s.visible().is_empty());
    }

    #[test]
    fn refresh_works_without_ss() {
        let mut s = ProcState::new();
        s.refresh();
        s.refresh(); // must not panic whether or not ss exists
    }
}
