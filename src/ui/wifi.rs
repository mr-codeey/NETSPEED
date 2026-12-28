//! Wi-Fi view: link status, signal history, nearby networks, roaming log and
//! the "walking mode" signal meter.

use std::collections::VecDeque;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;

use super::art::big_text;
use super::*;
use crate::alerts::Level;
use crate::settings::Theme;
use crate::util::{fmt_date, fmt_hms, truncate};
use crate::wifi::{band_of, channel_of, dbm_fraction, quality_label, WifiState, SORT_NAMES};
use crate::App;

fn quality_color(dbm: i32, th: &Theme) -> Color {
    match dbm {
        d if d >= -60 => th.good,
        d if d >= -70 => th.warn,
        _ => th.bad,
    }
}

pub fn draw(buf: &mut Buffer, frame: Rect, c: Rect, app: &App, th: &Theme) {
    let w = &app.wifi;
    let Some(iface) = &w.iface else {
        put_center(buf, c.x, c.y + c.height / 2 - 1, c.width, Line::from(sb("No Wi-Fi interface found", th.warn)));
        put_center(buf, c.x, c.y + c.height / 2 + 1, c.width, Line::from(s("this tab needs a wireless card (laptops have one, most desktops don't)", th.dim)));
        return;
    };
    if w.meter {
        return meter(buf, c, app, th);
    }
    if w.show_events {
        return events(buf, c, app, th);
    }
    let info = w.info.clone().unwrap_or_default();
    let connected = info.ssid.is_some() || info.signal_dbm.is_some();

    let mut l0 = vec![sb(" ◉ ", th.down)];
    match &info.ssid {
        Some(ssid) => l0.push(sb(ssid.clone(), th.text)),
        None => l0.push(sb(if connected { "(connected)" } else { "not connected" }, th.bad)),
    }
    l0.push(s(format!("  ·  {iface}"), th.dim));
    if let Some(freq) = info.freq_mhz {
        l0.push(s(format!("  ·  {} ch {} ({} MHz)", band_of(freq), channel_of(freq), freq), th.dim));
    }
    put(buf, c.x, c.y, c.width, Line::from(l0));

    let mut l1 = vec![s(" signal ", th.dim)];
    if let Some(dbm) = info.signal_dbm {
        let col = quality_color(dbm, th);
        l1.push(sb(format!("{dbm} dBm "), col));
        l1.extend(bar_line(20, dbm_fraction(dbm as f64), col, th.faint));
        l1.push(sb(format!("  {}", quality_label(dbm)), col));
    } else {
        l1.push(s("--", th.dim));
    }
    put(buf, c.x, c.y + 1, c.width, Line::from(l1));

    let mut l2 = vec![s(" link   ", th.dim), sb("▼ ", th.down)];
    l2.push(s(info.rx_mbps.map(|v| format!("{v:.0} Mbps")).unwrap_or_else(|| "--".into()), th.down));
    l2.push(s("   ", th.dim));
    l2.push(sb("▲ ", th.up));
    l2.push(s(info.tx_mbps.map(|v| format!("{v:.0} Mbps")).unwrap_or_else(|| "--".into()), th.up));
    if let Some(b) = &info.bssid {
        l2.push(s(format!("   ·   AP {b}"), th.dim));
    }
    put(buf, c.x, c.y + 2, c.width, Line::from(l2));
    hsep(buf, frame, c.y + 3, th, None);

    let gh = (c.height.saturating_sub(13)).clamp(3, 8);
    put(buf, c.x, c.y + 4, c.width, Line::from(vec![sb(" SIGNAL HISTORY", th.down), s("  (-90 dBm .. -30 dBm)", th.dim)]));
    let hist: VecDeque<f64> = w.sig_hist.iter().map(|d| dbm_fraction(*d)).collect();
    draw_series(buf, c.x + 1, c.y + 5, c.width - 2, gh, &hist, 1.0, th.down, th.down_dk, th.faint, app.cfg.braille);
    let sep_y = c.y + 5 + gh;
    hsep(buf, frame, sep_y, th, None);

    let chart_w: u16 = if c.width >= 110 { 34 } else { 0 };
    let list_w = c.width - if chart_w > 0 { chart_w + 1 } else { 0 };
    let top = sep_y + 1;
    let vis = w.visible();
    let mut hdr = vec![sb(format!(" NEARBY NETWORKS ({})", vis.len()), th.down), s(format!("  sort {}", SORT_NAMES[w.sort as usize % 3]), th.dim)];
    if !w.query.is_empty() {
        hdr.push(s("  find ", th.dim));
        hdr.push(sb(w.query.clone(), th.warn));
    }
    if w.scanning {
        hdr.push(s("  (scanning…)", th.dim));
    }
    put(buf, c.x, top, list_w, Line::from(hdr));
    if let Some(n) = &w.deep_note {
        put_right(buf, c.x, top, list_w, Line::from(s(format!("{} ", truncate(n, 60)), if w.deep_scanning { th.warn } else { th.dim })));
    }
    let rows = (c.y + c.height).saturating_sub(top + 2) as usize;
    if let Some(note) = &w.note {
        put(buf, c.x, top + 1, list_w, Line::from(s(format!(" {note}"), th.dim)));
    } else if w.aps.is_empty() {
        put(buf, c.x, top + 1, list_w, Line::from(s(" no networks listed yet", th.dim)));
    }
    let lw = list_w as usize;
    let deep = w.aps.iter().any(|a| a.deep) && lw >= 96;
    let (w_ch, w_band, w_bar, w_pct, w_sec) = (4usize, 8usize, 10usize, 5usize, 8usize);
    let extra = if deep { 15 } else { 0 };
    let w_ssid = lw.saturating_sub(2 + w_ch + w_band + w_bar + w_pct + w_sec + extra + 6).max(8);
    let sel = w.sel.min(vis.len().saturating_sub(1));
    let first = if sel >= rows { sel + 1 - rows } else { 0 };
    for (i, &ai) in vis.iter().enumerate().skip(first).take(rows) {
        let ap = &w.aps[ai];
        let y = top + 1 + (i - first) as u16;
        if y >= c.y + c.height {
            break;
        }
        let base = if i == sel { Style::default().bg(th.faint) } else { Style::default() };
        if i == sel {
            buf.set_string(c.x, y, " ".repeat(lw), base);
        }
        register_row(app, Rect::new(c.x, y, list_w, 1), i);
        let dbm_est = -90 + (ap.signal_pct as i32 * 60 / 100);
        let col = quality_color(dbm_est, th);
        let mut x = c.x;
        buf.set_string(x, y, if ap.in_use { " ●" } else { "  " }, base.fg(th.good).add_modifier(Modifier::BOLD));
        x += 3;
        buf.set_string(x, y, truncate(&ap.ssid, w_ssid), base.fg(if ap.in_use { th.text } else { th.dim }));
        x += w_ssid as u16 + 1;
        buf.set_string(x, y, format!("{:>3}", ap.channel), base.fg(th.text));
        x += w_ch as u16 + 1;
        buf.set_string(x, y, band_of(ap.freq_mhz), base.fg(th.dim));
        x += w_band as u16 + 1;
        let filled = (ap.signal_pct as usize * w_bar / 100).min(w_bar);
        buf.set_string(x, y, "█".repeat(filled), base.fg(col));
        buf.set_string(x + filled as u16, y, "░".repeat(w_bar - filled), base.fg(th.faint));
        x += w_bar as u16 + 1;
        buf.set_string(x, y, format!("{:>3}%", ap.signal_pct), base.fg(col));
        x += w_pct as u16;
        buf.set_string(x, y, truncate(&ap.security, w_sec), base.fg(th.dim));
        x += w_sec as u16 + 1;
        if deep {
            let width = ap.width.map(|v| format!("{v}MHz")).unwrap_or_default();
            let load = ap.util_pct.map(|u| format!("load {u}%")).unwrap_or_default();
            buf.set_string(x, y, format!("{width:<6} {load}"), base.fg(th.warn));
        }
    }

    if chart_w > 0 {
        let cx = c.x + list_w + 1;
        vline(buf, cx - 1, sep_y + 1, c.y + c.height - sep_y - 1, th);
        hsep(buf, frame, sep_y, th, Some((cx - 1, "╦")));
        put(buf, cx, top, chart_w, Line::from(sb(" 2.4 GHz CHANNELS", th.down)));
        let counts = w.channel_counts(1, 13, "2.4 GHz");
        let max = counts.iter().map(|c| c.1).max().unwrap_or(0).max(1);
        let ch_h = (c.y + c.height).saturating_sub(top + 3).clamp(1, 6);
        for (i, (ch, n)) in counts.iter().enumerate() {
            let x = cx + 1 + i as u16 * 2;
            let h = (*n * ch_h as usize + max - 1) / max;
            for r in 0..ch_h as usize {
                let y = top + 1 + (ch_h as usize - 1 - r) as u16;
                if r < h && *n > 0 {
                    let col = if *n >= 3 { th.bad } else if *n == 2 { th.warn } else { th.good };
                    buf.set_string(x, y, "█", Style::default().fg(col));
                }
            }
            let mine = info.freq_mhz.map_or(false, |f| band_of(f) == "2.4 GHz" && channel_of(f) == *ch);
            buf.set_string(x, top + 1 + ch_h, format!("{}", ch % 10), Style::default().fg(if mine { th.up } else { th.dim }));
        }
    }
}

fn events(buf: &mut Buffer, c: Rect, app: &App, th: &Theme) {
    let w = &app.wifi;
    put(buf, c.x, c.y, c.width, Line::from(vec![
        sb(" ◆ ROAMING & CONNECTION LOG", th.down),
        s(format!("  {} events  ·  [E] back", w.events.len()), th.dim),
    ]));
    rule(buf, c.x, c.y + 1, c.width, th);
    if w.events.is_empty() {
        put(buf, c.x, c.y + 2, c.width, Line::from(s(" nothing yet: connects, disconnects and access-point changes appear here", th.dim)));
        return;
    }
    let rows = c.height.saturating_sub(2) as usize;
    for (i, e) in w.events.iter().rev().take(rows).enumerate() {
        let (icon, col) = if e.level == Level::Warn { ("⚠", th.warn) } else { ("●", th.good) };
        put(buf, c.x, c.y + 2 + i as u16, c.width, Line::from(vec![
            s(format!(" {} {} ", fmt_date(e.at.div_euclid(86_400)), fmt_hms(e.at)), th.dim),
            sb(format!("{icon} "), col),
            s(e.msg.clone(), th.text),
        ]));
    }
}

/// Walking mode: a big live reading for finding the best spot in a room.
fn meter(buf: &mut Buffer, c: Rect, app: &App, th: &Theme) {
    let w = &app.wifi;
    let dbm = w.info.as_ref().and_then(|i| i.signal_dbm);
    put(buf, c.x, c.y, c.width, Line::from(vec![
        sb(" ◆ WALKING MODE", th.down),
        s("  move around and watch the number - higher (closer to 0) is better  ·  [M] exit", th.dim),
    ]));
    rule(buf, c.x, c.y + 1, c.width, th);
    let Some(dbm) = dbm else {
        put_center(buf, c.x, c.y + c.height / 2, c.width, Line::from(sb("not connected - no signal to measure", th.bad)));
        return;
    };
    let col = quality_color(dbm, th);
    let digits = big_text(&dbm.to_string());
    let mut y = c.y + 3;
    for row in digits {
        put_center(buf, c.x, y, c.width, Line::from(sb(row, col)));
        y += 1;
    }
    put_center(buf, c.x, y, c.width, Line::from(s("d B m", th.dim)));
    y += 2;
    // trend over the last few readings
    let n = w.sig_hist.len();
    let avg = |a: usize, b: usize| (a..b).map(|i| w.sig_hist[i]).sum::<f64>() / (b - a).max(1) as f64;
    let (arrow, trend_col, trend_txt) = if n >= 6 {
        let d = avg(n - 3, n) - avg(n - 6, n - 3);
        if d > 1.5 {
            ("▲", th.good, "getting stronger")
        } else if d < -1.5 {
            ("▼", th.bad, "getting weaker")
        } else {
            ("►", th.dim, "steady")
        }
    } else {
        ("►", th.dim, "measuring…")
    };
    let bw = c.width.saturating_sub(30).min(60);
    let mut line = bar_line(bw, dbm_fraction(dbm as f64), col, th.faint);
    line.push(sb(format!("  {}", quality_label(dbm)), col));
    line.push(sb(format!("   {arrow} {trend_txt}"), trend_col));
    put_center(buf, c.x, y, c.width, Line::from(line));
    y += 2;
    let beep = if app.cfg.sound {
        if crate::sound::available() { format!("♪ beeping every {:.1} s, higher pitch = stronger", WifiState::beep_interval(dbm) as f64 / 1000.0) } else { "no audio player found, beeps disabled".to_string() }
    } else {
        "sound is off (Settings > Sound alerts) - enable it to hear the signal".to_string()
    };
    put_center(buf, c.x, y, c.width, Line::from(s(beep, th.dim)));
    y += 2;
    let gh = (c.y + c.height).saturating_sub(y + 1);
    if gh >= 3 {
        let hist: VecDeque<f64> = w.sig_hist.iter().map(|d| dbm_fraction(*d)).collect();
        draw_series(buf, c.x + 1, y, c.width - 2, gh, &hist, 1.0, col, th.faint, th.faint, app.cfg.braille);
    }
}
