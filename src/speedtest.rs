//! Active speed test: ping, download and upload against Cloudflare.

use std::collections::VecDeque;
use std::io::{self, Read};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    Ping,
    Download,
    Upload,
    Done,
    Failed,
    Cancelled,
}

pub enum TestEvent {
    Phase(Phase),
    Server(String),
    Ping { ms: f64, jitter: f64 },
    Live { mbps: f64, progress: f64 },
    Result(Phase, f64),
    Finished,
    Failed(String),
    Cancelled,
}

enum TestErr {
    Cancelled,
    Msg(String),
}

pub struct TestState {
    pub phase: Phase,
    pub server: String,
    pub ping: Option<f64>,
    pub jitter: Option<f64>,
    pub live: f64,
    pub hist: VecDeque<f64>,
    pub progress: f64,
    pub dl: Option<f64>,
    pub ul: Option<f64>,
    pub error: Option<String>,
    pub cancel: Arc<AtomicBool>,
    pub rx: Option<Receiver<TestEvent>>,
}

impl TestState {
    pub fn new() -> Self {
        TestState {
            phase: Phase::Idle,
            server: "Cloudflare".into(),
            ping: None,
            jitter: None,
            live: 0.0,
            hist: VecDeque::new(),
            progress: 0.0,
            dl: None,
            ul: None,
            error: None,
            cancel: Arc::new(AtomicBool::new(false)),
            rx: None,
        }
    }

    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Ping | Phase::Download | Phase::Upload)
    }

    pub fn start(&mut self) {
        if self.running() {
            return;
        }
        *self = TestState::new();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.rx = Some(rx);
        self.phase = Phase::Ping;
        thread::spawn(move || run_test(tx, cancel));
    }

    pub fn cancel(&mut self) {
        if self.running() {
            self.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn pump(&mut self) {
        let events: Vec<TestEvent> = match &self.rx {
            Some(rx) => rx.try_iter().collect(),
            None => return,
        };
        for e in events {
            self.apply(e);
        }
    }

    fn apply(&mut self, e: TestEvent) {
        match e {
            TestEvent::Phase(p) => {
                self.phase = p;
                self.live = 0.0;
                self.progress = 0.0;
                self.hist.clear();
            }
            TestEvent::Server(s) => self.server = s,
            TestEvent::Ping { ms, jitter } => {
                self.ping = Some(ms);
                self.jitter = Some(jitter);
            }
            TestEvent::Live { mbps, progress } => {
                self.live = mbps;
                self.progress = progress;
                if matches!(self.phase, Phase::Download | Phase::Upload) {
                    self.hist.push_back(mbps);
                }
            }
            TestEvent::Result(p, v) => {
                match p {
                    Phase::Download => self.dl = Some(v),
                    Phase::Upload => self.ul = Some(v),
                    _ => {}
                }
                self.live = v;
                self.progress = 1.0;
            }
            TestEvent::Finished => {
                self.phase = Phase::Done;
                self.progress = 1.0;
            }
            TestEvent::Failed(m) => {
                self.phase = Phase::Failed;
                self.error = Some(m);
            }
            TestEvent::Cancelled => self.phase = Phase::Cancelled,
        }
    }
}

const DOWN_URL: &str = "https://speed.cloudflare.com/__down?bytes=50000000";
const UP_URL: &str = "https://speed.cloudflare.com/__up";
const TEST_SECS: f64 = 8.0;
pub const WORKERS: usize = 4;

fn run_test(tx: Sender<TestEvent>, cancel: Arc<AtomicBool>) {
    let msg = match test_inner(&tx, &cancel) {
        Ok(()) => TestEvent::Finished,
        Err(TestErr::Cancelled) => TestEvent::Cancelled,
        Err(TestErr::Msg(m)) => TestEvent::Failed(m),
    };
    let _ = tx.send(msg);
}

fn json_str(s: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":\"");
    let i = s.find(&pat)? + pat.len();
    let j = s[i..].find('"')?;
    Some(s[i..i + j].to_string())
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), TestErr> {
    if cancel.load(Ordering::Relaxed) {
        Err(TestErr::Cancelled)
    } else {
        Ok(())
    }
}

pub fn make_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(10))
        .timeout_write(Duration::from_secs(10))
        .user_agent("netspeed/2.0")
        .build()
}

fn test_inner(tx: &Sender<TestEvent>, cancel: &Arc<AtomicBool>) -> Result<(), TestErr> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(10))
        .timeout_write(Duration::from_secs(10))
        .user_agent("netspeed/1.0")
        .build();

    // Which Cloudflare data centre are we talking to? (best effort)
    let label = agent
        .get("https://speed.cloudflare.com/meta")
        .call()
        .ok()
        .and_then(|r| r.into_string().ok())
        .and_then(|body| json_str(&body, "colo"))
        .map(|colo| format!("Cloudflare · {colo}"))
        .unwrap_or_else(|| "Cloudflare".into());
    let _ = tx.send(TestEvent::Server(label));

    // ── ping ──
    let _ = tx.send(TestEvent::Phase(Phase::Ping));
    let addr = ("speed.cloudflare.com", 443u16)
        .to_socket_addrs()
        .ok()
        .and_then(|mut a| a.next())
        .ok_or_else(|| TestErr::Msg("DNS lookup failed - are you online?".into()))?;
    let mut samples: Vec<f64> = Vec::new();
    for i in 0..10 {
        check_cancel(cancel)?;
        let t = Instant::now();
        if TcpStream::connect_timeout(&addr, Duration::from_secs(3)).is_ok() {
            samples.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        let _ = tx.send(TestEvent::Live { mbps: 0.0, progress: (i + 1) as f64 / 10.0 });
        thread::sleep(Duration::from_millis(80));
    }
    if samples.is_empty() {
        return Err(TestErr::Msg("could not reach the test server".into()));
    }
    let avg = samples.iter().sum::<f64>() / samples.len() as f64;
    let jitter = if samples.len() > 1 {
        samples.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>() / (samples.len() - 1) as f64
    } else {
        0.0
    };
    let _ = tx.send(TestEvent::Ping { ms: avg, jitter });

    // ── download, then upload ──
    let dl = measure(tx, cancel, &agent, Phase::Download)?;
    let _ = tx.send(TestEvent::Result(Phase::Download, dl));
    let ul = measure(tx, cancel, &agent, Phase::Upload)?;
    let _ = tx.send(TestEvent::Result(Phase::Upload, ul));
    Ok(())
}

/// Run worker threads for `TEST_SECS`, reporting live Mbps. Returns the final Mbps
/// (measured after a 1 s warm-up so TCP slow start doesn't drag the number down).
fn measure(
    tx: &Sender<TestEvent>,
    cancel: &Arc<AtomicBool>,
    agent: &ureq::Agent,
    kind: Phase,
) -> Result<f64, TestErr> {
    let _ = tx.send(TestEvent::Phase(kind));
    let counter = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    for _ in 0..WORKERS {
        let (a, c, s) = (agent.clone(), counter.clone(), stop.clone());
        thread::spawn(move || {
            if kind == Phase::Download {
                download_worker(a, c, s)
            } else {
                upload_worker(a, c, s)
            }
        });
    }

    let start = Instant::now();
    let (mut last_b, mut last_t) = (0u64, start);
    let mut warm: Option<(u64, Instant)> = None;
    let mut ema = 0.0f64;
    loop {
        thread::sleep(Duration::from_millis(200));
        if cancel.load(Ordering::Relaxed) {
            stop.store(true, Ordering::Relaxed);
            return Err(TestErr::Cancelled);
        }
        let now = Instant::now();
        let bytes = counter.load(Ordering::Relaxed);
        let dt = now.duration_since(last_t).as_secs_f64().max(0.001);
        let inst = (bytes - last_b) as f64 * 8.0 / 1e6 / dt;
        ema = if ema == 0.0 { inst } else { 0.6 * ema + 0.4 * inst };
        last_b = bytes;
        last_t = now;

        let elapsed = now.duration_since(start).as_secs_f64();
        if warm.is_none() && elapsed >= 1.0 {
            warm = Some((bytes, now));
        }
        let _ = tx.send(TestEvent::Live { mbps: ema, progress: (elapsed / TEST_SECS).min(1.0) });

        if elapsed >= TEST_SECS {
            stop.store(true, Ordering::Relaxed);
            if bytes == 0 {
                return Err(TestErr::Msg(match kind {
                    Phase::Download => "no data received - download failed".into(),
                    _ => "no data sent - upload failed".into(),
                }));
            }
            let mbps = match warm {
                Some((wb, wt)) => {
                    let d = now.duration_since(wt).as_secs_f64().max(0.001);
                    (bytes - wb) as f64 * 8.0 / 1e6 / d
                }
                None => bytes as f64 * 8.0 / 1e6 / elapsed.max(0.001),
            };
            return Ok(mbps);
        }
    }
}

pub fn download_worker(agent: ureq::Agent, counter: Arc<AtomicU64>, stop: Arc<AtomicBool>) {
    let mut buf = vec![0u8; 64 * 1024];
    while !stop.load(Ordering::Relaxed) {
        let resp = match agent.get(DOWN_URL).call() {
            Ok(r) => r,
            Err(_) => {
                thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let mut reader = resp.into_reader();
        while !stop.load(Ordering::Relaxed) {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    counter.fetch_add(n as u64, Ordering::Relaxed);
                }
            }
        }
    }
}

/// A reader producing zeros that counts every byte handed to the HTTP client.
struct CountingZeros {
    left: usize,
    counter: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl Read for CountingZeros {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Other, "stopped"));
        }
        if self.left == 0 {
            return Ok(0);
        }
        let n = buf.len().min(self.left).min(64 * 1024);
        buf[..n].fill(0);
        self.left -= n;
        self.counter.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

pub fn upload_worker(agent: ureq::Agent, counter: Arc<AtomicU64>, stop: Arc<AtomicBool>) {
    const SIZE: usize = 10_000_000;
    while !stop.load(Ordering::Relaxed) {
        let body = CountingZeros { left: SIZE, counter: counter.clone(), stop: stop.clone() };
        let res = agent
            .post(UP_URL)
            .set("Content-Length", &SIZE.to_string())
            .set("Content-Type", "application/octet-stream")
            .send(body);
        if res.is_err() {
            thread::sleep(Duration::from_millis(200));
        }
    }
}

