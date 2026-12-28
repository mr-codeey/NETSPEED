//! Live throughput monitor and latency probe.

use std::collections::VecDeque;
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::Sender;
use std::thread;
use std::time::{Duration, Instant};

use crate::sys::{default_iface, first_real_iface, read_counters};

const HISTORY: usize = 600;

pub struct Monitor {
    pub iface: String,
    pub last: Option<(u64, u64, Instant)>,
    pub base: Option<(u64, u64)>,
    pub rx: VecDeque<f64>,
    pub tx: VecDeque<f64>,
    pub rx_now: f64,
    pub tx_now: f64,
    pub rx_peak: f64,
    pub tx_peak: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub started: Instant,
    pub paused: bool,
}

impl Monitor {
    pub fn new(preferred: Option<String>) -> Self {
        let iface = preferred
            .or_else(default_iface)
            .or_else(first_real_iface)
            .unwrap_or_else(|| "lo".into());
        Monitor {
            iface,
            last: None,
            base: None,
            rx: VecDeque::new(),
            tx: VecDeque::new(),
            rx_now: 0.0,
            tx_now: 0.0,
            rx_peak: 0.0,
            tx_peak: 0.0,
            rx_total: 0,
            tx_total: 0,
            started: Instant::now(),
            paused: false,
        }
    }

    pub fn reset(&mut self) {
        self.last = None;
        self.base = None;
        self.rx.clear();
        self.tx.clear();
        self.rx_now = 0.0;
        self.tx_now = 0.0;
        self.rx_peak = 0.0;
        self.tx_peak = 0.0;
        self.rx_total = 0;
        self.tx_total = 0;
        self.started = Instant::now();
    }

    pub fn sample(&mut self) {
        let Some((_, rx, tx)) = read_counters().into_iter().find(|c| c.0 == self.iface) else {
            return;
        };
        let now = Instant::now();
        let base = *self.base.get_or_insert((rx, tx));
        if self.paused {
            self.last = Some((rx, tx, now));
            return;
        }
        if let Some((lrx, ltx, lt)) = self.last {
            let dt = now.duration_since(lt).as_secs_f64().max(0.001);
            self.rx_now = rx.saturating_sub(lrx) as f64 / dt;
            self.tx_now = tx.saturating_sub(ltx) as f64 / dt;
            self.rx_peak = self.rx_peak.max(self.rx_now);
            self.tx_peak = self.tx_peak.max(self.tx_now);
            push_capped(&mut self.rx, self.rx_now);
            push_capped(&mut self.tx, self.tx_now);
        }
        self.last = Some((rx, tx, now));
        self.rx_total = rx.saturating_sub(base.0);
        self.tx_total = tx.saturating_sub(base.1);
    }

    pub fn next_iface(&mut self) {
        let mut names: Vec<String> = read_counters()
            .into_iter()
            .map(|c| c.0)
            .filter(|n| n != "lo")
            .collect();
        names.sort();
        if names.is_empty() {
            return;
        }
        let next = match names.iter().position(|n| *n == self.iface) {
            Some(i) => (i + 1) % names.len(),
            None => 0,
        };
        self.iface = names[next].clone();
        self.reset();
    }

    pub fn avg(&self, total: u64) -> f64 {
        total as f64 / self.started.elapsed().as_secs_f64().max(1.0)
    }
}

pub fn push_capped(q: &mut VecDeque<f64>, v: f64) {
    if q.len() >= HISTORY {
        q.pop_front();
    }
    q.push_back(v);
}

// ───────────────────────────── latency probe ─────────────────────────────

pub enum PingMsg {
    Ok(f64),
    Fail,
}

/// Background thread: TCP-connect to 1.1.1.1:443 every 2 s and report the RTT.
pub fn spawn_ping_probe(tx: Sender<PingMsg>) {
    thread::spawn(move || {
        let addr: SocketAddr = "1.1.1.1:443".parse().expect("valid addr");
        loop {
            let t = Instant::now();
            let msg = match TcpStream::connect_timeout(&addr, Duration::from_millis(1000)) {
                Ok(_) => PingMsg::Ok(t.elapsed().as_secs_f64() * 1000.0),
                Err(_) => PingMsg::Fail,
            };
            if tx.send(msg).is_err() {
                break;
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
}

#[derive(Default)]
pub struct Latency {
    pub hist: VecDeque<f64>,
    pub ok: VecDeque<f64>,
    pub window: VecDeque<bool>,
    pub dropped: u64,
    pub last: Option<f64>,
    pub last_failed: bool,
}

impl Latency {
    pub fn push(&mut self, m: PingMsg) {
        match m {
            PingMsg::Ok(ms) => {
                self.last = Some(ms);
                self.last_failed = false;
                if self.hist.len() >= 600 {
                    self.hist.pop_front();
                }
                self.hist.push_back(ms);
                if self.ok.len() >= 20 {
                    self.ok.pop_front();
                }
                self.ok.push_back(ms);
                self.record(true);
            }
            PingMsg::Fail => {
                self.last = None;
                self.last_failed = true;
                self.dropped += 1;
                self.record(false);
            }
        }
    }

    pub fn record(&mut self, ok: bool) {
        if self.window.len() >= 30 {
            self.window.pop_front();
        }
        self.window.push_back(ok);
    }

    pub fn jitter(&self) -> Option<f64> {
        if self.ok.len() < 2 {
            return None;
        }
        let v: Vec<f64> = self.ok.iter().copied().collect();
        let sum: f64 = v.windows(2).map(|w| (w[1] - w[0]).abs()).sum();
        Some(sum / (v.len() - 1) as f64)
    }

    pub fn loss_pct(&self) -> f64 {
        if self.window.is_empty() {
            return 0.0;
        }
        let bad = self.window.iter().filter(|ok| !**ok).count();
        bad as f64 * 100.0 / self.window.len() as f64
    }
}

