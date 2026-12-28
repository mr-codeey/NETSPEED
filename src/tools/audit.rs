//! Security audit: which services are listening for connections from other machines?

use std::collections::HashSet;
use std::net::IpAddr;

use crate::conns::Conn;
use crate::ports::{risk, service, Risk};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Scope {
    /// 0.0.0.0 / :: - reachable on every network the machine is connected to
    AllInterfaces,
    /// bound to one specific non-loopback address
    OneInterface,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub proto: &'static str,
    pub port: u16,
    pub bind: String,
    pub process: Option<String>,
    pub scope: Scope,
    pub risk: Risk,
    pub note: &'static str,
    pub service: Option<&'static str>,
}

pub struct Audit {
    pub findings: Vec<Finding>,
    pub local_only: usize,
}

pub fn audit(conns: &[Conn]) -> Audit {
    let mut seen = HashSet::new();
    let mut findings = Vec::new();
    let mut local_only = 0;
    for c in conns {
        let listening = c.state == "LISTEN" || (c.proto.starts_with("udp") && c.state == "UNCONN" && c.lport != 0);
        if !listening {
            continue;
        }
        let loopback = match c.local {
            IpAddr::V4(v) => v.is_loopback(),
            IpAddr::V6(v) => v.is_loopback(),
        };
        if loopback {
            local_only += 1;
            continue;
        }
        let scope = if c.local.is_unspecified() { Scope::AllInterfaces } else { Scope::OneInterface };
        let proc_name = c.process.as_ref().map(|p| p.1.clone());
        let family = c.proto.trim_end_matches('6');
        if !seen.insert((family, c.lport, proc_name.clone(), scope)) {
            continue;
        }
        let (risk, note) = risk(c.lport);
        findings.push(Finding {
            proto: family_label(family),
            port: c.lport,
            bind: if c.local.is_unspecified() { "*".into() } else { c.local.to_string() },
            process: proc_name,
            scope,
            risk,
            note,
            service: service(c.lport),
        });
    }
    findings.sort_by(|a, b| b.risk.cmp(&a.risk).then(a.port.cmp(&b.port)));
    Audit { findings, local_only }
}

fn family_label(f: &str) -> &'static str {
    if f == "udp" {
        "udp"
    } else {
        "tcp"
    }
}

impl Audit {
    pub fn count(&self, r: Risk) -> usize {
        self.findings.iter().filter(|f| f.risk == r).count()
    }

    /// 0..=100, higher is better.
    pub fn score(&self) -> u32 {
        let penalty = self.count(Risk::High) * 20 + self.count(Risk::Medium) * 5;
        100u32.saturating_sub(penalty as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(proto: &'static str, local: &str, port: u16, state: &'static str) -> Conn {
        Conn {
            proto,
            local: local.parse().unwrap(),
            lport: port,
            remote: "0.0.0.0".parse().unwrap(),
            rport: 0,
            state,
            inode: 1,
            process: Some((1, "svc".into())),
        }
    }

    #[test]
    fn flags_exposed_services_and_ignores_loopback() {
        let conns = vec![
            conn("tcp", "0.0.0.0", 23, "LISTEN"),
            conn("tcp6", "::", 23, "LISTEN"), // duplicate of the above on IPv6
            conn("tcp", "127.0.0.1", 5432, "LISTEN"),
            conn("tcp", "192.168.1.5", 22, "LISTEN"),
            conn("udp", "0.0.0.0", 5353, "UNCONN"),
            conn("tcp", "192.168.1.5", 40000, "ESTABLISHED"),
        ];
        let a = audit(&conns);
        assert_eq!(a.local_only, 1);
        assert_eq!(a.findings.len(), 3);
        assert_eq!(a.findings[0].port, 23);
        assert_eq!(a.findings[0].risk, Risk::High);
        assert_eq!(a.count(Risk::Medium), 1);
        assert_eq!(a.score(), 100 - 20 - 5);
    }
}
