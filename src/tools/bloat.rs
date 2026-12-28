//! Bufferbloat test: how much does latency rise while the line is saturated?

use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use super::ToolMsg;
use crate::speedtest::{download_worker, make_agent, upload_worker, WORKERS};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BloatPhase {
    Idle,
    Download,
    Upload,
    Done,
}

#[derive(Clone, Debug)]
pub enum BloatMsg {
    Phase(BloatPhase),
    /// latency sample in ms, NaN = lost
    Sample(BloatPhase, f64),
    Progress(f64),
    Summary { idle: f64, down: f64, up: f64, down_p95: f64, up_p95: f64 },
    Failed(String),
    Finished,
    Cancelled,
}

#[derive(Clone, Debug, Default)]
pub struct BloatState {
    pub phase: Option<BloatPhase>,
    pub samples: Vec<(BloatPhase, f64)>,
    pub summary: Option<(f64, f64, f64, f64, f64)>,
    pub progress: f64,
    pub error: Option<String>,
    pub running: bool,
}

impl BloatState {
    pub fn apply(&mut self, m: BloatMsg) {
        match m {
            BloatMsg::Phase(p) => {
                self.phase = Some(p);
                self.progress = 0.0;
            }
            BloatMsg::Sample(p, ms) => self.samples.push((p, ms)),
            BloatMsg::Progress(f) => self.progress = f,
            BloatMsg::Summary { idle, down, up, down_p95, up_p95 } => self.summary = Some((idle, down, up, down_p95, up_p95)),
            BloatMsg::Failed(e) => {
                self.error = Some(e);
                self.running = false;
            }
            BloatMsg::Finished => {
                self.phase = Some(BloatPhase::Done);
                self.progress = 1.0;
                self.running = false;
            }
            BloatMsg::Cancelled => {
                self.error = Some("cancelled".into());
                self.running = false;
            }
        }
    }
}

/// Grade by how much the latency rises under load (Waveform-style bands).
pub fn grade(increase_ms: f64) -> &'static str {
    match increase_ms {
        x if x < 5.0 => "A+",
        x if x < 30.0 => "A",
        x if x < 60.0 => "B",
        x if x < 200.0 => "C",
        x if x < 400.0 => "D",
        _ => "F",
    }
}

pub fn percentile(v: &[f64], p: f64) -> f64 {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return f64::NAN;
    }
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() - 1) as f64 * p).round() as usize]
}

fn ping(addr: &SocketAddr) -> f64 {
    let t = Instant::now();
    match TcpStream::connect_timeout(addr, Duration::from_millis(2000)) {
        Ok(_) => t.elapsed().as_secs_f64() * 1000.0,
        Err(_) => f64::NAN,
    }
}

pub fn run(tx: Sender<ToolMsg>, cancel: Arc<AtomicBool>) {
    let send = |m: BloatMsg| {
        let _ = tx.send(ToolMsg::Bloat(m));
    };
    let Some(addr) = ("speed.cloudflare.com", 443u16).to_socket_addrs().ok().and_then(|mut a| a.next()) else {
        return send(BloatMsg::Failed("DNS lookup failed - are you online?".into()));
    };
    let mut idle = Vec::new();
    let mut loaded: [Vec<f64>; 2] = [Vec::new(), Vec::new()];

    // 1) idle baseline
    send(BloatMsg::Phase(BloatPhase::Idle));
    for i in 0..24 {
        if cancel.load(Ordering::Relaxed) {
            return send(BloatMsg::Cancelled);
        }
        let ms = ping(&addr);
        idle.push(ms);
        send(BloatMsg::Sample(BloatPhase::Idle, ms));
        send(BloatMsg::Progress((i + 1) as f64 / 24.0));
        thread::sleep(Duration::from_millis(120));
    }
    if idle.iter().all(|x| x.is_nan()) {
        return send(BloatMsg::Failed("could not reach the test server".into()));
    }

    // 2) latency while downloading, 3) while uploading
    for (idx, phase) in [BloatPhase::Download, BloatPhase::Upload].into_iter().enumerate() {
        send(BloatMsg::Phase(phase));
        let agent = make_agent();
        let (counter, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        for _ in 0..WORKERS {
            let (a, c, s) = (agent.clone(), counter.clone(), stop.clone());
            thread::spawn(move || if phase == BloatPhase::Download { download_worker(a, c, s) } else { upload_worker(a, c, s) });
        }
        thread::sleep(Duration::from_millis(1200)); // let the line fill up
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(7) {
            if cancel.load(Ordering::Relaxed) {
                stop.store(true, Ordering::Relaxed);
                return send(BloatMsg::Cancelled);
            }
            let ms = ping(&addr);
            loaded[idx].push(ms);
            send(BloatMsg::Sample(phase, ms));
            send(BloatMsg::Progress(start.elapsed().as_secs_f64() / 7.0));
            thread::sleep(Duration::from_millis(100));
        }
        stop.store(true, Ordering::Relaxed);
        thread::sleep(Duration::from_millis(800));
    }

    send(BloatMsg::Summary {
        idle: percentile(&idle, 0.5),
        down: percentile(&loaded[0], 0.5),
        up: percentile(&loaded[1], 0.5),
        down_p95: percentile(&loaded[0], 0.95),
        up_p95: percentile(&loaded[1], 0.95),
    });
    send(BloatMsg::Finished);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grades() {
        assert_eq!(grade(2.0), "A+");
        assert_eq!(grade(20.0), "A");
        assert_eq!(grade(45.0), "B");
        assert_eq!(grade(150.0), "C");
        assert_eq!(grade(300.0), "D");
        assert_eq!(grade(900.0), "F");
    }

    #[test]
    fn percentiles_ignore_lost_samples() {
        let v = [10.0, f64::NAN, 20.0, 30.0, 40.0];
        assert_eq!(percentile(&v, 0.5), 30.0);
        assert_eq!(percentile(&v, 1.0), 40.0);
        assert!(percentile(&[f64::NAN], 0.5).is_nan());
    }
}
