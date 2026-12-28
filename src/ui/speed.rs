//! Speed test view: phases, big live digits, progress bar and a live curve.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::text::{Line, Span};

use std::f64::consts::PI;

use ratatui::style::Style;

use super::art::big_text;
use super::*;
use crate::settings::Theme;
use crate::speedtest::Phase;
use crate::App;

fn format_mbps(v: f64) -> String {
    if v >= 100.0 {
        format!("{v:.0}")
    } else {
        format!("{v:.1}")
    }
}

/// Smallest "nice" full-scale value above `v`.
pub fn nice_max(v: f64) -> f64 {
    [10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0, 10_000.0]
        .into_iter()
        .find(|m| *m >= v * 1.15)
        .unwrap_or(10_000.0)
}

/// Half-circle speedometer. `y` is the top row; the arc is `h` rows tall.
#[allow(clippy::too_many_arguments)]
fn draw_gauge(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, value: f64, max: f64, color: Color, th: &Theme) {
    let mut ry = (h as f64 - 1.0).max(4.0);
    let mut rx = ry * 2.0;
    if rx > (w as f64 - 6.0) / 2.0 {
        rx = (w as f64 - 6.0) / 2.0;
        ry = rx / 2.0;
    }
    let cx = x as f64 + w as f64 / 2.0;
    let cy = y as f64 + h as f64 - 1.0;
    let frac = (value / max).clamp(0.0, 1.0);
    let mut put_dot = |px: f64, py: f64, ch: &str, c: Color| {
        let (xi, yi) = (px.round() as i32, py.round() as i32);
        if xi >= x as i32 && xi < (x + w) as i32 && yi >= y as i32 && yi < (y + h) as i32 {
            buf.set_string(xi as u16, yi as u16, ch, Style::default().fg(c));
        }
    };
    let steps = (rx * 5.0) as usize + 20;
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let ang = PI + t * PI; // left end to right end across the top
        let filled = t <= frac;
        for r in [1.0, 0.93] {
            let (px, py) = (cx + rx * r * ang.cos(), cy + ry * r * ang.sin());
            if filled {
                put_dot(px, py, "█", lerp(th.faint, color, t.max(0.25) / frac.max(0.25)));
            } else {
                put_dot(px, py, "·", th.border);
            }
        }
    }
    // needle tip
    let ang = PI + frac * PI;
    put_dot(cx + rx * 0.80 * ang.cos(), cy + ry * 0.80 * ang.sin(), "◆", th.text);
    put_dot(cx + rx * 0.66 * ang.cos(), cy + ry * 0.66 * ang.sin(), "•", th.text);
    // scale labels
    for (f, label) in [(0.0, "0".to_string()), (0.5, format!("{:.0}", max / 2.0)), (1.0, format!("{max:.0}"))] {
        let a = PI + f * PI;
        let lx = cx + rx * 1.12 * a.cos() - label.len() as f64 / 2.0;
        let ly = cy + ry * 1.12 * a.sin() + if f == 0.5 { -1.0 } else { 1.0 };
        buf.set_string(lx.max(x as f64) as u16, ly.max(y as f64) as u16, label, Style::default().fg(th.dim));
    }
}

pub fn draw(buf: &mut Buffer, c: Rect, app: &App, th: &Theme) {
    let t = &app.test;

    // title row + divider
    let status = match t.phase {
        Phase::Idle => "ready",
        Phase::Ping => "measuring latency…",
        Phase::Download => "testing download…",
        Phase::Upload => "testing upload…",
        Phase::Done => "complete",
        Phase::Failed => "failed",
        Phase::Cancelled => "cancelled",
    };
    let status_col = if matches!(t.phase, Phase::Failed | Phase::Cancelled) { th.bad } else { th.good };
    put(buf, c.x, c.y, c.width, Line::from(vec![sb(" ◆ SPEEDTEST", th.down), s(format!("  ▸  server: {}", t.server), th.dim)]));
    put_right(buf, c.x, c.y, c.width, Line::from(vec![s(status, status_col), s(" ", th.text)]));
    rule(buf, c.x, c.y + 1, c.width, th);
    let top = c.y + 2;
    let avail = c.height.saturating_sub(2) as usize;

    let dir_col = if t.phase == Phase::Upload { th.up } else { th.down };
    let spin = ["◐", "◓", "◑", "◒"][((app.tick / 2) % 4) as usize];
    let item = |label: &str, state: u8, value: Option<String>, col: Color| -> Vec<Span<'static>> {
        let (icon, icon_col) = match state {
            2 => ("✔".to_string(), col),
            1 => (spin.to_string(), col),
            _ => ("○".to_string(), th.dim),
        };
        let mut v = vec![sb(icon, icon_col), s(format!(" {label}"), if state == 0 { th.dim } else { col })];
        if let Some(val) = value {
            v.push(s(format!(" {val}"), th.text));
        }
        v
    };
    let st = |p: Phase, done: bool| -> u8 {
        if done {
            2
        } else if t.phase == p {
            1
        } else {
            0
        }
    };
    let mut phases: Vec<Span<'static>> = Vec::new();
    phases.extend(item("PING", st(Phase::Ping, t.ping.is_some()), t.ping.map(|p| format!("{p:.0} ms")), th.down));
    phases.push(s("  ━━━━━━  ", th.dim));
    phases.extend(item("DOWNLOAD", st(Phase::Download, t.dl.is_some()), t.dl.map(|v| format!("{v:.1}")), th.down));
    phases.push(s("  ━━━━━━  ", th.dim));
    phases.extend(item("UPLOAD", st(Phase::Upload, t.ul.is_some()), t.ul.map(|v| format!("{v:.1}")), th.up));

    let (number, num_col) = match t.phase {
        Phase::Idle => ("0.0".to_string(), th.faint),
        Phase::Ping => ("-.-".to_string(), th.dim),
        Phase::Done => (format_mbps(t.dl.unwrap_or(0.0)), th.down),
        Phase::Failed | Phase::Cancelled => (format_mbps(t.live), th.dim),
        _ => (format_mbps(t.live), dir_col),
    };

    let bar_w = c.width.saturating_sub(16).min(60);
    let mut bar = vec![s("[", th.dim)];
    bar.extend(bar_line(bar_w, t.progress, dir_col, th.dim));
    bar.push(s("]  ", th.dim));
    bar.push(sb(format!("{:>3.0}%", t.progress * 100.0), dir_col));

    let mut results = Vec::new();
    if t.dl.is_none() && t.ul.is_none() {
        results.push(match (&t.error, t.phase) {
            (Some(e), _) => sb(e.clone(), th.bad),
            (None, Phase::Idle) => s("press T to start a speed test", th.dim),
            _ => s("", th.dim),
        });
    } else {
        results.push(sb("▼ ", th.down));
        results.push(s("download ", th.dim));
        results.push(s(t.dl.map(|v| format!("{v:.1} Mbps")).unwrap_or_else(|| "--".into()), th.down));
        results.push(s("   ·   ", th.dim));
        results.push(sb("▲ ", th.up));
        results.push(s("upload ", th.dim));
        results.push(s(t.ul.map(|v| format!("{v:.1} Mbps")).unwrap_or_else(|| "--".into()), th.up));
        if let (Some(p), Some(j)) = (t.ping, t.jitter) {
            results.push(s("   ·   ", th.dim));
            results.push(s(format!("ping {p:.0} ms  jitter {j:.0} ms"), th.text));
        }
    }

    let gauge_mode = app.cfg.gauge && avail >= 23 && c.width >= 50;
    let mut lines: Vec<Line> = vec![Line::raw(""), Line::from(phases), Line::raw("")];
    if gauge_mode {
        for _ in 0..11 {
            lines.push(Line::raw(" "));
        }
    } else {
        for d in big_text(&number) {
            lines.push(Line::from(s(d, num_col)));
        }
    }
    lines.push(Line::from(s("M B P S", th.dim)));
    lines.push(Line::raw(""));
    lines.push(Line::from(bar));
    lines.push(Line::raw(""));
    lines.push(Line::from(results));
    if let (Some(e), true) = (&t.error, t.dl.is_some() || t.ul.is_some()) {
        lines.push(Line::from(sb(e.clone(), th.bad)));
    }

    // optional live curve under the text
    let graph_h: usize = if !gauge_mode && t.hist.len() > 1 && avail >= lines.len() + 5 { (avail - lines.len() - 1).min(6) } else { 0 };
    let total = lines.len() + if graph_h > 0 { graph_h + 1 } else { 0 };
    if total > avail {
        lines.retain(|l| l.width() > 0);
    }
    let offset = if avail > total { (avail - total) / 2 } else { 0 };
    let count = lines.len();
    for (i, line) in lines.into_iter().enumerate().take(avail) {
        put_center(buf, c.x, top + (offset + i) as u16, c.width, line);
    }
    if gauge_mode {
        let gy = top + (offset + 3) as u16;
        let live = if matches!(t.phase, Phase::Done) { t.dl.unwrap_or(0.0) } else { t.live };
        let scale = nice_max(t.dl.unwrap_or(0.0).max(t.ul.unwrap_or(0.0)).max(live).max(8.0));
        let gw = c.width.min(64);
        draw_gauge(buf, c.x + (c.width - gw) / 2, gy, gw, 10, live, scale, num_col, th);
        let digits = big_text(&number);
        let dw = digits[0].chars().count() as u16;
        for (i, d) in digits.iter().enumerate() {
            buf.set_string(c.x + (c.width.saturating_sub(dw)) / 2, gy + 4 + i as u16, d, Style::default().fg(num_col));
        }
    }
    if graph_h > 0 {
        let gw = c.width.saturating_sub(10).min(64);
        let gx = c.x + (c.width - gw) / 2;
        let gy = top + (offset + count + 1) as u16;
        let scale = (t.hist.iter().cloned().fold(0.0, f64::max) * 1.1).max(1.0);
        draw_series(buf, gx, gy, gw, graph_h as u16, &t.hist, scale, dir_col, if t.phase == Phase::Upload { th.up_dk } else { th.down_dk }, th.faint, app.cfg.braille);
    }
}
