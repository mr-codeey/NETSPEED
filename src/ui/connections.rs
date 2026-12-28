//! Connections view: live table of open sockets with owner, host names and location.

use std::net::IpAddr;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;

use super::*;
use crate::conns::{is_local, service_name, Conn, SORT_NAMES};
use crate::settings::Theme;
use crate::util::truncate;
use crate::App;

fn fmt_addr(ip: &IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v) if v.is_unspecified() => format!("*:{port}"),
        IpAddr::V4(v) => format!("{v}:{port}"),
        IpAddr::V6(v) if v.is_unspecified() => format!("*:{port}"),
        IpAddr::V6(v) => format!("[{v}]:{port}"),
    }
}

fn state_color(c: &Conn, th: &Theme) -> Color {
    match c.state {
        "ESTABLISHED" => th.good,
        "SYN_SENT" | "SYN_RECV" => th.warn,
        "CLOSE_WAIT" | "LAST_ACK" => th.bad,
        "LISTEN" => th.text,
        _ => th.dim,
    }
}

pub fn draw(buf: &mut Buffer, c: Rect, app: &App, th: &Theme) {
    let st = &app.conns;
    let vis = st.visible();
    let n_est = st.count("ESTABLISHED");
    let n_listen = st.count("LISTEN");
    let n_wait = st.count("TIME_WAIT") + st.count("CLOSE_WAIT") + st.count("FIN_WAIT1") + st.count("FIN_WAIT2");
    put(buf, c.x, c.y, c.width, Line::from(vec![
        sb(" ● ", th.good),
        s(format!("{n_est} established"), th.text),
        s("   ◌ ", th.warn),
        s(format!("{n_listen} listening"), th.text),
        s("   ○ ", th.dim),
        s(format!("{n_wait} closing"), th.text),
    ]));
    let mut right = vec![s("filter ", th.dim), sb(st.filter.label(), th.up), s("  sort ", th.dim), sb(SORT_NAMES[st.sort as usize % 4], th.up)];
    if !st.query.is_empty() {
        right.push(s("  find ", th.dim));
        right.push(sb(st.query.clone(), th.warn));
    }
    right.push(s(" ", th.dim));
    put_right(buf, c.x, c.y, c.width, Line::from(right));

    // columns: proto state local remote [location] process
    let show_loc = app.cfg.geoip && c.width >= 100;
    let (w_proto, w_state, w_proc, w_loc) = (6usize, 12usize, 22usize, if show_loc { 24usize } else { 0 });
    let gaps = if show_loc { 6 } else { 5 };
    let rest = (c.width as usize).saturating_sub(w_proto + w_state + w_proc + w_loc + gaps);
    let w_local = rest * 2 / 5;
    let w_remote = rest - w_local;
    let mut offs = vec![1usize];
    for w in [w_proto, w_state, w_local, w_remote] {
        offs.push(offs.last().unwrap() + w + 1);
    }
    let x_loc = offs[4];
    let x_proc = if show_loc { x_loc + w_loc + 1 } else { offs[4] };
    let col = |off: usize| c.x + off as u16;
    let head = Style::default().fg(th.dim);
    for (name, off) in [("PROTO", offs[0]), ("STATE", offs[1]), ("LOCAL", offs[2]), ("REMOTE", offs[3])] {
        buf.set_string(col(off), c.y + 1, name, head);
    }
    if show_loc {
        buf.set_string(col(x_loc), c.y + 1, "LOCATION", head);
    }
    buf.set_string(col(x_proc), c.y + 1, "PROCESS", head);
    rule(buf, c.x, c.y + 2, c.width, th);

    let rows = c.height.saturating_sub(3) as usize;
    if vis.is_empty() {
        put(buf, c.x, c.y + 3, c.width, Line::from(s(" no connections match", th.dim)));
        return;
    }
    let sel = st.sel.min(vis.len() - 1);
    let top = if sel >= rows { sel + 1 - rows } else { 0 };
    for (i, conn) in vis.iter().enumerate().skip(top).take(rows) {
        let y = c.y + 3 + (i - top) as u16;
        let selected = i == sel;
        let base = if selected { Style::default().bg(th.faint) } else { Style::default() };
        if selected {
            buf.set_string(c.x, y, " ".repeat(c.width as usize), base);
        }
        register_row(app, Rect::new(c.x, y, c.width, 1), i);
        let wild = conn.state == "LISTEN" || conn.state == "UNCONN";
        let mut info = crate::lookup::Info::default();
        if !wild && !conn.remote.is_unspecified() {
            app.lookup.request(conn.remote, app.cfg.rdns, app.cfg.geoip);
            info = app.lookup.get(conn.remote);
        }
        let remote = if wild {
            "*:*".to_string()
        } else {
            let who = info.host.clone().unwrap_or_else(|| conn.remote.to_string());
            let mut r = format!("{who}:{}", conn.rport);
            if let Some(svc) = service_name(conn.rport) {
                r += &format!(" {svc}");
            }
            r
        };
        let remote_col = if wild || is_local(&conn.remote) { th.dim } else { th.text };
        let proc_txt = match &conn.process {
            Some((pid, name)) => format!("{name} ({pid})"),
            None => "-".to_string(),
        };
        buf.set_string(col(offs[0]), y, truncate(conn.proto, w_proto), base.fg(th.dim));
        buf.set_string(col(offs[1]), y, truncate(conn.state, w_state), base.fg(state_color(conn, th)));
        buf.set_string(col(offs[2]), y, truncate(&fmt_addr(&conn.local, conn.lport), w_local), base.fg(th.text));
        buf.set_string(col(offs[3]), y, truncate(&remote, w_remote), base.fg(remote_col));
        if show_loc {
            let loc = match (&info.geo, wild || is_local(&conn.remote)) {
                (Some(g), _) => format!("{} {}", g.cc, g.org),
                (None, true) => String::new(),
                (None, false) => "…".to_string(),
            };
            buf.set_string(col(x_loc), y, truncate(&loc, w_loc), base.fg(th.dim));
        }
        buf.set_string(col(x_proc), y, truncate(&proc_txt, w_proc), base.fg(if conn.process.is_some() { th.down } else { th.dim }));
    }
    if vis.len() > rows {
        put_right(buf, c.x, c.y + 2, c.width, Line::from(s(format!(" {}/{} ", sel + 1, vis.len()), th.faint)));
    }
}
