//! TCP connect port scanner. Limited to private / local addresses on purpose:
//! it is meant for auditing your own network, not for scanning the internet.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use super::ToolMsg;
use crate::ports::COMMON_PORTS;
use crate::util::is_private_ip;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PortMode {
    Common,
    Well,
    Full,
}

impl PortMode {
    pub fn next(self) -> Self {
        match self {
            PortMode::Common => PortMode::Well,
            PortMode::Well => PortMode::Full,
            PortMode::Full => PortMode::Common,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PortMode::Common => "common (96 ports)",
            PortMode::Well => "1-1024",
            PortMode::Full => "all 65535 ports",
        }
    }

    pub fn ports(self) -> Vec<u16> {
        match self {
            PortMode::Common => COMMON_PORTS.to_vec(),
            PortMode::Well => (1..=1024).collect(),
            PortMode::Full => (1..=65535).collect(),
        }
    }
}

/// Turn user input into an address and refuse anything outside the local network.
pub fn resolve_target(input: &str) -> Result<IpAddr, String> {
    let input = input.trim();
    let ip: IpAddr = match input.parse() {
        Ok(ip) => ip,
        Err(_) => (input, 0u16)
            .to_socket_addrs()
            .map_err(|_| format!("cannot resolve '{input}'"))?
            .next()
            .map(|a| a.ip())
            .ok_or_else(|| format!("cannot resolve '{input}'"))?,
    };
    if is_private_ip(&ip) {
        Ok(ip)
    } else {
        Err(format!("{ip} is not on your local network. The scanner only audits private addresses (192.168.x.x, 10.x.x.x, ...)."))
    }
}

fn grab_banner(stream: &mut TcpStream, port: u16) -> Option<String> {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    if matches!(port, 80 | 81 | 8000 | 8008 | 8080 | 8081 | 8888 | 3000 | 9000 | 9090) {
        let _ = stream.write_all(b"HEAD / HTTP/1.0\r\n\r\n");
    }
    let mut buf = [0u8; 160];
    let n = stream.read(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf[..n]).to_string();
    let line = text
        .lines()
        .find(|l| l.to_ascii_lowercase().starts_with("server:"))
        .or_else(|| text.lines().next())?
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect::<String>();
    (!line.is_empty()).then_some(line)
}

pub fn run(target: IpAddr, ports: Vec<u16>, tx: Sender<ToolMsg>, cancel: Arc<AtomicBool>) {
    let total = ports.len();
    let ports = Arc::new(ports);
    let next = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicUsize::new(0));
    let workers = 128.min(total.max(1));
    let handles: Vec<_> = (0..workers)
        .map(|_| {
            let (ports, next, done, tx, cancel) = (ports.clone(), next.clone(), done.clone(), tx.clone(), cancel.clone());
            thread::spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= ports.len() || cancel.load(Ordering::Relaxed) {
                    break;
                }
                let port = ports[i];
                if let Ok(mut s) = TcpStream::connect_timeout(&SocketAddr::new(target, port), Duration::from_millis(500)) {
                    let banner = grab_banner(&mut s, port);
                    let _ = tx.send(ToolMsg::PortOpen(port, banner));
                }
                done.fetch_add(1, Ordering::Relaxed);
            })
        })
        .collect();
    while !handles.iter().all(|h| h.is_finished()) {
        thread::sleep(Duration::from_millis(120));
        let _ = tx.send(ToolMsg::PortProgress(done.load(Ordering::Relaxed).min(total), total));
    }
    for h in handles {
        let _ = h.join();
    }
    let _ = tx.send(ToolMsg::PortDone(cancel.load(Ordering::Relaxed).then(|| "cancelled".to_string())));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    #[test]
    fn only_private_targets_are_allowed() {
        assert!(resolve_target("192.168.1.10").is_ok());
        assert!(resolve_target("127.0.0.1").is_ok());
        assert!(resolve_target("10.1.2.3").is_ok());
        assert!(resolve_target("8.8.8.8").is_err());
        assert!(resolve_target("1.1.1.1").is_err());
    }

    #[test]
    fn finds_an_open_port_on_localhost() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut s = s;
                let _ = s.write_all(b"SSH-2.0-test\r\n");
            }
        });
        let (tx, rx) = mpsc::channel();
        run("127.0.0.1".parse().unwrap(), vec![port, 1], tx, Arc::new(AtomicBool::new(false)));
        let msgs: Vec<ToolMsg> = rx.try_iter().collect();
        let open: Vec<(u16, Option<String>)> =
            msgs.iter().filter_map(|m| if let ToolMsg::PortOpen(p, b) = m { Some((*p, b.clone())) } else { None }).collect();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0].0, port);
        assert_eq!(open[0].1.as_deref(), Some("SSH-2.0-test"));
        assert!(msgs.iter().any(|m| matches!(m, ToolMsg::PortDone(None))));
    }

    #[test]
    fn modes_have_the_right_sizes() {
        assert_eq!(PortMode::Well.ports().len(), 1024);
        assert_eq!(PortMode::Full.ports().len(), 65535);
    }
}
