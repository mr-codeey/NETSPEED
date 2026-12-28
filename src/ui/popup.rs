//! Modal boxes: text input, connection details and the Wi-Fi QR code.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;

use super::*;
use crate::conns::service_name;
use crate::settings::Theme;
use crate::util::truncate;
use crate::{App, InputPurpose, Popup};

pub fn draw(buf: &mut Buffer, area: Rect, app: &App, th: &Theme) {
    if let Some(inp) = &app.input {
        draw_input(buf, area, inp, app, th);
    } else if let Some(p) = &app.popup {
        match p {
            Popup::Conn(d) => draw_conn(buf, area, d, app, th),
            Popup::Qr { ssid, password, matrix, reveal, note } => draw_qr(buf, area, ssid, password, matrix, *reveal, note.as_deref(), th),
        }
    }
}

fn draw_input(buf: &mut Buffer, area: Rect, inp: &crate::Input, app: &App, th: &Theme) {
    let w = 72.min(area.width.saturating_sub(4));
    let inner = modal_box(buf, area, w, 6, &inp.title, th);
    let cursor = if (app.tick / 4) % 2 == 0 { "▏" } else { " " };
    let shown = truncate(&format!("{}{}", inp.text, cursor), inner.width.saturating_sub(1) as usize);
    put(buf, inner.x, inner.y + 1, inner.width, Line::from(vec![sb("› ", th.up), s(shown, th.text)]));
    let hint = match inp.purpose {
        InputPurpose::Search(_) => "type to filter · Enter keep · Esc clear",
        InputPurpose::RebootConfirm => "Enter confirm · Esc cancel",
        _ => "Enter apply · Esc cancel",
    };
    put(buf, inner.x, inner.y + 3, inner.width, Line::from(s(hint, th.dim)));
}

fn draw_conn(buf: &mut Buffer, area: Rect, d: &crate::ConnDetails, app: &App, th: &Theme) {
    let c = &d.conn;
    let inner = modal_box(buf, area, 84.min(area.width.saturating_sub(2)), 16, "Connection details", th);
    if app.cfg.rdns {
        app.lookup.request(c.remote, true, app.cfg.geoip);
    }
    let info = app.lookup.get(c.remote);
    let w = inner.width as usize;
    let mut rows: Vec<(String, String, Color)> = Vec::new();
    let proc_txt = match &c.process {
        Some((pid, name)) => format!("{name} (pid {pid})"),
        None => "unknown (owned by another user - run with sudo to see)".to_string(),
    };
    rows.push(("Process".into(), proc_txt, th.down));
    if let Some(e) = &d.exe {
        rows.push(("Program".into(), e.clone(), th.text));
    }
    if let Some(cmd) = &d.cmdline {
        rows.push(("Command".into(), cmd.clone(), th.dim));
    }
    rows.push(("Protocol".into(), format!("{} · {}", c.proto, c.state), th.text));
    rows.push(("Local".into(), format!("{}:{}", c.local, c.lport), th.text));
    let svc = service_name(c.rport).map(|s| format!("  ({s})")).unwrap_or_default();
    rows.push(("Remote".into(), format!("{}:{}{svc}", c.remote, c.rport), th.up));
    rows.push((
        "Host name".into(),
        match (&info.host, app.cfg.rdns) {
            (Some(h), _) => h.clone(),
            (None, true) => "looking up…".into(),
            (None, false) => "(reverse DNS is off in Settings)".into(),
        },
        th.text,
    ));
    let loc = match (&info.geo, app.cfg.geoip) {
        (Some(g), _) => format!("{} {}{}  ·  {}", g.cc, g.country, if g.city.is_empty() { String::new() } else { format!(", {}", g.city) }, g.org),
        (None, true) => "looking up…".into(),
        (None, false) => "(GeoIP is off - enable it in Settings > Privacy; sends the IP to ipwho.is)".into(),
    };
    rows.push(("Location".into(), loc, th.text));
    for (i, (k, v, col)) in rows.iter().enumerate() {
        if i as u16 >= inner.height.saturating_sub(2) {
            break;
        }
        put(buf, inner.x, inner.y + i as u16, inner.width, Line::from(vec![s(format!("{k:<10}"), th.dim), s(truncate(v, w.saturating_sub(10)), *col)]));
    }
    put(buf, inner.x, inner.y + inner.height - 1, inner.width, Line::from(vec![
        sb("[Y]", th.good), s(" copy IP   ", th.dim), sb("[C]", th.good), s(" copy ip:port   ", th.dim), sb("[Esc]", th.good), s(" close", th.dim),
    ]));
}

#[allow(clippy::too_many_arguments)]
fn draw_qr(buf: &mut Buffer, area: Rect, ssid: &str, password: &str, matrix: &[Vec<bool>], reveal: bool, note: Option<&str>, th: &Theme) {
    let n = matrix.len() as u16;
    let need_h = n.div_ceil(2) + 6;
    let need_w = (n + 4).max(46);
    let fits = !matrix.is_empty() && area.height >= need_h + 2 && area.width >= need_w + 2;
    let h = if matrix.is_empty() || !fits { 9 } else { need_h + 2 };
    let inner = modal_box(buf, area, need_w + 4, h, &format!("Share Wi-Fi: {ssid}"), th);
    let mut y = inner.y;
    if let Some(note) = note {
        put(buf, inner.x, y, inner.width, Line::from(s(truncate(note, inner.width as usize), th.warn)));
        y += 2;
    } else if !fits {
        put(buf, inner.x, y, inner.width, Line::from(s("Terminal too small for the QR code - enlarge the window", th.warn)));
        y += 2;
    } else {
        let x0 = inner.x + (inner.width.saturating_sub(n)) / 2;
        for (row, pair) in matrix.chunks(2).enumerate() {
            for (col, top) in pair[0].iter().enumerate() {
                let bottom = pair.get(1).map_or(false, |r| r[col]);
                let (fg, bg) = (if *top { Color::Black } else { Color::White }, if bottom { Color::Black } else { Color::White });
                buf.set_string(x0 + col as u16, y + row as u16, "▀", Style::default().fg(fg).bg(bg));
            }
        }
        y += n.div_ceil(2) + 1;
        put_center(buf, inner.x, y, inner.width, Line::from(s("Point your phone camera at the code", th.text)));
        y += 1;
    }
    let pw = if password.is_empty() {
        "(open network - no password)".to_string()
    } else if reveal {
        password.to_string()
    } else {
        "•".repeat(password.chars().count().min(24))
    };
    put_center(buf, inner.x, y, inner.width, Line::from(vec![s("password: ", th.dim), sb(truncate(&pw, 40), th.text)]));
    put_center(buf, inner.x, inner.y + inner.height - 1, inner.width, Line::from(vec![
        sb("[V]", th.good), s(" show/hide   ", th.dim), sb("[Esc]", th.good), s(" close", th.dim),
    ]));
}
