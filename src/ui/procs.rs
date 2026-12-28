//! Processes view: bandwidth per program, nethogs-style.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use super::*;
use crate::procs::SORT_NAMES;
use crate::settings::Theme;
use crate::util::{fmt_bytes, fmt_rate, truncate};
use crate::App;

pub fn draw(buf: &mut Buffer, c: Rect, app: &App, th: &Theme) {
    let st = &app.procs;
    let vis = st.visible();
    let b = app.cfg.as_bytes;
    let mut head = vec![
        sb(" ◆ PROCESSES", th.down),
        s(format!("  {} programs  ·  sorted by {}", vis.len(), SORT_NAMES[st.sort as usize % 4]), th.dim),
    ];
    if !st.query.is_empty() {
        head.push(s("  ·  search: ", th.dim));
        head.push(sb(st.query.clone(), th.warn));
    }
    put(buf, c.x, c.y, c.width, Line::from(head));
    if let Some(n) = &st.note {
        put_right(buf, c.x, c.y, c.width, Line::from(s(format!("{n} "), th.bad)));
    }

    let (w_rate, w_tot, w_conn) = (11usize, 10usize, 6usize);
    let w_bar = 14usize.min(c.width as usize / 6);
    let w_name = (c.width as usize).saturating_sub(w_rate * 2 + w_tot * 2 + w_conn + w_bar + 8).max(8);
    let xs = {
        let mut x = 1usize;
        let mut v = Vec::new();
        for w in [w_name, w_rate, w_rate, w_tot, w_tot, w_conn, w_bar] {
            v.push(c.x + x as u16);
            x += w + 1;
        }
        v
    };
    let head = Style::default().fg(th.dim);
    for (i, t) in ["PROCESS", "▼ DOWN", "▲ UP", "TOTAL ▼", "TOTAL ▲", "CONNS", "ACTIVITY"].iter().enumerate() {
        buf.set_string(xs[i], c.y + 1, *t, head);
    }
    rule(buf, c.x, c.y + 2, c.width, th);

    let rows = c.height.saturating_sub(4) as usize;
    if vis.is_empty() {
        let msg = if st.note.is_some() { " nothing to show" } else { " waiting for traffic… (totals start when this program started)" };
        put(buf, c.x, c.y + 3, c.width, Line::from(s(msg, th.dim)));
    }
    let max_rate = vis.iter().map(|r| r.rx + r.tx).fold(1.0, f64::max);
    let sel = st.sel.min(vis.len().saturating_sub(1));
    let first = if sel >= rows { sel + 1 - rows } else { 0 };
    for (i, r) in vis.iter().enumerate().skip(first).take(rows) {
        let y = c.y + 3 + (i - first) as u16;
        let base = if i == sel { Style::default().bg(th.faint) } else { Style::default() };
        if i == sel {
            buf.set_string(c.x, y, " ".repeat(c.width as usize), base);
        }
        register_row(app, Rect::new(c.x, y, c.width, 1), i);
        let name = if r.pid > 0 { format!("{} ({})", r.name, r.pid) } else { r.name.clone() };
        buf.set_string(xs[0], y, truncate(&name, w_name), base.fg(th.text));
        buf.set_string(xs[1], y, format!("{:>w_rate$}", truncate(&fmt_rate(r.rx, b), w_rate)), base.fg(if r.rx > 0.5 { th.down } else { th.dim }));
        buf.set_string(xs[2], y, format!("{:>w_rate$}", truncate(&fmt_rate(r.tx, b), w_rate)), base.fg(if r.tx > 0.5 { th.up } else { th.dim }));
        buf.set_string(xs[3], y, format!("{:>w_tot$}", fmt_bytes(r.rx_total)), base.fg(th.dim));
        buf.set_string(xs[4], y, format!("{:>w_tot$}", fmt_bytes(r.tx_total)), base.fg(th.dim));
        buf.set_string(xs[5], y, format!("{:>w_conn$}", r.conns), base.fg(th.dim));
        let total = r.rx + r.tx;
        let filled = ((total / max_rate) * w_bar as f64).round() as usize;
        let down_part = if total > 0.0 { (filled as f64 * r.rx / total).round() as usize } else { 0 };
        buf.set_string(xs[6], y, "█".repeat(down_part), base.fg(th.down));
        buf.set_string(xs[6] + down_part as u16, y, "█".repeat(filled.saturating_sub(down_part)), base.fg(th.up));
        buf.set_string(xs[6] + filled as u16, y, "░".repeat(w_bar.saturating_sub(filled)), base.fg(th.faint));
    }
    let note_y = c.y + c.height - 1;
    let msg = if st.udp { " TCP via ss, UDP/QUIC via conntrack" } else { " TCP only; UDP/QUIC needs root + conntrack. Other users' programs need sudo." };
    put(buf, c.x, note_y, c.width, Line::from(s(msg, th.faint)));
}
