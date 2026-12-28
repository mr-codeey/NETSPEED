//! Threshold alerts: an on-screen toast, a log, the terminal bell and
//! (optionally) a desktop notification through `notify-send`.

use std::collections::VecDeque;
use std::io::Write;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::settings::Config;
use crate::util::local_now;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
    Info,
    Warn,
    Bad,
}

pub struct Alert {
    pub at: i64,
    pub level: Level,
    pub msg: String,
}

#[derive(Default)]
pub struct Alerts {
    pub log: VecDeque<Alert>,
    pub toast: Option<(String, Level, Instant)>,
    high_streak: u32,
    high_active: bool,
    down_streak: u32,
    down_active: bool,
    loss_active: bool,
    /// 0 = below 80 %, 1 = 80 % or more, 2 = cap reached
    pub cap_level: u8,
}

const TOAST_SECS: u64 = 10;

impl Alerts {
    pub fn push(&mut self, cfg: &Config, level: Level, msg: impl Into<String>) {
        let msg = msg.into();
        if self.log.len() >= 100 {
            self.log.pop_front();
        }
        self.log.push_back(Alert { at: local_now(), level, msg: msg.clone() });
        self.toast = Some((msg.clone(), level, Instant::now()));
        if level != Level::Info {
            let tone = if level == Level::Bad { crate::sound::Tone::Bad } else { crate::sound::Tone::Warn };
            let played = cfg.sound && crate::sound::play(tone);
            if cfg.bell && !played {
                let mut out = std::io::stdout();
                let _ = out.write_all(b"\x07");
                let _ = out.flush();
            }
            if cfg.notify {
                thread::spawn(move || {
                    let _ = Command::new("notify-send")
                        .args(["-a", "netspeed", "-u", "normal", "netspeed", &msg])
                        .status();
                });
            }
        }
    }

    pub fn active_toast(&self) -> Option<(&str, Level)> {
        self.toast
            .as_ref()
            .filter(|(_, _, at)| at.elapsed() < Duration::from_secs(TOAST_SECS))
            .map(|(m, l, _)| (m.as_str(), *l))
    }

    /// Called for every latency probe result.
    pub fn on_ping(&mut self, cfg: &Config, rtt: Option<f64>, loss_pct: f64, samples: usize) {
        match rtt {
            None => {
                self.down_streak += 1;
                if self.down_streak >= 3 && !self.down_active {
                    self.down_active = true;
                    self.push(cfg, Level::Bad, "Connection lost: no reply to pings");
                }
            }
            Some(ms) => {
                if self.down_active {
                    self.down_active = false;
                    self.push(cfg, Level::Info, "Connection restored");
                }
                self.down_streak = 0;
                let limit = cfg.ping_warn_ms as f64;
                if cfg.ping_warn_ms > 0 && ms > limit {
                    self.high_streak += 1;
                    if self.high_streak >= 3 && !self.high_active {
                        self.high_active = true;
                        self.push(cfg, Level::Warn, format!("High latency: {ms:.0} ms (limit {limit:.0} ms)"));
                    }
                } else {
                    self.high_streak = 0;
                    if self.high_active {
                        self.high_active = false;
                        self.push(cfg, Level::Info, "Latency back to normal");
                    }
                }
            }
        }
        if cfg.loss_warn_pct > 0 && samples >= 10 {
            let limit = cfg.loss_warn_pct as f64;
            if loss_pct >= limit && !self.loss_active {
                self.loss_active = true;
                self.push(cfg, Level::Warn, format!("Packet loss {loss_pct:.0} % (limit {limit:.0} %)"));
            } else if loss_pct < limit && self.loss_active {
                self.loss_active = false;
            }
        }
    }

    /// Called once per data-cap evaluation with the used fraction of the cap.
    pub fn on_cap(&mut self, cfg: &Config, frac: f64) {
        let level = if frac >= 1.0 {
            2
        } else if frac >= 0.8 {
            1
        } else {
            0
        };
        if level > self.cap_level {
            let msg = if level == 2 {
                format!("Data cap reached: {:.0} % of {} GB used", frac * 100.0, cfg.cap_gb)
            } else {
                format!("Data cap warning: {:.0} % of {} GB used", frac * 100.0, cfg.cap_gb)
            };
            self.push(cfg, if level == 2 { Level::Bad } else { Level::Warn }, msg);
        }
        self.cap_level = level;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config { bell: false, ..Config::default() }
    }

    #[test]
    fn latency_alert_needs_three_high_probes_and_fires_once() {
        let (c, mut a) = (cfg(), Alerts::default());
        for _ in 0..2 {
            a.on_ping(&c, Some(250.0), 0.0, 5);
        }
        assert!(a.log.is_empty());
        for _ in 0..5 {
            a.on_ping(&c, Some(250.0), 0.0, 5);
        }
        assert_eq!(a.log.len(), 1);
        a.on_ping(&c, Some(20.0), 0.0, 5);
        assert_eq!(a.log.len(), 2); // recovery notice
    }

    #[test]
    fn connection_lost_and_restored() {
        let (c, mut a) = (cfg(), Alerts::default());
        for _ in 0..3 {
            a.on_ping(&c, None, 100.0, 3);
        }
        assert_eq!(a.log.back().map(|x| x.level), Some(Level::Bad));
        a.on_ping(&c, Some(10.0), 0.0, 4);
        assert_eq!(a.log.back().map(|x| x.level), Some(Level::Info));
    }

    #[test]
    fn cap_levels_only_escalate() {
        let (mut c, mut a) = (cfg(), Alerts::default());
        c.cap_gb = 100;
        a.on_cap(&c, 0.5);
        assert!(a.log.is_empty());
        a.on_cap(&c, 0.85);
        a.on_cap(&c, 0.9);
        assert_eq!(a.log.len(), 1);
        a.on_cap(&c, 1.2);
        assert_eq!(a.log.len(), 2);
    }
}
