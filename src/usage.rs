//! Data-cap tracker. Daily totals are kept on disk, and the kernel's byte
//! counters are used to also count traffic that happened while the app was
//! closed (as long as the machine has not rebooted in between).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::sys::{boot_time, sum_physical};
use crate::util::{civil_from_days, data_dir, days_from_civil, today};

pub struct Usage {
    pub days: BTreeMap<i64, (u64, u64)>,
    /// First day of the month currently shown in the usage calendar.
    pub calendar_month: i64,
    boot: u64,
    last: Option<(u64, u64)>,
    dirty: bool,
    saved: Instant,
    path: PathBuf,
}

fn delta(cur: u64, last: u64) -> u64 {
    if cur >= last {
        cur - last
    } else {
        cur // the counter was reset
    }
}

/// [start, end) of the billing period containing `today` (day numbers).
pub fn period_bounds(today: i64, reset_day: u32) -> (i64, i64) {
    let reset_day = reset_day.clamp(1, 28);
    let (y, m, d) = civil_from_days(today);
    let (sy, sm) = if d >= reset_day {
        (y, m)
    } else if m == 1 {
        (y - 1, 12)
    } else {
        (y, m - 1)
    };
    let (ey, em) = if sm == 12 { (sy + 1, 1) } else { (sy, sm + 1) };
    (days_from_civil(sy, sm, reset_day), days_from_civil(ey, em, reset_day))
}

impl Usage {
    pub fn load() -> Usage {
        let path = data_dir().join("usage.txt");
        Usage::from_text(fs::read_to_string(&path).ok().as_deref(), path)
    }

    fn from_text(text: Option<&str>, path: PathBuf) -> Usage {
        let mut u = Usage {
            days: BTreeMap::new(),
            calendar_month: { let (y, m, _) = civil_from_days(today()); days_from_civil(y, m, 1) },
            boot: boot_time(),
            last: None,
            dirty: false,
            saved: Instant::now(),
            path,
        };
        let Some(text) = text else { return u };
        let mut file_boot = 0;
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            match f.as_slice() {
                ["boot", b] => file_boot = b.parse().unwrap_or(0),
                ["last", rx, tx] => {
                    if let (Ok(rx), Ok(tx)) = (rx.parse(), tx.parse()) {
                        u.last = Some((rx, tx));
                    }
                }
                ["d", day, rx, tx] => {
                    if let (Ok(d), Ok(rx), Ok(tx)) = (day.parse(), rx.parse(), tx.parse()) {
                        u.days.insert(d, (rx, tx));
                    }
                }
                _ => {}
            }
        }
        if file_boot != u.boot {
            // Rebooted since the last run: everything counted since boot is new.
            u.last = Some((0, 0));
        }
        u
    }

    /// Read the kernel counters and add whatever is new to today's total.
    pub fn update(&mut self) {
        let (rx, tx) = sum_physical();
        let (dr, dt) = match self.last {
            Some((lr, lt)) => (delta(rx, lr), delta(tx, lt)),
            None => (0, 0), // first ever run: start counting from now
        };
        self.last = Some((rx, tx));
        if dr > 0 || dt > 0 {
            let e = self.days.entry(today()).or_insert((0, 0));
            e.0 += dr;
            e.1 += dt;
            self.dirty = true;
        }
        if self.dirty && self.saved.elapsed() > Duration::from_secs(30) {
            self.save();
        }
    }

    pub fn save(&mut self) {
        let mut out = format!("boot {}\n", self.boot);
        if let Some((rx, tx)) = self.last {
            out += &format!("last {rx} {tx}\n");
        }
        let keep_from = today() - 400;
        for (d, (rx, tx)) in self.days.iter().filter(|(d, _)| **d >= keep_from) {
            out += &format!("d {d} {rx} {tx}\n");
        }
        if let Some(dir) = self.path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(&self.path, out);
        self.dirty = false;
        self.saved = Instant::now();
    }

    pub fn shift_calendar_month(&mut self, delta: i32) {
        let (mut year, mut month, _) = civil_from_days(self.calendar_month);
        let index = year * 12 + month as i64 - 1 + delta as i64;
        year = index.div_euclid(12);
        month = index.rem_euclid(12) as u32 + 1;
        self.calendar_month = days_from_civil(year, month, 1);
    }

    pub fn calendar_today(&mut self) {
        let (year, month, _) = civil_from_days(today());
        self.calendar_month = days_from_civil(year, month, 1);
    }

    pub fn today_total(&self) -> (u64, u64) {
        self.days.get(&today()).copied().unwrap_or((0, 0))
    }

    pub fn period_total(&self, reset_day: u32) -> (u64, u64) {
        let (s, e) = period_bounds(today(), reset_day);
        self.days.range(s..e).fold((0, 0), |a, (_, v)| (a.0 + v.0, a.1 + v.1))
    }

    /// The last `n` days (oldest first), zero-filled.
    pub fn series(&self, n: usize) -> Vec<(i64, u64, u64)> {
        let t = today();
        (0..n as i64)
            .rev()
            .map(|i| {
                let d = t - i;
                let (rx, tx) = self.days.get(&d).copied().unwrap_or((0, 0));
                (d, rx, tx)
            })
            .collect()
    }

    /// Projected total (bytes) at the end of the billing period.
    pub fn projection(&self, reset_day: u32) -> u64 {
        let (s, e) = period_bounds(today(), reset_day);
        let (rx, tx) = self.period_total(reset_day);
        let used = (rx + tx) as f64;
        let elapsed = ((crate::util::local_now() as f64 / 86_400.0) - s as f64).max(0.25);
        (used / elapsed * (e - s) as f64) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billing_period_bounds() {
        let t = days_from_civil(2026, 11, 12);
        let (s, e) = period_bounds(t, 1);
        assert_eq!((s, e), (days_from_civil(2026, 11, 1), days_from_civil(2026, 12, 1)));
        let (s, e) = period_bounds(t, 15);
        assert_eq!((s, e), (days_from_civil(2026, 10, 15), days_from_civil(2026, 11, 15)));
        let (s, e) = period_bounds(days_from_civil(2026, 1, 3), 10);
        assert_eq!((s, e), (days_from_civil(2025, 12, 10), days_from_civil(2026, 1, 10)));
    }

    #[test]
    fn parses_saved_state() {
        let boot = boot_time();
        let text = format!("boot {boot}\nlast 10 20\nd 100 5 6\nd 101 7 8\n");
        let u = Usage::from_text(Some(&text), PathBuf::from("/nonexistent/x"));
        assert_eq!(u.last, Some((10, 20)));
        assert_eq!(u.days.len(), 2);
        let u2 = Usage::from_text(Some("boot 1\nlast 10 20\n"), PathBuf::from("/nonexistent/x"));
        assert_eq!(u2.last, Some((0, 0))); // different boot
    }

    #[test]
    fn counter_reset_is_handled() {
        assert_eq!(delta(150, 100), 50);
        assert_eq!(delta(30, 100), 30);
    }
}
