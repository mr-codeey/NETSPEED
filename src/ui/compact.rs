//! Compact layout: a tiny always-visible summary for small windows, split
//! panes and status corners. Used automatically below 68x20, or with `L`.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;

use super::*;
use crate::settings::Theme;
use crate::sys::iface_is_up;
use crate::util::{fmt_bytes, fmt_rate};
use crate::App;

pub fn draw(buf: &mut Buffer, area: Rect, app: &App, th: &Theme) {
    if area.width < 10 || area.height < 1 {
        return;
    }
    let (x, w, h) = (area.x, area.width, area.height);
    let m = &app.mon;
    let b = app.cfg.as_bytes;
    let up = iface_is_up(&m.iface) && !app.lat.last_failed;
    let dot = if up { th.good } else { th.bad };
    let ping_col = match app.lat.last {
        Some(ms) if app.cfg.ping_warn_ms > 0 && ms > app.cfg.ping_warn_ms as f64 => th.bad,
        Some(_) => th.good,
        None => th.dim,
    };
    let ping = app.lat.last.map(|v| format!("{v:.0}ms")).unwrap_or_else(|| "--".into());

    if h < 3 || w < 34 {
        // one line: ● ▼ 87 Mbps ▲ 22 Mbps 14ms
        put(buf, x, area.y, w, Line::from(vec![
            sb("● ", dot),
            sb(format!("▼{} ", fmt_rate(m.rx_now, b)), th.down),
            sb(format!("▲{} ", fmt_rate(m.tx_now, b)), th.up),
            s(ping, ping_col),
        ]));
        return;
    }

    let mut y = area.y;
    put(buf, x, y, w, Line::from(vec![
        sb(" ● ", dot),
        sb("NET", th.down),
        sb("SPEED", th.up),
        s(format!("  {}  ping ", m.iface), th.dim),
        s(ping, ping_col),
    ]));
    y += 1;
    for (arrow, rate, hist, col) in [("▼", m.rx_now, &m.rx, th.down), ("▲", m.tx_now, &m.tx, th.up)] {
        let label = format!(" {arrow} {:<10} ", fmt_rate(rate, b));
        let lw = label.chars().count() as u16;
        put(buf, x, y, w, Line::from(sb(label, col)));
        if w > lw + 2 {
            put(buf, x + lw, y, w - lw - 1, Line::from(s(spark(hist, (w - lw - 1) as usize), col)));
        }
        y += 1;
    }
    if h >= 5 && y < area.y + h {
        put(buf, x, y, w, Line::from(vec![
            s(" peak ", th.dim),
            s(fmt_rate(m.rx_peak, b), th.down),
            s(" / ", th.dim),
            s(fmt_rate(m.tx_peak, b), th.up),
            s("  total ", th.dim),
            s(fmt_bytes(m.rx_total), th.down),
            s(" / ", th.dim),
            s(fmt_bytes(m.tx_total), th.up),
        ]));
        y += 1;
    }
    if h >= 6 && y < area.y + h {
        let (trx, ttx) = app.usage.today_total();
        put(buf, x, y, w, Line::from(vec![
            s(" loss ", th.dim),
            s(format!("{:.0}%", app.lat.loss_pct()), if app.lat.loss_pct() > 0.0 { th.bad } else { th.good }),
            s("  today ", th.dim),
            s(format!("▼{}", fmt_bytes(trx)), th.down),
            s(format!(" ▲{}", fmt_bytes(ttx)), th.up),
        ]));
    }
    // alert toast or key hint on the last line
    let last = area.y + h - 1;
    if let Some((msg, level)) = app.alerts.active_toast() {
        put(buf, x, last, w, Line::from(sb(format!(" ⚠ {msg}"), level_color(th, level))));
    } else if h >= 4 {
        put(buf, x, last, w, Line::from(vec![sb(" [L]", th.good), s(" full layout  ", th.dim), sb("[Q]", th.good), s(" quit", th.dim)]));
    }
}
