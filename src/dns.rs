//! Minimal DNS client over UDP. Used by the DNS benchmark, the DNS leak check
//! and mDNS discovery.

use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const TYPE_A: u16 = 1;
pub const TYPE_PTR: u16 = 12;
pub const TYPE_TXT: u16 = 16;
pub const TYPE_AAAA: u16 = 28;
pub const TYPE_SRV: u16 = 33;

#[derive(Clone, Debug, PartialEq)]
pub enum RData {
    A(Ipv4Addr),
    Aaaa(Ipv6Addr),
    Ptr(String),
    Srv { port: u16, target: String },
    Txt(Vec<String>),
    Other,
}

#[derive(Clone, Debug)]
pub struct Rr {
    pub name: String,
    #[allow(dead_code)]
    pub rtype: u16,
    pub data: RData,
}

#[derive(Clone, Debug, Default)]
pub struct Message {
    pub id: u16,
    pub flags: u16,
    pub answers: Vec<Rr>,
    pub authority: Vec<Rr>,
    pub additional: Vec<Rr>,
}

impl Message {
    pub fn rcode(&self) -> u8 {
        (self.flags & 0xF) as u8
    }

    pub fn all(&self) -> impl Iterator<Item = &Rr> {
        self.answers.iter().chain(&self.authority).chain(&self.additional)
    }
}

pub fn random_u16() -> u16 {
    static COUNTER: AtomicU32 = AtomicU32::new(0x1234_5678);
    let n = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(1);
    let mut x = n ^ COUNTER.fetch_add(0x9E37_79B9, Ordering::Relaxed);
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    (x ^ (x >> 16)) as u16
}

pub fn build_query(id: u16, name: &str, qtype: u16, qclass: u16, recursion: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(32 + name.len());
    v.extend_from_slice(&id.to_be_bytes());
    v.extend_from_slice(&(if recursion { 0x0100u16 } else { 0 }).to_be_bytes());
    v.extend_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    for label in name.trim_end_matches('.').split('.').filter(|l| !l.is_empty()) {
        let b = label.as_bytes();
        let n = b.len().min(63);
        v.push(n as u8);
        v.extend_from_slice(&b[..n]);
    }
    v.push(0);
    v.extend_from_slice(&qtype.to_be_bytes());
    v.extend_from_slice(&qclass.to_be_bytes());
    v
}

fn read_name(buf: &[u8], pos: &mut usize) -> Option<String> {
    let mut out = String::new();
    let mut p = *pos;
    let mut jumped = false;
    let mut jumps = 0;
    loop {
        let len = *buf.get(p)? as usize;
        if len == 0 {
            p += 1;
            break;
        }
        if len & 0xC0 == 0xC0 {
            let b2 = *buf.get(p + 1)? as usize;
            if !jumped {
                *pos = p + 2;
            }
            jumped = true;
            p = ((len & 0x3F) << 8) | b2;
            jumps += 1;
            if jumps > 16 {
                return None;
            }
            continue;
        }
        let label = buf.get(p + 1..p + 1 + len)?;
        if !out.is_empty() {
            out.push('.');
        }
        out.push_str(&String::from_utf8_lossy(label));
        p += 1 + len;
    }
    if !jumped {
        *pos = p;
    }
    Some(out)
}

fn be16(buf: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*buf.get(at)?, *buf.get(at + 1)?]))
}

fn read_rr(buf: &[u8], pos: &mut usize) -> Option<Rr> {
    let name = read_name(buf, pos)?;
    let rtype = be16(buf, *pos)?;
    let rdlen = be16(buf, *pos + 8)? as usize;
    let start = *pos + 10;
    let r = buf.get(start..start + rdlen)?;
    let data = match rtype {
        TYPE_A if rdlen == 4 => RData::A(Ipv4Addr::new(r[0], r[1], r[2], r[3])),
        TYPE_AAAA if rdlen == 16 => {
            let mut b = [0u8; 16];
            b.copy_from_slice(r);
            RData::Aaaa(Ipv6Addr::from(b))
        }
        TYPE_PTR => {
            let mut p = start;
            RData::Ptr(read_name(buf, &mut p)?)
        }
        TYPE_SRV if rdlen >= 7 => {
            let mut p = start + 6;
            RData::Srv { port: be16(buf, start + 4)?, target: read_name(buf, &mut p)? }
        }
        TYPE_TXT => {
            let mut out = Vec::new();
            let mut i = 0;
            while i < r.len() {
                let l = r[i] as usize;
                let end = (i + 1 + l).min(r.len());
                out.push(String::from_utf8_lossy(&r[i + 1..end]).to_string());
                i = end;
            }
            RData::Txt(out)
        }
        _ => RData::Other,
    };
    *pos = start + rdlen;
    Some(Rr { name, rtype, data })
}

pub fn parse_message(buf: &[u8]) -> Option<Message> {
    if buf.len() < 12 {
        return None;
    }
    let mut m = Message { id: be16(buf, 0)?, flags: be16(buf, 2)?, ..Default::default() };
    let (qd, an, ns, ar) = (be16(buf, 4)?, be16(buf, 6)?, be16(buf, 8)?, be16(buf, 10)?);
    let mut pos = 12;
    for _ in 0..qd {
        read_name(buf, &mut pos)?;
        pos += 4;
    }
    for (count, section) in [(an, 0), (ns, 1), (ar, 2)] {
        for _ in 0..count {
            let Some(rr) = read_rr(buf, &mut pos) else { return Some(m) };
            match section {
                0 => m.answers.push(rr),
                1 => m.authority.push(rr),
                _ => m.additional.push(rr),
            }
        }
    }
    Some(m)
}

/// Send one query and wait for the matching reply.
pub fn query(server: SocketAddr, name: &str, qtype: u16, timeout: Duration) -> Result<(Message, Duration), String> {
    let bind = if server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let sock = UdpSocket::bind(bind).map_err(|e| e.to_string())?;
    sock.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let id = random_u16();
    let q = build_query(id, name, qtype, 1, true);
    let t = Instant::now();
    sock.send_to(&q, server).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 2048];
    loop {
        match sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                if let Some(m) = parse_message(&buf[..n]) {
                    if m.id == id {
                        return Ok((m, t.elapsed()));
                    }
                }
                if t.elapsed() > timeout {
                    return Err("timeout".into());
                }
            }
            Err(_) => return Err("timeout".into()),
        }
    }
}

pub fn system_resolvers() -> Vec<IpAddr> {
    fs::read_to_string("/etc/resolv.conf")
        .map(|t| parse_resolv_conf(&t))
        .unwrap_or_default()
}

pub fn parse_resolv_conf(text: &str) -> Vec<IpAddr> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            (it.next()? == "nameserver").then(|| it.next()?.split('%').next()?.parse().ok()).flatten()
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct BenchRow {
    pub name: String,
    pub ip: IpAddr,
    pub system: bool,
    pub first_ms: Option<f64>,
    pub repeat_ms: Option<f64>,
    pub ok: u32,
    pub total: u32,
}

const BENCH_DOMAINS: [&str; 8] =
    ["google.com", "youtube.com", "facebook.com", "amazon.com", "wikipedia.org", "cloudflare.com", "github.com", "netflix.com"];

/// Public resolvers plus the ones this machine is configured to use.
pub fn bench_targets(gateway: Option<IpAddr>) -> Vec<(String, IpAddr, bool)> {
    let mut v: Vec<(String, IpAddr, bool)> = Vec::new();
    for ip in system_resolvers() {
        let label = if ip.to_string() == "127.0.0.53" { "system (systemd-resolved)".to_string() } else { format!("system {ip}") };
        v.push((label, ip, true));
    }
    if let Some(g) = gateway {
        if !v.iter().any(|t| t.1 == g) {
            v.push(("router".into(), g, false));
        }
    }
    for (name, ip) in [
        ("Cloudflare", "1.1.1.1"),
        ("Google", "8.8.8.8"),
        ("Quad9", "9.9.9.9"),
        ("OpenDNS", "208.67.222.222"),
        ("AdGuard", "94.140.14.14"),
    ] {
        let ip: IpAddr = ip.parse().unwrap();
        if !v.iter().any(|t| t.1 == ip) {
            v.push((name.to_string(), ip, false));
        }
    }
    v
}

/// Query 8 popular names twice; the 2nd pass shows what a cached answer costs.
pub fn bench_resolver(name: String, ip: IpAddr, system: bool) -> BenchRow {
    let addr = SocketAddr::new(ip, 53);
    let mut row = BenchRow { name, ip, system, first_ms: None, repeat_ms: None, ok: 0, total: 0 };
    for pass in 0..2 {
        let mut times = Vec::new();
        for d in BENCH_DOMAINS {
            row.total += 1;
            if let Ok((m, t)) = query(addr, d, TYPE_A, Duration::from_millis(1500)) {
                if m.rcode() == 0 && !m.answers.is_empty() {
                    row.ok += 1;
                    times.push(t.as_secs_f64() * 1000.0);
                }
            }
        }
        if !times.is_empty() {
            let avg = times.iter().sum::<f64>() / times.len() as f64;
            if pass == 0 {
                row.first_ms = Some(avg);
            } else {
                row.repeat_ms = Some(avg);
            }
        }
    }
    row
}

/// Ask `whoami.akamai.net` through `server`: the answer is the address the
/// resolver used to reach the internet, i.e. who really sees your DNS queries.
pub fn whoami(server: IpAddr) -> Option<IpAddr> {
    let (m, _) = query(SocketAddr::new(server, 53), "whoami.akamai.net", TYPE_A, Duration::from_secs(3)).ok()?;
    m.answers.iter().find_map(|r| match r.data {
        RData::A(a) => Some(IpAddr::V4(a)),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny fake DNS server answering every A query with 1.2.3.4.
    fn spawn_mock() -> SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = sock.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            while let Ok((n, from)) = sock.recv_from(&mut buf) {
                let mut r = buf[..n].to_vec();
                r[2] = 0x81;
                r[3] = 0x80;
                r[7] = 1; // one answer
                r.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 1, 2, 3, 4]);
                let _ = sock.send_to(&r, from);
            }
        });
        addr
    }

    #[test]
    fn query_round_trip_against_a_mock_server() {
        let addr = spawn_mock();
        let (m, t) = query(addr, "example.com", TYPE_A, Duration::from_secs(2)).unwrap();
        assert_eq!(m.rcode(), 0);
        assert_eq!(m.answers[0].data, RData::A(Ipv4Addr::new(1, 2, 3, 4)));
        assert_eq!(m.answers[0].name, "example.com");
        assert!(t < Duration::from_secs(2));
    }

    #[test]
    fn benchmark_against_a_mock_server() {
        let addr = spawn_mock();
        // bench_resolver always uses port 53, so exercise query() directly
        let (m, _) = query(addr, "github.com", TYPE_A, Duration::from_secs(1)).unwrap();
        assert_eq!(m.answers.len(), 1);
    }

    #[test]
    fn name_compression_and_record_types() {
        // header + question "a.b" + PTR answer whose rdata is a pointer to the question name
        let mut p = vec![0, 1, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
        p.extend_from_slice(&[1, b'a', 1, b'b', 0, 0, 12, 0, 1]);
        p.extend_from_slice(&[0xC0, 12, 0, 12, 0, 1, 0, 0, 0, 5, 0, 2, 0xC0, 12]);
        let m = parse_message(&p).unwrap();
        assert_eq!(m.answers[0].data, RData::Ptr("a.b".into()));
        assert!(parse_message(&[1, 2, 3]).is_none());
    }

    #[test]
    fn query_packet_layout() {
        let q = build_query(0xABCD, "a.bc", TYPE_A, 1, true);
        assert_eq!(&q[..4], &[0xAB, 0xCD, 1, 0]);
        assert_eq!(&q[12..], &[1, b'a', 2, b'b', b'c', 0, 0, 1, 0, 1]);
    }

    #[test]
    fn resolv_conf_parsing() {
        let v = parse_resolv_conf("# x\nnameserver 8.8.8.8\nnameserver fe80::1%eth0\noptions edns0\n");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].to_string(), "8.8.8.8");
    }
}
