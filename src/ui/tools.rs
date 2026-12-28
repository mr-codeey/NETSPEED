//! Tools view: a menu of diagnostics on the left, the selected tool on the right.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::*;
use crate::ports::{risk, service, Risk};
use crate::settings::Theme;
use crate::tools::audit::{audit, Scope};
use crate::tools::bloat::{grade, BloatPhase};
use crate::tools::Tool;
use crate::util::{fmt_bytes, fmt_date, fmt_hms, truncate};
use crate::App;

fn latency_color(ms: f64, th: &Theme) -> Color {
    if ms < 30.0 {
        th.good
    } else if ms < 100.0 {
        th.warn
    } else {
        th.bad
    }
}

fn risk_color(r: Risk, th: &Theme) -> Color {
    match r {
        Risk::High => th.bad,
        Risk::Medium => th.warn,
        Risk::Info => th.dim,
    }
}

fn kv(buf: &mut Buffer, x: u16, y: u16, w: u16, key: &str, mut value: Vec<Span<'static>>, th: &Theme) {
    let mut spans = vec![s(format!(" {key:<14}"), th.dim)];
    spans.append(&mut value);
    put(buf, x, y, w, Line::from(spans));
}

pub fn draw(buf: &mut Buffer, frame: Rect, c: Rect, app: &App, th: &Theme) {
    let menu_w: u16 = if c.width >= 84 { 26 } else { 22 };
    hsep(buf, frame, c.y - 1, th, Some((c.x + menu_w, "╦")));
    hsep(buf, frame, c.y + c.height, th, Some((c.x + menu_w, "╩")));
    vline(buf, c.x + menu_w, c.y, c.height, th);

    let t = &app.tools;
    let spin = "●";
    for (i, tool) in Tool::ALL.iter().enumerate() {
        let y = c.y + 1 + i as u16 * 2;
        if y >= c.y + c.height {
            break;
        }
        let sel = i == t.sel;
        let base = if sel { Style::default().bg(th.faint) } else { Style::default() };
        buf.set_string(c.x, y, " ".repeat(menu_w as usize), base);
        buf.set_string(c.x + 1, y, if sel { "▸" } else { " " }, base.fg(th.up));
        buf.set_string(c.x + 3, y, truncate(tool.title(), menu_w as usize - 6), base.fg(if sel { th.text } else { th.dim }));
        if t.running(*tool) {
            buf.set_string(c.x + menu_w - 2, y, spin, base.fg(th.warn));
        }
        app.hits.borrow_mut().menu.push((Rect::new(c.x, y, menu_w, 1), i));
    }

    let x = c.x + menu_w + 2;
    let w = c.width.saturating_sub(menu_w + 3);
    let h = c.height;
    let running = t.running(t.tool());
    put(buf, x, c.y, w, Line::from(vec![sb(format!("◆ {}", t.tool().title().to_uppercase()), th.down), if running { sb(format!("  {spin} running…"), th.warn) } else { s("", th.dim) }]));
    rule(buf, x, c.y + 1, w, th);
    let (bx, by, bw, bh) = (x, c.y + 2, w, h.saturating_sub(2));
    match t.tool() {
        Tool::PublicIp => public_ip(buf, bx, by, bw, bh, app, th),
        Tool::DnsLeak => dns_leak(buf, bx, by, bw, bh, app, th),
        Tool::DnsBench => dns_bench(buf, bx, by, bw, bh, app, th),
        Tool::Trace => trace(buf, bx, by, bw, bh, app, th),
        Tool::Ports => ports(buf, bx, by, bw, bh, app, th),
        Tool::Bloat => bloat(buf, bx, by, bw, bh, app, th),
        Tool::Audit => security(buf, bx, by, bw, bh, app, th),
        Tool::Router => router(buf, bx, by, bw, bh, app, th),
    }
}

fn hint(buf: &mut Buffer, x: u16, y: u16, w: u16, text: &str, th: &Theme) {
    put(buf, x, y, w, Line::from(s(text.to_string(), th.dim)));
}

fn public_ip(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let t = &app.tools;
    let Some(p) = &t.public else {
        hint(buf, x, y, w, if t.public_running { " asking Cloudflare…" } else { " Press Enter to check your public address (asks Cloudflare)." }, th);
        return;
    };
    let mut r = y;
    let next = |r: &mut u16| {
        let v = *r;
        *r += 1;
        v
    };
    let v4 = p.v4.as_ref().map(|v| v.ip.clone()).or_else(|| p.meta.as_ref().map(|m| m.ip.clone())).filter(|s| !s.is_empty());
    let mut spans = vec![match &v4 {
        Some(ip) => sb(ip.clone(), th.down),
        None => s("not available", th.bad),
    }];
    if let Some(v) = &p.v4 {
        spans.push(s(format!("   {} · edge {}", v.loc, v.colo), th.dim));
        if v.warp {
            spans.push(sb("   WARP on", th.warn));
        }
    }
    kv(buf, x, next(&mut r), w, "IPv4", spans, th);
    let v6 = match &p.v6 {
        Some(v) => vec![sb(v.ip.clone(), th.down)],
        None => vec![s("none - your connection has no working IPv6", th.warn)],
    };
    kv(buf, x, next(&mut r), w, "IPv6", v6, th);
    let reach = match p.v6_reachable {
        Some(true) => sb("reachable", th.good),
        Some(false) => sb("not reachable", th.bad),
        None => s("?", th.dim),
    };
    kv(buf, x, next(&mut r), w, "IPv6 route", vec![reach], th);
    if p.local_v6.is_empty() {
        kv(buf, x, next(&mut r), w, "Local IPv6", vec![s("no global address configured", th.dim)], th);
    } else {
        for (i, a) in p.local_v6.iter().take(3).enumerate() {
            kv(buf, x, next(&mut r), w, if i == 0 { "Local IPv6" } else { "" }, vec![s(a.clone(), th.text)], th);
        }
    }
    if let Some(m) = &p.meta {
        kv(buf, x, next(&mut r), w, "ISP", vec![sb(m.org.clone(), th.text), s(format!("   AS{}", m.asn), th.dim)], th);
        let loc = [m.city.as_str(), m.region.as_str(), m.country.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(", ");
        kv(buf, x, next(&mut r), w, "Location", vec![s(loc, th.text)], th);
    }
    let vpn = if p.vpn_ifaces.is_empty() { s("none detected", th.dim) } else { sb(p.vpn_ifaces.join(", "), th.warn) };
    kv(buf, x, next(&mut r), w, "VPN interface", vec![vpn], th);
    if r + 1 < y + h {
        let tip = if p.v6.is_none() && !p.local_v6.is_empty() { " Tip: IPv6 is configured but not routed - ask your ISP or check the router." } else { "" };
        put(buf, x, r + 1, w, Line::from(s(tip, th.warn)));
    }
}

fn dns_leak(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let t = &app.tools;
    let Some(l) = &t.leak else {
        hint(buf, x, y, w, if t.leak_running { " asking each resolver who it really is…" } else { " Press Enter. Asks whoami.akamai.net through each of your resolvers (owners come from ipwho.is)." }, th);
        return;
    };
    put(buf, x, y, w, Line::from(vec![sb(if l.bad { " ⚠ " } else { " ✔ " }, if l.bad { th.bad } else { th.good }), s(l.verdict.clone(), if l.bad { th.bad } else { th.text })]));
    put(buf, x, y + 2, w, Line::from(s(" RESOLVER             LEAVES THE INTERNET AS    OWNER", th.dim)));
    for (i, r) in l.rows.iter().enumerate() {
        let yy = y + 3 + i as u16;
        if yy >= y + h {
            break;
        }
        let egress = r.egress.map(|e| e.to_string()).unwrap_or_else(|| "no answer".into());
        let owner = r.geo.as_ref().map(|g| format!("{} {}", g.cc, g.org)).or_else(|| r.host.clone()).unwrap_or_default();
        put(buf, x, yy, w, Line::from(vec![
            s(format!(" {:<20}", truncate(&r.resolver.to_string(), 20)), th.text),
            s(format!("{:<22}", truncate(&egress, 22)), if r.egress.is_some() { th.down } else { th.bad }),
            s(truncate(&owner, (w as usize).saturating_sub(46)), th.dim),
        ]));
    }
}

fn dns_bench(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let t = &app.tools;
    if t.dns_rows.is_empty() {
        hint(buf, x, y, w, if t.dns_pending > 0 { " testing resolvers…" } else { " Press Enter. Times 16 lookups per resolver (first pass and repeat)." }, th);
        return;
    }
    put(buf, x, y, w, Line::from(s(" RESOLVER                   FIRST    REPEAT   OK    SPEED", th.dim)));
    let max = t.dns_rows.iter().filter_map(|r| r.repeat_ms).fold(10.0, f64::max).min(300.0);
    let best_idx = t.dns_rows.iter().position(|r| r.repeat_ms.is_some());
    for (i, r) in t.dns_rows.iter().enumerate() {
        let yy = y + 1 + i as u16;
        if yy >= y + h {
            break;
        }
        let fmt = |v: Option<f64>| v.map(|m| format!("{m:>5.0} ms")).unwrap_or_else(|| "   fail".into());
        let col = r.repeat_ms.map(|m| latency_color(m, th)).unwrap_or(th.bad);
        let is_best = Some(i) == best_idx;
        let mark = if is_best { "★" } else if r.system { "●" } else { " " };
        let mut spans = vec![
            sb(format!(" {mark} "), if is_best { th.warn } else { th.dim }),
            s(format!("{:<24}", truncate(&format!("{} {}", r.name, if r.name.starts_with("system") { String::new() } else { r.ip.to_string() }), 24)), th.text),
            s(format!("{:>9}", fmt(r.first_ms)), th.dim),
            s(format!("{:>9}", fmt(r.repeat_ms)), col),
            s(format!("  {}/{}  ", r.ok, r.total), if r.ok == r.total { th.good } else { th.bad }),
        ];
        let bw = (w as usize).saturating_sub(60).clamp(0, 24) as u16;
        if let Some(ms) = r.repeat_ms {
            spans.extend(bar_line(bw, (ms / max).min(1.0), col, th.faint));
        }
        put(buf, x, yy, w, Line::from(spans));
    }
    let foot = y + h - 1;
    put(buf, x, foot, w, Line::from(s(" ★ fastest   ● configured on this machine", th.faint)));
}

fn trace(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let t = &app.tools;
    put(buf, x, y, w, Line::from(vec![s(" target ", th.dim), sb(t.trace_target.clone(), th.up), s("   [E] change target", th.faint)]));
    if let Some(n) = &t.trace_note {
        put(buf, x, y + 1, w, Line::from(s(format!(" {n}"), th.bad)));
    }
    if t.hops.is_empty() {
        if !t.trace_running && t.trace_note.is_none() {
            hint(buf, x, y + 1, w, " Press Enter to trace the route (uses tracepath or traceroute).", th);
        }
        return;
    }
    put(buf, x, y + 2, w, Line::from(s(" HOP  ADDRESS                  HOST                  AVG       LOSS  LATENCY", th.dim)));
    let max = t.hops.iter().filter_map(|h| h.avg()).fold(20.0, f64::max).min(400.0);
    for (i, hop) in t.hops.iter().enumerate() {
        let yy = y + 3 + i as u16;
        if yy >= y + h {
            break;
        }
        let host = hop.addr.as_ref().and_then(|a| a.parse().ok()).map(|ip| {
            app.lookup.request(ip, app.cfg.rdns, false);
            app.lookup.get(ip).host.unwrap_or_default()
        }).unwrap_or_default();
        let total = hop.rtts.len() as u32 + hop.timeouts;
        let loss = if total > 0 { hop.timeouts as f64 * 100.0 / total as f64 } else { 0.0 };
        let (avg_txt, col) = match hop.avg() {
            Some(a) => (format!("{a:>6.1} ms"), latency_color(a, th)),
            None => ("     * * *".to_string(), th.dim),
        };
        let mut spans = vec![
            s(format!(" {:>3}  ", hop.n), th.dim),
            s(format!("{:<24}", truncate(hop.addr.as_deref().unwrap_or("no reply"), 24)), if hop.addr.is_some() { th.text } else { th.dim }),
            s(format!("{:<22}", truncate(&host, 21)), th.dim),
            s(avg_txt, col),
            s(format!("  {:>3.0}%  ", loss), if loss > 0.0 { th.bad } else { th.good }),
        ];
        let bw = (w as usize).saturating_sub(76).clamp(0, 30) as u16;
        if let Some(a) = hop.avg() {
            spans.extend(bar_line(bw, a / max, col, th.faint));
        }
        put(buf, x, yy, w, Line::from(spans));
    }
}

fn ports(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let t = &app.tools;
    let target = t.port_shown_target.map(|i| i.to_string()).filter(|_| t.port_running || !t.open_ports.is_empty() || t.port_progress.1 > 0).unwrap_or_else(|| if t.port_target.is_empty() { "your router".to_string() } else { t.port_target.clone() });
    put(buf, x, y, w, Line::from(vec![s(" target ", th.dim), sb(target, th.up), s(format!("   ports: {}", t.port_mode.label()), th.dim), s("   [E] target  [M] ports", th.faint)]));
    if let Some(n) = &t.port_note {
        put(buf, x, y + 1, w, Line::from(s(format!(" {n}"), th.bad)));
    }
    let (done, total) = t.port_progress;
    if total > 0 {
        let mut spans = vec![s(" ", th.dim)];
        spans.extend(bar_line(30.min(w.saturating_sub(24)), done as f64 / total as f64, th.up, th.faint));
        spans.push(s(format!("  {done}/{total}  {} open", t.open_ports.len()), th.text));
        put(buf, x, y + 2, w, Line::from(spans));
    } else if t.port_note.is_none() {
        hint(buf, x, y + 1, w, " Press Enter to scan. Only devices on your own network can be scanned.", th);
    }
    if !t.open_ports.is_empty() {
        put(buf, x, y + 4, w, Line::from(s(" PORT   SERVICE        RISK     DETAIL", th.dim)));
    }
    for (i, (port, banner)) in t.open_ports.iter().enumerate() {
        let yy = y + 5 + i as u16;
        if yy >= y + h {
            break;
        }
        let (r, note) = risk(*port);
        let rl = match r {
            Risk::High => "HIGH",
            Risk::Medium => "medium",
            Risk::Info => "low",
        };
        let detail = banner.clone().unwrap_or_else(|| note.to_string());
        put(buf, x, yy, w, Line::from(vec![
            sb(format!(" {port:<6}"), th.text),
            s(format!("{:<15}", service(*port).unwrap_or("?")), th.dim),
            sb(format!("{rl:<9}"), risk_color(r, th)),
            s(truncate(&detail, (w as usize).saturating_sub(34)), th.dim),
        ]));
    }
}

fn bloat(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let b = &app.tools.bloat;
    if b.phase.is_none() && b.error.is_none() {
        hint(buf, x, y, w, " Press Enter. Fills your line with downloads/uploads and watches how much latency rises (~25 s).", th);
        return;
    }
    let phase_txt = match b.phase {
        Some(BloatPhase::Idle) => "measuring idle latency…",
        Some(BloatPhase::Download) => "latency under DOWNLOAD load…",
        Some(BloatPhase::Upload) => "latency under UPLOAD load…",
        Some(BloatPhase::Done) => "done",
        None => "",
    };
    let mut spans = vec![s(format!(" {phase_txt} "), th.warn)];
    spans.extend(bar_line(20.min(w.saturating_sub(40)), b.progress, th.warn, th.faint));
    put(buf, x, y, w, Line::from(spans));
    if let Some(e) = &b.error {
        put(buf, x, y + 1, w, Line::from(s(format!(" {e}"), th.bad)));
    }
    if let Some((idle, down, up, dp95, up95)) = b.summary {
        let inc_d = down - idle;
        let inc_u = up - idle;
        let worst = inc_d.max(inc_u);
        let g = grade(worst);
        let gc = if g.starts_with('A') { th.good } else if g == "B" || g == "C" { th.warn } else { th.bad };
        put(buf, x, y + 2, w, Line::from(vec![s(" GRADE ", th.dim), sb(format!(" {g} "), gc), s(format!("   latency rises {worst:.0} ms under load"), th.text)]));
        let row = |buf: &mut Buffer, yy: u16, label: &str, v: f64, p95: Option<f64>, inc: Option<f64>| {
            let mut sp = vec![s(format!(" {label:<18}"), th.dim), sb(format!("{v:>6.0} ms"), latency_color(v, th))];
            if let Some(p) = p95 {
                sp.push(s(format!("   worst 5%: {p:.0} ms"), th.dim));
            }
            if let Some(i) = inc {
                sp.push(sb(format!("   +{i:.0} ms  {}", grade(i)), latency_color(i, th)));
            }
            put(buf, x, yy, w, Line::from(sp));
        };
        row(buf, y + 4, "idle", idle, None, None);
        row(buf, y + 5, "while downloading", down, Some(dp95), Some(inc_d));
        row(buf, y + 6, "while uploading", up, Some(up95), Some(inc_u));
        let advice = if worst >= 60.0 { " Tip: turn on SQM / fq_codel / CAKE on your router to tame bufferbloat." } else { " Your connection keeps latency low under load." };
        put(buf, x, y + 8, w, Line::from(s(advice, th.dim)));
    }
    // latency curve over the whole test
    let data: std::collections::VecDeque<f64> = b.samples.iter().map(|(_, ms)| if ms.is_finite() { *ms } else { 0.0 }).collect();
    let gy = y + 10;
    if h > 13 && !data.is_empty() {
        let gh = (h - 11).min(8);
        let scale = (data.iter().cloned().fold(0.0, f64::max) * 1.1).max(50.0);
        put(buf, x, gy - 1, w, Line::from(s(" latency over time (idle | download | upload)", th.faint)));
        draw_series(buf, x + 1, gy, w.saturating_sub(2).min(100), gh, &data, scale, th.warn, th.faint, th.faint, app.cfg.braille);
    }
}

fn security(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let a = audit(&app.conns.all);
    if app.conns.all.is_empty() {
        hint(buf, x, y, w, " reading sockets…", th);
        return;
    }
    let score = a.score();
    let col = if score >= 90 { th.good } else if score >= 60 { th.warn } else { th.bad };
    put(buf, x, y, w, Line::from(vec![
        s(" SCORE ", th.dim),
        sb(format!("{score}/100"), col),
        s(format!("   {} exposed: ", a.findings.len()), th.text),
        sb(format!("{} high", a.count(Risk::High)), if a.count(Risk::High) > 0 { th.bad } else { th.good }),
        s(", ", th.dim),
        sb(format!("{} medium", a.count(Risk::Medium)), if a.count(Risk::Medium) > 0 { th.warn } else { th.good }),
        s(format!("  ·  {} local-only", a.local_only), th.dim),
    ]));
    put(buf, x, y + 2, w, Line::from(s(" RISK    PROTO PORT   SERVICE      BIND          PROCESS      WHY", th.dim)));
    for (i, f) in a.findings.iter().enumerate() {
        let yy = y + 3 + i as u16;
        if yy >= y + h {
            break;
        }
        let rl = match f.risk {
            Risk::High => "HIGH",
            Risk::Medium => "medium",
            Risk::Info => "low",
        };
        put(buf, x, yy, w, Line::from(vec![
            sb(format!(" {rl:<8}"), risk_color(f.risk, th)),
            s(format!("{:<6}", f.proto), th.dim),
            sb(format!("{:<7}", f.port), th.text),
            s(format!("{:<13}", f.service.unwrap_or("-")), th.dim),
            s(format!("{:<14}", truncate(&if f.scope == Scope::AllInterfaces { "* (all)".to_string() } else { f.bind.clone() }, 13)), th.dim),
            s(format!("{:<13}", truncate(f.process.as_deref().unwrap_or("-"), 12)), th.text),
            s(truncate(f.note, (w as usize).saturating_sub(62)), th.dim),
        ]));
    }
    if a.findings.is_empty() {
        put(buf, x, y + 3, w, Line::from(sb(" ✔ nothing is listening for outside connections", th.good)));
    }
}

fn router(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, app: &App, th: &Theme) {
    let t = &app.tools;
    let Some(r) = &t.router else {
        hint(buf, x, y, w, if t.router_running { " looking for your router…" } else { " Press Enter. Asks your router over UPnP (works only if UPnP is switched on)." }, th);
        return;
    };
    if let Some(n) = &r.note {
        put(buf, x, y, w, Line::from(s(format!(" {n}"), th.warn)));
    }
    let mut yy = y + 1;
    let mut line = |buf: &mut Buffer, k: &str, v: Vec<Span<'static>>| {
        kv(buf, x, yy, w, k, v, th);
        yy += 1;
    };
    if !r.friendly.is_empty() {
        line(buf, "Router", vec![sb(r.friendly.clone(), th.text), s(format!("   {} {}", r.manufacturer, r.model), th.dim)]);
    }
    if let Some(ip) = &r.ext_ip {
        line(buf, "WAN address", vec![sb(ip.clone(), th.down)]);
    }
    if let Some(st) = &r.status {
        let ok = st == "Connected";
        line(buf, "Status", vec![sb(st.clone(), if ok { th.good } else { th.bad }), s(r.uptime.map(|u| format!("   up {}d {}h {}m", u / 86400, (u / 3600) % 24, (u / 60) % 60)).unwrap_or_default(), th.dim)]);
    }
    if let (Some(d), Some(u)) = (r.rate_down, r.rate_up) {
        line(buf, "Line rate", vec![s(format!("▼ {:.0} Mbps  ▲ {:.0} Mbps", d as f64 / 1e6, u as f64 / 1e6), th.text)]);
    }
    if let (Some(rx), Some(tx)) = (r.bytes_rx, r.bytes_tx) {
        line(buf, "WAN traffic", vec![s(format!("▼ {}  ▲ {}  (since router boot)", fmt_bytes(rx), fmt_bytes(tx)), th.text)]);
    }
    yy += 1;
    put(buf, x, yy, w, Line::from(vec![sb(format!(" PORT FORWARDS ({})", r.mappings.len()), th.down), s("  open doors from the internet into your network", th.dim)]));
    yy += 1;
    for m in r.mappings.iter() {
        if yy >= y + h.saturating_sub(2) {
            break;
        }
        put(buf, x, yy, w, Line::from(vec![
            sb(format!(" {:<6}", m.ext_port), th.warn),
            s(format!("{:<5}", m.proto), th.dim),
            s(format!("→ {}:{}", m.internal, m.int_port), th.text),
            s(format!("   {}", m.desc), th.dim),
            s(if m.enabled { "" } else { "  (disabled)" }, th.faint),
        ]));
        yy += 1;
    }
    if r.mappings.is_empty() {
        put(buf, x, yy, w, Line::from(s(" none", th.dim)));
    }
    let foot = y + h - 1;
    let note = t.reboot_note.clone().unwrap_or_else(|| if r.reboot.is_some() { " [B] reboot router (asks for confirmation)".into() } else { String::new() });
    put(buf, x, foot, w, Line::from(s(note, th.warn)));
    let _ = (fmt_date, fmt_hms);
}
