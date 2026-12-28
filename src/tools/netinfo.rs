//! Public IP / ISP / IPv6 information and the DNS leak check.

use std::fs;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpStream};
use std::thread;
use std::time::Duration;

use crate::dns;
use crate::lookup::{fetch_geo, rdns, Geo};
use crate::util::{json_field, run_cmd};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TraceInfo {
    pub ip: String,
    pub loc: String,
    pub colo: String,
    pub warp: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MetaInfo {
    pub ip: String,
    pub asn: String,
    pub org: String,
    pub country: String,
    pub city: String,
    pub region: String,
    pub colo: String,
}

#[derive(Clone, Debug, Default)]
pub struct PublicInfo {
    pub v4: Option<TraceInfo>,
    pub v6: Option<TraceInfo>,
    pub meta: Option<MetaInfo>,
    pub local_v6: Vec<String>,
    pub v6_reachable: Option<bool>,
    pub vpn_ifaces: Vec<String>,
}

pub fn parse_trace(text: &str) -> Option<TraceInfo> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
    Some(TraceInfo {
        ip: get("ip=")?,
        loc: get("loc=").unwrap_or_default(),
        colo: get("colo=").unwrap_or_default(),
        warp: matches!(get("warp=").as_deref(), Some("on") | Some("plus")),
    })
}

pub fn parse_meta(text: &str) -> MetaInfo {
    let f = |k: &str| json_field(text, k).unwrap_or_default();
    MetaInfo {
        ip: f("clientIp"),
        asn: f("asn"),
        org: f("asOrganization"),
        country: f("country"),
        city: f("city"),
        region: f("region"),
        colo: f("colo"),
    }
}

/// Global IPv6 addresses configured on this machine (/proc/net/if_inet6).
pub fn local_v6() -> Vec<String> {
    fs::read_to_string("/proc/net/if_inet6")
        .map(|t| parse_if_inet6(&t))
        .unwrap_or_default()
}

pub fn parse_if_inet6(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 || f[3] != "00" || f[0].len() != 32 {
                return None;
            }
            let groups: Vec<u16> = (0..8).filter_map(|i| u16::from_str_radix(&f[0][i * 4..i * 4 + 4], 16).ok()).collect();
            let a: [u16; 8] = groups.try_into().ok()?;
            Some(format!("{} ({})", Ipv6Addr::from(a), f[5]))
        })
        .collect()
}

pub fn vpn_ifaces() -> Vec<String> {
    let Ok(rd) = fs::read_dir("/sys/class/net") else { return vec![] };
    let prefixes = ["tun", "tap", "wg", "ppp", "proton", "nordlynx", "tailscale", "zt", "mullvad", "vpn", "utun"];
    rd.flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| prefixes.iter().any(|p| n.starts_with(p)))
        .filter(|n| {
            fs::read_to_string(format!("/sys/class/net/{n}/operstate")).map(|s| matches!(s.trim(), "up" | "unknown")).unwrap_or(false)
        })
        .collect()
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs(5)).user_agent("netspeed/2.0").build()
}

fn get(url: &str) -> Option<String> {
    agent().get(url).call().ok()?.into_string().ok()
}

pub fn gather() -> PublicInfo {
    let t4 = thread::spawn(|| {
        get("https://1.1.1.1/cdn-cgi/trace").or_else(|| get("https://www.cloudflare.com/cdn-cgi/trace")).and_then(|t| parse_trace(&t))
    });
    let t6 = thread::spawn(|| get("https://[2606:4700:4700::1111]/cdn-cgi/trace").and_then(|t| parse_trace(&t)));
    let tm = thread::spawn(|| get("https://speed.cloudflare.com/meta").map(|t| parse_meta(&t)));
    let reach = thread::spawn(|| {
        let a: SocketAddr = "[2606:4700:4700::1111]:443".parse().unwrap();
        TcpStream::connect_timeout(&a, Duration::from_secs(3)).is_ok()
    });
    PublicInfo {
        v4: t4.join().ok().flatten(),
        v6: t6.join().ok().flatten(),
        meta: tm.join().ok().flatten(),
        local_v6: local_v6(),
        v6_reachable: reach.join().ok(),
        vpn_ifaces: vpn_ifaces(),
    }
}

// ───────────── DNS leak check ─────────────

#[derive(Clone, Debug)]
pub struct LeakRow {
    pub resolver: IpAddr,
    pub label: String,
    pub egress: Option<IpAddr>,
    pub host: Option<String>,
    pub geo: Option<Geo>,
}

#[derive(Clone, Debug, Default)]
pub struct LeakResult {
    pub rows: Vec<LeakRow>,
    pub verdict: String,
    pub bad: bool,
}

/// True when two organisation names share their first meaningful word.
pub fn same_org(a: &str, b: &str) -> bool {
    let word = |s: &str| {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .find(|w| w.len() >= 3 && !["the", "inc", "ltd", "llc", "corp"].contains(w))
            .map(|w| w.to_string())
    };
    match (word(a), word(b)) {
        (Some(x), Some(y)) => x == y || (x.len() >= 5 && y.starts_with(&x)) || (y.len() >= 5 && x.starts_with(&y)),
        _ => false,
    }
}

pub fn verdict(rows: &[LeakRow], public_org: Option<&str>, vpn: &[String]) -> (String, bool) {
    let orgs: Vec<String> = rows.iter().filter_map(|r| r.geo.as_ref().map(|g| g.org.clone())).filter(|o| !o.is_empty()).collect();
    if rows.iter().all(|r| r.egress.is_none()) {
        return ("Could not tell: the resolvers did not answer the lookup (offline, or they block it).".into(), false);
    }
    if !vpn.is_empty() {
        if let Some(p) = public_org {
            if let Some(o) = orgs.iter().find(|o| !same_org(o, p)) {
                return (format!("Possible DNS leak: VPN interface ({}) is up, but DNS is answered through {o}, not {p}.", vpn.join(", ")), true);
            }
            if !orgs.is_empty() {
                return (format!("OK: DNS goes out through {p}, the same network as your VPN traffic."), false);
            }
        }
        return (format!("VPN interface ({}) is up. Owner of the DNS egress addresses could not be checked.", vpn.join(", ")), false);
    }
    let mut uniq = orgs.clone();
    uniq.dedup();
    if uniq.is_empty() {
        "Your DNS queries leave through the addresses listed above.".into()
    } else {
        format!("Your DNS queries are answered through {}.", uniq.join(", "))
    }
    .pipe(|v| (v, false))
}

trait Pipe: Sized {
    fn pipe<R>(self, f: impl FnOnce(Self) -> R) -> R {
        f(self)
    }
}
impl<T> Pipe for T {}

fn resolvectl_upstreams() -> Vec<IpAddr> {
    let Some(t) = run_cmd("resolvectl", &["status"]) else { return vec![] };
    let mut v: Vec<IpAddr> = Vec::new();
    for l in t.lines() {
        let l = l.trim();
        if let Some(r) = l.strip_prefix("DNS Servers:").or_else(|| l.strip_prefix("Current DNS Server:")) {
            for tok in r.split_whitespace() {
                if let Ok(ip) = tok.split('%').next().unwrap_or("").parse::<IpAddr>() {
                    if !v.contains(&ip) {
                        v.push(ip);
                    }
                }
            }
        }
    }
    v
}

/// Resolve `whoami.akamai.net` through each configured resolver: the answer is
/// the address that resolver uses to reach the internet.
pub fn leak_test(public_org: Option<String>, vpn: Vec<String>) -> LeakResult {
    let mut targets: Vec<(IpAddr, String)> = dns::system_resolvers().into_iter().map(|i| (i, "configured".to_string())).collect();
    for ip in resolvectl_upstreams() {
        if !targets.iter().any(|t| t.0 == ip) {
            targets.push((ip, "systemd-resolved upstream".into()));
        }
    }
    let handles: Vec<_> = targets
        .into_iter()
        .map(|(ip, label)| {
            thread::spawn(move || {
                let egress = dns::whoami(ip);
                let host = egress.and_then(rdns);
                let geo = egress.and_then(fetch_geo);
                LeakRow { resolver: ip, label, egress, host, geo }
            })
        })
        .collect();
    let rows: Vec<LeakRow> = handles.into_iter().filter_map(|h| h.join().ok()).collect();
    let (verdict, bad) = verdict(&rows, public_org.as_deref(), &vpn);
    LeakResult { rows, verdict, bad }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cloudflare_trace_and_meta() {
        let t = parse_trace("fl=1f1\nh=1.1.1.1\nip=203.0.113.9\nts=1\nvisit_scheme=https\ncolo=FRA\nloc=DE\nwarp=off\n").unwrap();
        assert_eq!((t.ip.as_str(), t.loc.as_str(), t.colo.as_str(), t.warp), ("203.0.113.9", "DE", "FRA", false));
        assert!(parse_trace("nothing").is_none());
        let m = parse_meta(r#"{"hostname":"speed.cloudflare.com","clientIp":"203.0.113.9","asn":64500,"asOrganization":"Example ISP","colo":"FRA","country":"DE","city":"Berlin","region":"Berlin"}"#);
        assert_eq!((m.ip.as_str(), m.asn.as_str(), m.org.as_str(), m.city.as_str()), ("203.0.113.9", "64500", "Example ISP", "Berlin"));
    }

    #[test]
    fn parses_if_inet6() {
        let t = "20010db8000000000000000000000001 02 40 00 80   eth0\nfe800000000000000000000000000001 02 40 20 80   eth0\n";
        assert_eq!(parse_if_inet6(t), vec!["2001:db8::1 (eth0)".to_string()]);
    }

    fn row(org: &str) -> LeakRow {
        LeakRow {
            resolver: "10.0.0.1".parse().unwrap(),
            label: "x".into(),
            egress: Some("9.9.9.9".parse().unwrap()),
            host: None,
            geo: Some(Geo { cc: "US".into(), country: "US".into(), city: "".into(), org: org.into() }),
        }
    }

    #[test]
    fn verdicts() {
        assert!(same_org("Cloudflare, Inc.", "CLOUDFLARENET"));
        assert!(!same_org("Google LLC", "Example ISP"));
        let (v, bad) = verdict(&[row("Google LLC")], Some("Example ISP"), &["wg0".to_string()]);
        assert!(bad && v.contains("Possible DNS leak"));
        let (_, bad) = verdict(&[row("Example ISP GmbH")], Some("Example ISP"), &["wg0".to_string()]);
        assert!(!bad);
        let (v, bad) = verdict(&[row("Quad9")], Some("Example ISP"), &[]);
        assert!(!bad && v.contains("Quad9"));
        let mut r = row("x");
        r.egress = None;
        assert!(verdict(&[r], None, &[]).0.contains("Could not tell"));
    }
}
