//! Settings view: appearance, alert thresholds, data cap, plus the alert log.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use super::*;
use crate::settings::{Config, Theme, THEMES};
use crate::util::fmt_hms;
use crate::App;

/// (section, label, value) for every row; the order matches `App::adjust_setting`.
pub fn rows(cfg: &Config) -> Vec<(&'static str, &'static str, String)> {
    let off_or = |v: u32, unit: &str| if v == 0 { "off".to_string() } else { format!("{v} {unit}") };
    let onoff = |b: bool| if b { "on".to_string() } else { "off".to_string() };
    vec![
        ("APPEARANCE", "Theme", cfg.theme().name.to_string()),
        ("", "Graph style", if cfg.braille { "braille (smooth)".into() } else { "blocks".to_string() }),
        ("", "Units", if cfg.as_bytes { "bytes (MB/s)".into() } else { "bits (Mbps)".to_string() }),
        ("", "Layout", ["auto", "compact", "full"][cfg.layout as usize % 3].to_string()),
        ("", "Speed test display", if cfg.gauge { "speedometer".into() } else { "big digits".to_string() }),
        ("", "Mouse support", onoff(cfg.mouse)),
        ("THRESHOLDS", "Ping warning above", off_or(cfg.ping_warn_ms, "ms")),
        ("", "Packet-loss warning at", off_or(cfg.loss_warn_pct, "%")),
        ("", "Min download (speed test)", off_or(cfg.min_down, "Mbps")),
        ("", "Min upload (speed test)", off_or(cfg.min_up, "Mbps")),
        ("DATA CAP", "Monthly data cap", off_or(cfg.cap_gb, "GB")),
        ("", "Billing period starts on day", cfg.reset_day.to_string()),
        ("ALERTS", "Sound alerts", onoff(cfg.sound)),
        ("", "Terminal bell", onoff(cfg.bell)),
        ("", "Desktop notification", onoff(cfg.notify)),
        ("PRIVACY", "Reverse DNS host names", onoff(cfg.rdns)),
        ("", "GeoIP lookups (ipwho.is)", onoff(cfg.geoip)),
    ]
}

pub fn draw(buf: &mut Buffer, f: Rect, c: Rect, app: &App, th: &Theme) {
    let split = c.width >= 96;
    let left_w = if split { 52 } else { c.width };
    let all = rows(&app.cfg);
    let sel = app.settings_sel.min(all.len() - 1);

    // scroll so the selected row (and its section title) is always visible
    let mut line_of = Vec::new();
    let mut ln = 0usize;
    for (section, _, _) in all.iter() {
        if !section.is_empty() {
            ln += 1;
        }
        line_of.push(ln);
        ln += 1;
    }
    let visible = c.height.saturating_sub(1) as usize;
    let scroll = (line_of[sel] + 1).saturating_sub(visible);
    let mut y = c.y;
    let mut line_no = 0usize;
    for (i, (section, label, value)) in all.iter().enumerate() {
        if !section.is_empty() {
            if line_no >= scroll && y < c.y + c.height {
                put(buf, c.x, y, left_w, Line::from(sb(format!(" {section}"), th.down)));
                y += 1;
            }
            line_no += 1;
        }
        if line_no < scroll {
            line_no += 1;
            continue;
        }
        line_no += 1;
        if y >= c.y + c.height {
            break;
        }
        let selected = i == sel;
        let base = if selected { Style::default().bg(th.faint) } else { Style::default() };
        if selected {
            buf.set_string(c.x, y, " ".repeat(left_w as usize), base);
        }
        register_row(app, Rect::new(c.x, y, left_w, 1), i);
        buf.set_string(c.x + 1, y, if selected { "▸" } else { " " }, base.fg(th.up));
        buf.set_string(c.x + 3, y, *label, base.fg(if selected { th.text } else { th.dim }));
        let vx = c.x + 34.min(left_w.saturating_sub(18));
        if i == 0 {
            // theme swatch
            let t = &THEMES[app.cfg.theme % THEMES.len()];
            let mut x = vx;
            buf.set_string(x, y, t.name, base.fg(th.text).add_modifier(Modifier::BOLD));
            x += t.name.len() as u16 + 1;
            for col in [t.down, t.up, t.warn, t.border] {
                buf.set_string(x, y, "██", base.fg(col));
                x += 2;
            }
        } else {
            let off = value == "off";
            buf.set_string(vx, y, value, base.fg(if off { th.dim } else { th.text }).add_modifier(Modifier::BOLD));
        }
        y += 1;
    }
    put(buf, c.x, c.y + c.height - 1, left_w, Line::from(s(" ←/→ change · Enter toggles · saved automatically", th.faint)));

    // alert log
    let (lx, lw, ly) = if split { (c.x + left_w + 1, c.width - left_w - 1, c.y) } else { (c.x, c.width, y + 1) };
    if split {
        vline(buf, c.x + left_w, c.y, c.height, th);
        buf.set_string(c.x + left_w, c.y - 1, "╦", Style::default().fg(th.border));
        hsep(buf, f, c.y - 1, th, Some((c.x + left_w, "╦")));
        buf.set_string(c.x + left_w, c.y + c.height, "╩", Style::default().fg(th.border));
        hsep(buf, f, c.y + c.height, th, Some((c.x + left_w, "╩")));
    }
    if ly + 1 >= c.y + c.height {
        return;
    }
    put(buf, lx, ly, lw, Line::from(vec![sb(" ALERT LOG", th.down), s(format!("  ({} total)", app.alerts.log.len()), th.dim)]));
    let rows_avail = (c.y + c.height).saturating_sub(ly + 1) as usize;
    if app.alerts.log.is_empty() {
        put(buf, lx, ly + 1, lw, Line::from(s(" nothing yet - alerts appear here", th.dim)));
    }
    for (i, a) in app.alerts.log.iter().rev().take(rows_avail).enumerate() {
        let col = level_color(th, a.level);
        let icon = if a.level == crate::alerts::Level::Info { "✔" } else { "⚠" };
        put(buf, lx, ly + 1 + i as u16, lw, Line::from(vec![
            s(format!(" {} ", fmt_hms(a.at)), th.dim),
            sb(format!("{icon} "), col),
            s(a.msg.clone(), th.text),
        ]));
    }
}
