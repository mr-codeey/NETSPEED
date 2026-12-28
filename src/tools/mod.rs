//! The Tools tab: public IP, DNS leak check, DNS benchmark, traceroute, port
//! scanner, bufferbloat test, security audit and router info.

pub mod audit;
pub mod bloat;
pub mod netinfo;
pub mod portscan;
pub mod router;
pub mod trace;

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use crate::dns::{self, BenchRow};
use bloat::BloatState;
use netinfo::{LeakResult, PublicInfo};
use portscan::PortMode;
use router::RouterInfo;
use trace::{Hop, HopUpdate};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    PublicIp,
    DnsLeak,
    DnsBench,
    Trace,
    Ports,
    Bloat,
    Audit,
    Router,
}

impl Tool {
    pub const ALL: [Tool; 8] =
        [Tool::PublicIp, Tool::DnsLeak, Tool::DnsBench, Tool::Trace, Tool::Ports, Tool::Bloat, Tool::Audit, Tool::Router];

    pub fn title(self) -> &'static str {
        match self {
            Tool::PublicIp => "Public IP & IPv6",
            Tool::DnsLeak => "DNS leak check",
            Tool::DnsBench => "DNS benchmark",
            Tool::Trace => "Traceroute",
            Tool::Ports => "Port scanner",
            Tool::Bloat => "Bufferbloat test",
            Tool::Audit => "Security audit",
            Tool::Router => "Router (UPnP)",
        }
    }
}

pub enum ToolMsg {
    Public(PublicInfo),
    Leak(LeakResult),
    DnsRow(BenchRow),
    Hop(HopUpdate),
    TraceDone(Option<String>),
    PortOpen(u16, Option<String>),
    PortProgress(usize, usize),
    PortDone(Option<String>),
    Bloat(bloat::BloatMsg),
    Router(Box<RouterInfo>),
    Reboot(Result<String, String>),
}

/// Things from the rest of the app that some tools need when they start.
pub struct ToolCtx {
    pub gateway: Option<IpAddr>,
    pub public_org: Option<String>,
    pub vpn: Vec<String>,
}

pub struct ToolsState {
    pub sel: usize,
    pub public: Option<PublicInfo>,
    pub public_running: bool,
    pub leak: Option<LeakResult>,
    pub leak_running: bool,
    pub dns_rows: Vec<BenchRow>,
    pub dns_pending: usize,
    pub trace_target: String,
    pub hops: Vec<Hop>,
    pub trace_running: bool,
    pub trace_note: Option<String>,
    pub port_target: String,
    pub port_mode: PortMode,
    pub port_shown_target: Option<IpAddr>,
    pub open_ports: Vec<(u16, Option<String>)>,
    pub port_progress: (usize, usize),
    pub port_running: bool,
    pub port_note: Option<String>,
    pub bloat: BloatState,
    pub router: Option<RouterInfo>,
    pub router_running: bool,
    pub reboot_note: Option<String>,
    pub auto_started: bool,
    cancel: Arc<AtomicBool>,
    tx: Sender<ToolMsg>,
    rx: Receiver<ToolMsg>,
}

impl ToolsState {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        ToolsState {
            sel: 0,
            public: None,
            public_running: false,
            leak: None,
            leak_running: false,
            dns_rows: Vec::new(),
            dns_pending: 0,
            trace_target: "1.1.1.1".into(),
            hops: Vec::new(),
            trace_running: false,
            trace_note: None,
            port_target: String::new(),
            port_mode: PortMode::Common,
            port_shown_target: None,
            open_ports: Vec::new(),
            port_progress: (0, 0),
            port_running: false,
            port_note: None,
            bloat: BloatState::default(),
            router: None,
            router_running: false,
            reboot_note: None,
            auto_started: false,
            cancel: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
        }
    }

    pub fn tool(&self) -> Tool {
        Tool::ALL[self.sel.min(Tool::ALL.len() - 1)]
    }

    pub fn running(&self, t: Tool) -> bool {
        match t {
            Tool::PublicIp => self.public_running,
            Tool::DnsLeak => self.leak_running,
            Tool::DnsBench => self.dns_pending > 0,
            Tool::Trace => self.trace_running,
            Tool::Ports => self.port_running,
            Tool::Bloat => self.bloat.running,
            Tool::Audit => false,
            Tool::Router => self.router_running,
        }
    }

    pub fn move_sel(&mut self, delta: isize) {
        self.sel = (self.sel as isize + delta).clamp(0, Tool::ALL.len() as isize - 1) as usize;
    }

    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    fn fresh_cancel(&mut self) -> Arc<AtomicBool> {
        self.cancel = Arc::new(AtomicBool::new(false));
        self.cancel.clone()
    }

    pub fn start(&mut self, tool: Tool, ctx: &ToolCtx) {
        if self.running(tool) {
            return;
        }
        let tx = self.tx.clone();
        match tool {
            Tool::PublicIp => {
                self.public_running = true;
                thread::spawn(move || {
                    let _ = tx.send(ToolMsg::Public(netinfo::gather()));
                });
            }
            Tool::DnsLeak => {
                self.leak_running = true;
                let (org, vpn) = (ctx.public_org.clone(), ctx.vpn.clone());
                thread::spawn(move || {
                    let _ = tx.send(ToolMsg::Leak(netinfo::leak_test(org, vpn)));
                });
            }
            Tool::DnsBench => {
                self.dns_rows.clear();
                let targets = dns::bench_targets(ctx.gateway);
                self.dns_pending = targets.len();
                for (name, ip, system) in targets {
                    let tx = tx.clone();
                    thread::spawn(move || {
                        let _ = tx.send(ToolMsg::DnsRow(dns::bench_resolver(name, ip, system)));
                    });
                }
            }
            Tool::Trace => {
                let target = self.trace_target.trim().to_string();
                if !trace::valid_target(&target) {
                    self.trace_note = Some("enter a host name or IP address (E to edit)".into());
                    return;
                }
                self.hops.clear();
                self.trace_note = None;
                self.trace_running = true;
                let cancel = self.fresh_cancel();
                thread::spawn(move || trace::run(target, tx, cancel));
            }
            Tool::Ports => {
                let input = if self.port_target.trim().is_empty() {
                    ctx.gateway.map(|g| g.to_string()).unwrap_or_default()
                } else {
                    self.port_target.clone()
                };
                match portscan::resolve_target(&input) {
                    Err(e) => self.port_note = Some(e),
                    Ok(ip) => {
                        self.port_note = None;
                        self.port_shown_target = Some(ip);
                        self.open_ports.clear();
                        let ports = self.port_mode.ports();
                        self.port_progress = (0, ports.len());
                        self.port_running = true;
                        let cancel = self.fresh_cancel();
                        thread::spawn(move || portscan::run(ip, ports, tx, cancel));
                    }
                }
            }
            Tool::Bloat => {
                self.bloat = BloatState { running: true, ..Default::default() };
                let cancel = self.fresh_cancel();
                thread::spawn(move || bloat::run(tx, cancel));
            }
            Tool::Audit => {}
            Tool::Router => {
                self.router_running = true;
                self.reboot_note = None;
                thread::spawn(move || {
                    let _ = tx.send(ToolMsg::Router(Box::new(router::gather())));
                });
            }
        }
    }

    pub fn reboot_router(&mut self) {
        let Some((url, stype)) = self.router.as_ref().and_then(|r| r.reboot.clone()) else { return };
        self.reboot_note = Some("sending reboot command…".into());
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(ToolMsg::Reboot(router::reboot(&url, &stype)));
        });
    }

    pub fn poll(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            self.apply(m);
        }
    }

    pub fn apply(&mut self, m: ToolMsg) {
        match m {
            ToolMsg::Public(p) => {
                self.public = Some(p);
                self.public_running = false;
            }
            ToolMsg::Leak(l) => {
                self.leak = Some(l);
                self.leak_running = false;
            }
            ToolMsg::DnsRow(r) => {
                self.dns_rows.push(r);
                self.dns_rows.sort_by(|a, b| {
                    a.repeat_ms.unwrap_or(f64::MAX).total_cmp(&b.repeat_ms.unwrap_or(f64::MAX))
                });
                self.dns_pending = self.dns_pending.saturating_sub(1);
            }
            ToolMsg::Hop(u) => trace::apply(&mut self.hops, u),
            ToolMsg::TraceDone(note) => {
                self.trace_running = false;
                if note.is_some() {
                    self.trace_note = note;
                }
            }
            ToolMsg::PortOpen(p, b) => {
                self.open_ports.push((p, b));
                self.open_ports.sort_by_key(|x| x.0);
            }
            ToolMsg::PortProgress(d, t) => self.port_progress = (d, t),
            ToolMsg::PortDone(note) => {
                self.port_running = false;
                self.port_note = note;
            }
            ToolMsg::Bloat(b) => self.bloat.apply(b),
            ToolMsg::Router(r) => {
                self.router = Some(*r);
                self.router_running = false;
            }
            ToolMsg::Reboot(res) => {
                self.reboot_note = Some(match res {
                    Ok(m) => m,
                    Err(e) => format!("reboot failed: {e}"),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_update_state() {
        let mut t = ToolsState::new();
        t.dns_pending = 2;
        let row = |ms: f64| BenchRow { name: "x".into(), ip: "1.1.1.1".parse().unwrap(), system: false, first_ms: Some(ms), repeat_ms: Some(ms), ok: 8, total: 8 };
        t.apply(ToolMsg::DnsRow(row(30.0)));
        t.apply(ToolMsg::DnsRow(row(10.0)));
        assert_eq!(t.dns_rows[0].repeat_ms, Some(10.0));
        assert_eq!(t.dns_pending, 0);
        t.apply(ToolMsg::PortOpen(80, None));
        t.apply(ToolMsg::PortOpen(22, Some("SSH".into())));
        assert_eq!(t.open_ports[0].0, 22);
        t.apply(ToolMsg::PortDone(None));
        assert!(!t.port_running);
    }

    #[test]
    fn bad_targets_are_refused_without_starting_anything() {
        let mut t = ToolsState::new();
        let ctx = ToolCtx { gateway: None, public_org: None, vpn: vec![] };
        t.sel = 4;
        t.port_target = "8.8.8.8".into();
        t.start(Tool::Ports, &ctx);
        assert!(!t.port_running && t.port_note.is_some());
        t.trace_target = "-bad".into();
        t.start(Tool::Trace, &ctx);
        assert!(!t.trace_running && t.trace_note.is_some());
    }
}
