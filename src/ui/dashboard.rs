//! Dashboard: banner, live throughput graphs, session stats, latency.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::art::{BANNER, BANNER_W, SUBTITLE};
use super::*;
use crate::settings::Theme;
use crate::sys::iface_is_up;
use crate::util::{fmt_bytes, fmt_rate, fmt_uptime};
use crate::App;

pub fn draw(buf: &mut Buffer, f: Rect, c: Rect, app: &App, th: &Theme) {
    let big = c.width >= BANNER_W + 6 && c.height >= 25;
    let banner_h: u16 = if big { 9 } else { 1 };
    let graph_h = c.height.saturating_sub(banner_h + 10);
    let mut y = c.y;

    // Static brand banner; keep the dashboard calm and readable.
    if big {
        y += 1;
        for (a, b) in BANNER.iter() {
            let mut spans = Vec::new();
            let mut col = 0i64;
            for (part, base, dark) in [(a, th.down, th.down_dk), (b, th.up, th.up_dk)] {
                for ch in part.chars() {
                    let color = if ch == '█' { base } else { dark };
                    spans.push(Span::styled(ch.to_string(), Style::default().fg(color)));
                }
            }
            put_center(buf, c.x, y, c.width, Line::from(spans));
            y += 1;
        }
        put_center(buf, c.x, y, c.width, Line::from(s(SUBTITLE, th.dim)));
        y += 2;
    } else {
        let line = Line::from(vec![sb("N E T ", th.down), sb("S P E E D", th.up), s("  ·  network monitor", th.dim)]);
        put_center(buf, c.x, y, c.width, line);
        y += 1;
    }

    // Compact health summary sits with the NETSPEED identity instead of occupying a full footer row.
    let loss = app.lat.loss_pct();
    let loss_bad = app.cfg.loss_warn_pct > 0 && loss >= app.cfg.loss_warn_pct as f64;
    let (td_rx, td_tx) = app.usage.today_total();
    let summary = Line::from(vec![
        s(" LOSS ", th.dim), s(format!("{loss:.0}%"), if loss_bad || loss > 0.0 { th.bad } else { th.good }),
        s("  DROPPED ", th.dim), s(app.lat.dropped.to_string(), if app.lat.dropped > 0 { th.bad } else { th.good }),
        s("  UP ", th.dim), s(fmt_uptime(app.mon.started.elapsed()), th.text),
        s("  TODAY ", th.dim), s(format!("▼{}", fmt_bytes(td_rx)), th.down), s(format!(" ▲{}", fmt_bytes(td_tx)), th.up),
    ]);
    put(buf, c.x, y, c.width, summary);
    y += 1;

    // Two clean throughput panels; latency is intentionally kept off the dashboard.
    let left_w = (c.width - 1) / 2;
    let right_w = c.width - 1 - left_w;
    let mid_x = c.x + left_w;
    let seps: Vec<u16> = vec![mid_x];
    hsep(buf, f, y, th, None);
    y += 1;

    let m = &app.mon;
    let up = iface_is_up(&m.iface) && !app.lat.last_failed;
    let pulse = (app.tick / 5) % 2 == 0;
    let dot = if up { th.good } else { th.bad };
    let dot_style = if pulse { Style::default().fg(dot).add_modifier(Modifier::BOLD) } else { Style::default().fg(dot) };
    let mut left = vec![
        Span::styled(" ●", dot_style),
        sb(if up { " ONLINE" } else { " OFFLINE" }, dot),
        s(format!("  ·  {}  ·  {}", m.iface, app.ip), th.dim),
    ];
    if m.paused {
        left.push(sb("  [PAUSED]", th.bad));
    }
    put(buf, c.x, y, c.width, Line::from(left));
    y += 1;
    hsep(buf, f, y, th, None);
    for sx in &seps {
        buf.set_string(*sx, y, "╦", Style::default().fg(th.border));
    }
    y += 1;

    // panels
    let panel_rows = 5 + graph_h;
    for sx in &seps {
        vline(buf, *sx, y, panel_rows, th);
    }
    let b = app.cfg.as_bytes;
    let panels = [
        (c.x, left_w, " ▼ DOWNLOAD", &m.rx, m.rx_now, m.rx_peak, m.rx_total, th.down, th.down_dk, true),
        (mid_x + 1, right_w, " ▲ UPLOAD", &m.tx, m.tx_now, m.tx_peak, m.tx_total, th.up, th.up_dk, false),
    ];
    for (px, pw, title, hist, now, peak, total, bright, dark, _leftward) in panels {
        let window_max = hist.iter().cloned().fold(0.0, f64::max);
        let scale = (window_max * 1.1).max(125_000.0);
        let speed_txt = format!("{} ", fmt_rate(now, b));
        put(buf, px, y, pw, Line::from(sb(title, bright)));
        put_right(buf, px, y, pw, Line::from(sb(speed_txt.clone(), bright)));
        let used = title.chars().count() + speed_txt.chars().count() + 3;
        if pw as usize > used + 4 {
            let track = "·".repeat(pw.saturating_sub(used as u16) as usize);
            put(buf, px + title.chars().count() as u16 + 1, y, pw - used as u16, Line::from(s(track, th.faint)));
        }
        draw_series(buf, px + 1, y + 2, pw.saturating_sub(2), graph_h, hist, scale, bright, dark, th.faint, app.cfg.braille);
        let bar_y = y + 3 + graph_h;
        let bw = pw.saturating_sub(8);
        let mut spans = vec![s(" ", th.text)];
        spans.extend(bar_line(bw, now / scale, bright, th.dim));
        spans.push(sb(format!("  {:>3.0}%", (now / scale * 100.0).clamp(0.0, 100.0)), bright));
        put(buf, px, bar_y, pw, Line::from(spans));
        let mut st = vec![s(" peak ", th.dim), s(fmt_rate(peak, b), bright)];
        if pw >= 46 {
            st.push(s("  avg ", th.dim));
            st.push(s(fmt_rate(m.avg(total), b), bright));
        }
        st.push(s("  total ", th.dim));
        st.push(s(fmt_bytes(total), bright));
        put(buf, px, bar_y + 1, pw, Line::from(st));
    }
    y += panel_rows;

    hsep(buf, f, y, th, None);
    for sx in &seps {
        buf.set_string(*sx, y, "╩", Style::default().fg(th.border));
    }
    y += 1;

}
