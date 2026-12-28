//! Traceroute using the system `tracepath` (iputils, no root needed) or `traceroute`.

use std::io::{BufRead, BufReader};
use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

use super::ToolMsg;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hop {
    pub n: u32,
    pub addr: Option<String>,
    pub rtts: Vec<f64>,
    pub timeouts: u32,
}

impl Hop {
    pub fn avg(&self) -> Option<f64> {
        (!self.rtts.is_empty()).then(|| self.rtts.iter().sum::<f64>() / self.rtts.len() as f64)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HopUpdate {
    pub n: u32,
    pub addr: Option<String>,
    pub rtts: Vec<f64>,
    pub timeouts: u32,
}

/// Understands both `tracepath -n` ("3:  10.0.0.1   4.2ms") and
/// `traceroute -n` (" 3  10.0.0.1  4.2 ms  4.0 ms  *") lines.
pub fn parse_line(line: &str) -> Option<HopUpdate> {
    let t = line.trim();
    let mut toks = t.split_whitespace();
    let first = toks.next()?;
    let num = first.strip_suffix("?:").or_else(|| first.strip_suffix(':')).unwrap_or(first);
    let n: u32 = num.parse().ok()?;
    let rest: Vec<&str> = toks.collect();
    if rest.first().map_or(false, |r| r.starts_with("[LOCALHOST]")) {
        return None;
    }
    if t.contains("no reply") {
        return Some(HopUpdate { n, addr: None, rtts: vec![], timeouts: 1 });
    }
    let (mut addr, mut rtts, mut timeouts) = (None, Vec::new(), 0);
    let mut i = 0;
    while i < rest.len() {
        let tok = rest[i];
        if tok == "*" {
            timeouts += 1;
        } else if let Some(ms) = tok.strip_suffix("ms").and_then(|v| v.parse::<f64>().ok()) {
            rtts.push(ms);
        } else if let (Ok(v), Some(&"ms")) = (tok.parse::<f64>(), rest.get(i + 1)) {
            rtts.push(v);
            i += 1;
        } else if addr.is_none() && tok.parse::<IpAddr>().is_ok() {
            addr = Some(tok.to_string());
        }
        i += 1;
    }
    Some(HopUpdate { n, addr, rtts, timeouts })
}

pub fn apply(hops: &mut Vec<Hop>, u: HopUpdate) {
    let idx = match hops.iter().position(|h| h.n == u.n) {
        Some(i) => i,
        None => {
            hops.push(Hop { n: u.n, ..Default::default() });
            hops.sort_by_key(|h| h.n);
            hops.iter().position(|h| h.n == u.n).unwrap()
        }
    };
    let h = &mut hops[idx];
    if u.addr.is_some() {
        h.addr = u.addr;
    }
    h.rtts.extend(u.rtts);
    h.timeouts += u.timeouts;
}

/// Hostnames must not look like command-line options.
pub fn valid_target(t: &str) -> bool {
    !t.is_empty() && !t.starts_with('-') && t.len() < 254 && t.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c))
}

pub fn run(target: String, tx: Sender<ToolMsg>, cancel: Arc<AtomicBool>) {
    let attempts: [(&str, Vec<&str>); 2] = [
        ("tracepath", vec!["-n", "-m", "30", &target]),
        ("traceroute", vec!["-n", "-m", "30", "-w", "2", "-q", "2", &target]),
    ];
    for (cmd, args) in attempts {
        let Ok(mut child) = Command::new(cmd).args(&args).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { continue };
        if let Some(out) = child.stdout.take() {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    break;
                }
                if let Some(u) = parse_line(&line) {
                    let _ = tx.send(ToolMsg::Hop(u));
                }
            }
        }
        let _ = child.wait();
        let _ = tx.send(ToolMsg::TraceDone(None));
        return;
    }
    let _ = tx.send(ToolMsg::TraceDone(Some("needs `tracepath` (package iputils) or `traceroute`".into())));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tracepath_lines() {
        assert_eq!(parse_line(" 1?: [LOCALHOST]                      pmtu 1500"), None);
        let u = parse_line(" 1:  192.168.1.1                                           1.152ms ").unwrap();
        assert_eq!((u.n, u.addr.as_deref(), u.rtts.clone()), (1, Some("192.168.1.1"), vec![1.152]));
        let u = parse_line(" 2:  10.64.0.1                                             4.011ms asymm  3 ").unwrap();
        assert_eq!(u.rtts, vec![4.011]);
        let u = parse_line(" 3:  no reply").unwrap();
        assert_eq!((u.n, u.timeouts, u.addr), (3, 1, None));
        assert_eq!(parse_line("     Resume: pmtu 1500 hops 9 back 9"), None);
    }

    #[test]
    fn parses_traceroute_lines() {
        let u = parse_line(" 1  192.168.1.1  1.152 ms  0.902 ms").unwrap();
        assert_eq!((u.n, u.addr.as_deref(), u.rtts), (1, Some("192.168.1.1"), vec![1.152, 0.902]));
        let u = parse_line(" 4  * * *").unwrap();
        assert_eq!((u.timeouts, u.rtts.len()), (3, 0));
        let u = parse_line("12  2001:db8::1  4.0 ms *  5.5 ms").unwrap();
        assert_eq!((u.addr.as_deref(), u.rtts, u.timeouts), (Some("2001:db8::1"), vec![4.0, 5.5], 1));
    }

    #[test]
    fn hops_accumulate() {
        let mut hops = vec![];
        apply(&mut hops, parse_line("2:  10.0.0.1  4.0ms").unwrap());
        apply(&mut hops, parse_line("1:  192.168.1.1  1.0ms").unwrap());
        apply(&mut hops, parse_line("2:  10.0.0.1  6.0ms").unwrap());
        assert_eq!(hops.iter().map(|h| h.n).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(hops[1].avg(), Some(5.0));
    }

    #[test]
    fn target_validation() {
        assert!(valid_target("example.com") && valid_target("2001:db8::1"));
        assert!(!valid_target("-oProxyCommand") && !valid_target("a b") && !valid_target(""));
    }
}
