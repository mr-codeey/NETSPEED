//! Devices view: an animated radar plus the list of devices on the LAN, with
//! names, notes and a 24-hour presence history for the selected device.

use std::f64::consts::TAU;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;

use super::*;
use crate::devices::SORT_NAMES;
use crate::settings::Theme;
use crate::util::{fmt_date, fmt_hms, local_now, truncate};
use crate::App;

fn plot(buf: &mut Buffer, area: Rect, x: f64, y: f64, ch: &str, style: Style) {
    let (xi, yi) = (x.round() as i32, y.round() as i32);
    if xi >= area.x as i32 && xi < (area.x + area.width) as i32 && yi >= area.y as i32 && yi < (area.y + area.height) as i32 {
        buf.set_string(xi as u16, yi as u16, ch, style);
    }
}

fn angle_diff(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(TAU);
    d.min(TAU - d)
}

fn draw_radar(buf: &mut Buffer, area: Rect, app: &App, th: &Theme) {
    if area.width < 12 || area.height < 7 {
        return;
    }
    let mut ry = (area.height as f64 - 1.0) / 2.0;
    let mut rx = ry * 2.0;
    if rx > (area.width as f64 - 1.0) / 2.0 {
        rx = (area.width as f64 - 1.0) / 2.0;
        ry = rx / 2.0;
    }
    let cx = area.x as f64 + (area.width as f64 - 1.0) / 2.0;
    let cy = area.y as f64 + (area.height as f64 - 1.0) / 2.0;
    for frac in [1.0 / 3.0, 2.0 / 3.0, 1.0] {
        let steps = ((TAU * rx * frac) * 1.4) as usize + 12;
        for i in 0..steps {
            let a = TAU * i as f64 / steps as f64;
            plot(buf, area, cx + rx * frac * a.cos(), cy + ry * frac * a.sin(), "·", Style::default().fg(th.border));
        }
    }
    for i in 0..=(rx * 2.0) as usize {
        let t = i as f64 / (rx * 2.0) * 2.0 - 1.0;
        plot(buf, area, cx + rx * t, cy, "·", Style::default().fg(th.faint));
    }
    for i in 0..=(ry * 2.0) as usize {
        let t = i as f64 / (ry * 2.0) * 2.0 - 1.0;
        plot(buf, area, cx, cy + ry * t, "·", Style::default().fg(th.faint));
    }
    let beam = app.tick as f64 * 0.07;
    for k in (0..16).rev() {
        let a = beam - k as f64 * 0.055;
        let color = lerp(th.faint, th.good, 1.0 - k as f64 / 16.0);
        let ch = if k == 0 { "█" } else if k < 3 { "▓" } else if k < 7 { "▒" } else { "░" };
        let steps = (rx * 1.3) as usize;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            plot(buf, area, cx + rx * t * a.cos(), cy + ry * t * a.sin(), ch, Style::default().fg(color));
        }
    }
    let blink = (app.tick / 3) % 2 == 0;
    for d in &app.devs.list {
        if d.ip.is_unspecified() {
            continue;
        }
        let h = d.hash();
        let ang = (h % 3600) as f64 / 3600.0 * TAU;
        let ring = if d.is_me { 0.2 } else { 0.3 + 0.62 * ((h >> 16) % 1000) as f64 / 1000.0 };
        let (dx, dy) = if d.is_gateway { (cx, cy) } else { (cx + rx * ring * ang.cos(), cy + ry * ring * ang.sin()) };
        let lit = d.online && angle_diff(ang, beam.rem_euclid(TAU)) < 0.3;
        let (ch, color) = if d.is_gateway {
            ("◆", th.warn)
        } else if d.is_me {
            ("◉", th.up)
        } else if d.is_new() {
            (if blink { "◉" } else { "○" }, th.bad)
        } else if !d.online {
            ("○", th.dim)
        } else if lit {
            ("◉", th.text)
        } else {
            ("●", th.down)
        };
        plot(buf, area, dx, dy, ch, Style::default().fg(color).add_modifier(Modifier::BOLD));
    }
}

fn fmt_ts(t: i64) -> String {
    if t <= 0 {
        "-".into()
    } else {
        format!("{} {}", fmt_date(t.div_euclid(86_400)), &fmt_hms(t)[..5])
    }
}

pub fn draw(buf: &mut Buffer, f: Rect, c: Rect, app: &App, th: &Theme) {
    let st = &app.devs;
    let ago = st.last_scan.map(|t| format!("{}s ago", t.elapsed().as_secs())).unwrap_or_else(|| "never".into());
    let status = if st.scanning {
        sb(format!("scanning{}", ".".repeat(((app.tick / 3) % 4) as usize)), th.warn)
    } else {
        s(format!("last scan {ago}"), th.dim)
    };
    let mut head = vec![
        sb(" ◆ DEVICES", th.down),
        s(format!("  {} connected  ·  ", st.online_count()), th.text),
        status,
        s(format!("  ·  sort {}", SORT_NAMES[st.sort as usize % 4]), th.dim),
    ];
    if !st.query.is_empty() {
        head.push(s("  ·  find ", th.dim));
        head.push(sb(st.query.clone(), th.warn));
    }
    put(buf, c.x, c.y, c.width, Line::from(head));
    if let Some(e) = &st.error {
        put_right(buf, c.x, c.y, c.width, Line::from(s(format!("{e} "), th.bad)));
    }
    let top = c.y + 2;
    let h = c.height - 2;
    let radar_w = if c.width >= 96 { (c.width * 2 / 5).min(46) } else { 0 };
    if radar_w > 0 {
        let mid_x = c.x + radar_w;
        hsep(buf, f, top - 1, th, Some((mid_x, "╦")));
        vline(buf, mid_x, top, h, th);
        draw_radar(buf, Rect::new(c.x + 1, top + 1, radar_w - 2, h.saturating_sub(3)), app, th);
        let legend = Line::from(vec![
            s("◆ ", th.warn), s("router ", th.dim), s("◉ ", th.up), s("you ", th.dim), s("● ", th.down), s("device ", th.dim), s("◉ ", th.bad), s("new", th.dim),
        ]);
        put_center(buf, c.x, top + h - 1, radar_w, legend);
    } else {
        hsep(buf, f, top - 1, th, None);
    }

    let lx = if radar_w > 0 { c.x + radar_w + 1 } else { c.x };
    let lw = (c.width - if radar_w > 0 { radar_w + 1 } else { 0 }) as usize;
    let detail_h: u16 = if h >= 17 { 6 } else { 0 };
    let (w_ip, w_mac, w_stat) = (15usize, 17usize, 7usize);
    let w_kind = if lw >= 92 { 14usize } else { 0 };
    let name_off = 2 + w_ip + 1 + w_mac + 1 + if w_kind > 0 { w_kind + 1 } else { 0 };
    let w_name = lw.saturating_sub(name_off + w_stat + 2);
    let colx = |off: usize| lx + off as u16;
    let head_st = Style::default().fg(th.dim);
    buf.set_string(colx(2), top, "IP ADDRESS", head_st);
    buf.set_string(colx(2 + w_ip + 1), top, "MAC", head_st);
    if w_kind > 0 {
        buf.set_string(colx(2 + w_ip + 1 + w_mac + 1), top, "TYPE", head_st);
    }
    buf.set_string(colx(name_off), top, "NAME", head_st);
    buf.set_string(colx(lw.saturating_sub(w_stat + 1)), top, "STATUS", head_st);
    rule(buf, lx, top + 1, lw as u16, th);

    // Show only devices currently connected; historical/offline entries remain stored internally.
    let vis: Vec<usize> = st.visible().into_iter().filter(|&i| st.list[i].online).collect();
    let rows = h.saturating_sub(2 + detail_h) as usize;
    if vis.is_empty() {
        let msg = if st.scanning { " scanning the network…" } else { " no devices - press S to scan" };
        put(buf, lx, top + 2, lw as u16, Line::from(s(msg, th.dim)));
        return;
    }
    let sel = st.sel.min(vis.len() - 1);
    let first = if sel >= rows { sel + 1 - rows } else { 0 };
    for (i, &di) in vis.iter().enumerate().skip(first).take(rows) {
        let d = &st.list[di];
        let y = top + 2 + (i - first) as u16;
        let base = if i == sel { Style::default().bg(th.faint) } else { Style::default() };
        if i == sel {
            buf.set_string(lx, y, " ".repeat(lw), base);
        }
        register_row(app, Rect::new(lx, y, lw as u16, 1), i);
        let (mark, mark_col) = if d.is_gateway { ("◆", th.warn) } else if d.is_me { ("◉", th.up) } else { (" ", th.dim) };
        let who = d.display_name();
        let who = if who.is_empty() { "-".to_string() } else { who };
        let tag = if d.is_gateway { " (router)" } else if d.is_me { " (this device)" } else { "" };
        let (stat, stat_col): (&str, Color) = if d.is_new() { ("NEW", th.bad) } else if d.online { ("online", th.good) } else { ("away", th.dim) };
        let ip = if d.ip.is_unspecified() { "-".to_string() } else { d.ip.to_string() };
        buf.set_string(colx(0), y, mark, base.fg(mark_col));
        buf.set_string(colx(2), y, truncate(&ip, w_ip), base.fg(if d.online { th.text } else { th.dim }));
        buf.set_string(colx(2 + w_ip + 1), y, truncate(&d.mac, w_mac), base.fg(th.dim));
        if w_kind > 0 {
            buf.set_string(colx(2 + w_ip + 1 + w_mac + 1), y, truncate(&d.kind, w_kind), base.fg(th.warn));
        }
        buf.set_string(colx(name_off), y, truncate(&format!("{who}{tag}"), w_name), base.fg(if d.online { th.text } else { th.dim }));
        buf.set_string(colx(lw.saturating_sub(w_stat + 1)), y, stat, base.fg(stat_col).add_modifier(Modifier::BOLD));
    }

    // details of the selected device
    if detail_h > 0 {
        let d = &st.list[vis[sel]];
        let dy = top + h - detail_h;
        rule(buf, lx, dy, lw as u16, th);
        let now = local_now();
        let name = d.display_name();
        let mut l1 = vec![sb(format!(" {}", if name.is_empty() { d.mac.clone() } else { name }), th.text)];
        if !d.kind.is_empty() || !d.model.is_empty() {
            l1.push(s(format!("   {} {}", d.kind, d.model).trim_end().to_string(), th.warn));
        }
        if !d.nick.is_empty() {
            l1.push(s("   (your nickname)", th.faint));
        }
        put(buf, lx, dy + 1, lw as u16, Line::from(l1));
        put(buf, lx, dy + 2, lw as u16, Line::from(s(format!(" {}  ·  {}  ·  {}", d.ip, d.mac, if d.vendor.is_empty() { "unknown maker" } else { &d.vendor }), th.dim)));
        put(buf, lx, dy + 3, lw as u16, Line::from(s(format!(" first seen {}   last seen {}{}", fmt_ts(d.first_seen), fmt_ts(d.last_seen), if d.services.is_empty() { String::new() } else { format!("   services: {}", d.services.join(", ")) }), th.dim)));
        let cells = lw.saturating_sub(34).clamp(10, 48);
        let bar = st.presence(&d.mac, cells, now);
        let (n, secs) = st.day_summary(&d.mac, now);
        let mut spans = vec![s(" last 24h ", th.dim)];
        for v in bar {
            spans.push(if v > 0.66 { s("█", th.good) } else if v > 0.33 { s("▄", th.good) } else if v > 0.02 { s("▁", th.good) } else { s("·", th.faint) });
        }
        spans.push(s(format!("  {n}x, {}h {}m online", secs / 3600, (secs / 60) % 60), th.dim));
        put(buf, lx, dy + 4, lw as u16, Line::from(spans));
        let note = if d.note.is_empty() { " [n] nickname  [N] note  [P] scan ports".to_string() } else { format!(" note: {}", d.note) };
        put(buf, lx, dy + 5, lw as u16, Line::from(s(truncate(&note, lw), th.faint)));
    } else if !st.have_vendor_db && st.list.iter().any(|d| d.vendor.is_empty()) && h > 6 {
        put(buf, lx, top + h - 1, lw as u16, Line::from(s(" tip: install `hwdata` to show manufacturer names", th.faint)));
    }
}
