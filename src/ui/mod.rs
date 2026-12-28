//! Drawing: shared helpers, the window chrome (frame, tab bar, footer) and
//! one module per view.

use std::collections::VecDeque;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::Frame;

use crate::alerts::Level;
use crate::settings::Theme;
use crate::{App, View};

pub mod art;
pub mod compact;
pub mod connections;
pub mod dashboard;
pub mod devices;
pub mod popup;
pub mod procs;
pub mod settings;
pub mod speed;
pub mod tools;
pub mod usage;
pub mod wifi;

pub const MIN_W: u16 = 68;
pub const MIN_H: u16 = 20;

// ───────────── span helpers ─────────────

pub fn s(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::default().fg(color))
}

pub fn sb(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::default().fg(color).add_modifier(Modifier::BOLD))
}

pub fn put(buf: &mut Buffer, x: u16, y: u16, w: u16, line: Line) {
    buf.set_line(x, y, &line, w);
}

pub fn put_right(buf: &mut Buffer, x: u16, y: u16, w: u16, line: Line) {
    let off = w.saturating_sub(line.width() as u16);
    buf.set_line(x + off, y, &line, w - off);
}

pub fn put_center(buf: &mut Buffer, x: u16, y: u16, w: u16, line: Line) {
    let off = w.saturating_sub(line.width() as u16) / 2;
    buf.set_line(x + off, y, &line, w - off);
}

pub fn lerp(a: Color, b: Color, t: f64) -> Color {
    match (a, b) {
        (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) => {
            let t = t.clamp(0.0, 1.0);
            let m = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * t).round() as u8;
            Color::Rgb(m(r1, r2), m(g1, g2), m(b1, b2))
        }
        _ => b,
    }
}

pub fn bar_line(width: u16, frac: f64, on: Color, off: Color) -> Vec<Span<'static>> {
    let w = width as usize;
    let filled = (frac.clamp(0.0, 1.0) * w as f64).round() as usize;
    vec![s("█".repeat(filled), on), s("░".repeat(w - filled), off)]
}

pub fn level_color(th: &Theme, l: Level) -> Color {
    match l {
        Level::Info => th.good,
        Level::Warn => th.warn,
        Level::Bad => th.bad,
    }
}

// ───────────── frame primitives ─────────────

pub fn draw_frame(buf: &mut Buffer, a: Rect, th: &Theme) {
    let st = Style::default().fg(th.border);
    let inner = a.width as usize - 2;
    let last = a.y + a.height - 1;
    buf.set_string(a.x, a.y, format!("╔{}╗", "═".repeat(inner)), st);
    buf.set_string(a.x, last, format!("╚{}╝", "═".repeat(inner)), st);
    for y in a.y + 1..last {
        buf.set_string(a.x, y, "║", st);
        buf.set_string(a.x + a.width - 1, y, "║", st);
    }
}

/// Divider joined to the frame; `tee` adds a ╦ / ╩ junction at column x.
pub fn hsep(buf: &mut Buffer, frame: Rect, y: u16, th: &Theme, tee: Option<(u16, &str)>) {
    let st = Style::default().fg(th.border);
    buf.set_string(frame.x, y, format!("╠{}╣", "═".repeat(frame.width as usize - 2)), st);
    if let Some((x, ch)) = tee {
        buf.set_string(x, y, ch, st);
    }
}

pub fn vline(buf: &mut Buffer, x: u16, y: u16, h: u16, th: &Theme) {
    for r in 0..h {
        buf.set_string(x, y + r, "║", Style::default().fg(th.border));
    }
}

/// Thin light divider inside a panel.
pub fn rule(buf: &mut Buffer, x: u16, y: u16, w: u16, th: &Theme) {
    buf.set_string(x, y, "─".repeat(w as usize), Style::default().fg(th.faint));
}

// ───────────── graphs ─────────────

const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const BRAILLE_BITS: [[u32; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];

/// Filled area chart, newest sample on the right. `braille` selects the
/// smooth dot style (2x4 dots per cell) instead of eighth-blocks.
#[allow(clippy::too_many_arguments)]
pub fn draw_series(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    data: &VecDeque<f64>,
    scale: f64,
    bright: Color,
    dark: Color,
    faint: Color,
    braille: bool,
) {
    if w == 0 || h == 0 {
        return;
    }
    if braille {
        draw_braille(buf, x, y, w, h, data, scale, bright, dark, faint)
    } else {
        draw_blocks(buf, x, y, w, h, data, scale, bright, dark, faint)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_blocks(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    data: &VecDeque<f64>,
    scale: f64,
    bright: Color,
    dark: Color,
    faint: Color,
) {
    let n = data.len() as isize;
    for c in 0..w {
        let idx = n - w as isize + c as isize;
        let v = if idx >= 0 { data[idx as usize] } else { 0.0 };
        let mut eighths = ((v / scale).clamp(0.0, 1.0) * (h as f64 * 8.0)).round() as usize;
        if v > 0.0 && eighths == 0 {
            eighths = 1;
        }
        for r in 0..h as usize {
            let cell = eighths.saturating_sub(r * 8).min(8);
            let row_y = y + (h as usize - 1 - r) as u16;
            if cell == 0 {
                if r == 0 {
                    buf.set_string(x + c, row_y, "▁", Style::default().fg(faint));
                }
                continue;
            }
            let t = r as f64 / (h as usize).saturating_sub(1).max(1) as f64;
            buf.set_string(x + c, row_y, BLOCKS[cell].to_string(), Style::default().fg(lerp(dark, bright, t)));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_braille(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    data: &VecDeque<f64>,
    scale: f64,
    bright: Color,
    dark: Color,
    faint: Color,
) {
    let pw = w as usize * 2;
    let ph = h as usize * 4;
    let n = data.len();
    let get = |i: isize| -> f64 {
        if n == 0 || i < 0 {
            0.0
        } else {
            data[(i as usize).min(n - 1)]
        }
    };
    let heights: Vec<usize> = (0..pw)
        .map(|px| {
            let idx = n as isize - pw as isize + px as isize;
            let v = (get(idx - 1) + get(idx) * 2.0 + get(idx + 1)) / 4.0;
            let p = ((v / scale).clamp(0.0, 1.0) * ph as f64).round() as usize;
            if v > 0.0 && p == 0 {
                1
            } else {
                p
            }
        })
        .collect();
    for cx in 0..w as usize {
        for r in 0..h as usize {
            let mut bits = 0u32;
            for sc in 0..2 {
                let p = heights[cx * 2 + sc];
                for dr in 0..4 {
                    if r * 4 + dr < p {
                        bits |= BRAILLE_BITS[sc][3 - dr];
                    }
                }
            }
            let row_y = y + (h as usize - 1 - r) as u16;
            if bits == 0 {
                if r == 0 {
                    buf.set_string(x + cx as u16, row_y, "⣀", Style::default().fg(faint));
                }
                continue;
            }
            let t = r as f64 / (h as usize).saturating_sub(1).max(1) as f64;
            let ch = char::from_u32(0x2800 + bits).unwrap_or(' ');
            buf.set_string(x + cx as u16, row_y, ch.to_string(), Style::default().fg(lerp(dark, bright, t)));
        }
    }
}

// ───────────── small helpers ─────────────

/// Last `n` samples as a one-row sparkline, scaled to their own maximum.
pub fn spark(data: &VecDeque<f64>, n: usize) -> String {
    let skip = data.len().saturating_sub(n);
    let vals: Vec<f64> = data.iter().skip(skip).copied().collect();
    let max = vals.iter().cloned().fold(0.0, f64::max).max(1.0);
    let mut out: String = " ".repeat(n.saturating_sub(vals.len()));
    for v in vals {
        let i = ((v / max) * 8.0).round().clamp(0.0, 8.0) as usize;
        out.push(if v > 0.0 && i == 0 { BLOCKS[1] } else { BLOCKS[i] });
    }
    out
}

/// Moving chevrons: density follows the rate, direction follows the traffic.
pub fn flow_line(width: usize, frac: f64, tick: u64, leftward: bool) -> String {
    if width == 0 {
        return String::new();
    }
    let period = if frac <= 0.01 { 0 } else { (9.0 - frac.clamp(0.0, 1.0) * 7.0).round() as usize };
    let off = (tick / 2) as usize;
    (0..width)
        .map(|i| {
            if period == 0 {
                '·'
            } else {
                let pos = if leftward { (i + off) % period } else { (width - 1 - i + off) % period };
                if pos == 0 {
                    if leftward {
                        '‹'
                    } else {
                        '›'
                    }
                } else {
                    ' '
                }
            }
        })
        .collect()
}

/// Draw a centred, cleared box with a titled border and return its inner area.
pub fn modal_box(buf: &mut Buffer, area: Rect, w: u16, h: u16, title: &str, th: &Theme) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    for y in r.y..r.y + r.height {
        buf.set_string(r.x, y, " ".repeat(r.width as usize), Style::default());
    }
    let st = Style::default().fg(th.warn);
    let inner = r.width as usize - 2;
    let title = format!(" {title} ");
    let t = crate::util::truncate(&title, inner.saturating_sub(2));
    let fill = inner.saturating_sub(t.chars().count());
    buf.set_string(r.x, r.y, format!("╔{}{}╗", t, "═".repeat(fill)), st);
    buf.set_string(r.x, r.y + r.height - 1, format!("╚{}╝", "═".repeat(inner)), st);
    for y in r.y + 1..r.y + r.height - 1 {
        buf.set_string(r.x, y, "║", st);
        buf.set_string(r.x + r.width - 1, y, "║", st);
    }
    Rect::new(r.x + 2, r.y + 1, r.width.saturating_sub(4), r.height.saturating_sub(2))
}

pub fn register_row(app: &App, r: Rect, idx: usize) {
    app.hits.borrow_mut().rows.push((r, idx));
}

// ───────────── entry point and chrome ─────────────

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    render(f.buffer_mut(), area, app);
}

pub fn render(buf: &mut Buffer, area: Rect, app: &App) {
    let th = app.cfg.theme();
    {
        let mut h = app.hits.borrow_mut();
        h.tabs.clear();
        h.rows.clear();
        h.menu.clear();
    }
    let compact = match app.cfg.layout {
        1 => true,
        2 => false,
        _ => area.width < MIN_W || area.height < MIN_H,
    };
    if compact {
        compact::draw(buf, area, app, &th);
        return;
    }
    let Some((frame, c)) = chrome(buf, area, app, &th) else { return };
    match app.view {
        View::Dashboard => dashboard::draw(buf, frame, c, app, &th),
        View::SpeedTest => speed::draw(buf, c, app, &th),
        View::Connections => connections::draw(buf, c, app, &th),
        View::Processes => procs::draw(buf, c, app, &th),
        View::Devices => devices::draw(buf, frame, c, app, &th),
        View::Wifi => wifi::draw(buf, frame, c, app, &th),
        View::Tools => tools::draw(buf, frame, c, app, &th),
        View::Usage => usage::draw(buf, c, app, &th),
        View::Settings => settings::draw(buf, frame, c, app, &th),
    }
    popup::draw(buf, area, app, &th);
}

fn hints(app: &App) -> Vec<(String, String)> {
    let h = |k: &str, d: &str| (k.to_string(), d.to_string());
    let mut v = match app.view {
        View::Dashboard => vec![
            h("P", if app.mon.paused { "resume" } else { "pause" }),
            h("R", "reset"),
            h("I", "iface"),
            h("U", if app.cfg.as_bytes { "bits" } else { "bytes" }),
            h("G", "graph"),
            h("L", "layout"),
        ],
        View::SpeedTest => vec![h("T", "run"), h("X", "cancel"), h("V", "gauge")],
        View::Connections => vec![h("↵", "details"), h("/", "search"), h("O", "sort"), h("F", "filter"), h("Y", "copy")],
        View::Processes => vec![h("/", "search"), h("O", "sort"), h("R", "reset")],
        View::Devices => vec![h("S", "scan"), h("n/N", "name/note"), h("P", "ports"), h("/", "search"), h("O", "sort")],
        View::Wifi => vec![h("R", "rescan"), h("D", "deep"), h("E", "events"), h("P", "QR"), h("M", "meter"), h("/", "find")],
        View::Tools => vec![h("↵", "run"), h("X", "cancel"), h("E", "edit"), h("M", "mode"), h("B", "reboot")],
        View::Usage => vec![],
        View::Settings => vec![h("↑↓", "select"), h("←→", "change")],
    };
    v.push(h("TAB", "next"));
    v.push(h("Q", "quit"));
    v
}

fn tab_labels(iw: usize, active: View) -> Vec<String> {
    let make = |f: &dyn Fn(usize, View) -> String| -> Vec<String> { View::ALL.iter().enumerate().map(|(i, v)| f(i, *v)).collect() };
    let width = |v: &Vec<String>| v.iter().map(|s| s.chars().count()).sum::<usize>();
    let full = make(&|i, v| format!(" {} {} ", i + 1, v.title()));
    if width(&full) <= iw {
        return full;
    }
    let short = make(&|i, v| format!(" {} {} ", i + 1, v.short()));
    if width(&short) <= iw {
        return short;
    }
    make(&|i, v| if v == active { format!(" {} {} ", i + 1, v.short()) } else { format!(" {} ", i + 1) })
}

fn chrome(buf: &mut Buffer, area: Rect, app: &App, th: &Theme) -> Option<(Rect, Rect)> {
    if area.width < 40 || area.height < 12 {
        let msg = format!("Terminal too small - need at least {MIN_W}x{MIN_H} (press L for the compact layout)");
        put(buf, area.x, area.y, area.width, Line::from(s(msg, th.bad)));
        return None;
    }
    let fw = area.width.min(200);
    let frame = Rect::new(area.x + (area.width - fw) / 2, area.y, fw, area.height);
    draw_frame(buf, frame, th);
    let ix = frame.x + 1;
    let iw = frame.width - 2;

    // tab bar, with a live sparkline on the right when there is room
    let spark_w = 21usize;
    let labels0 = tab_labels(iw as usize, app.view);
    let tabs_w: usize = labels0.iter().map(|l| l.chars().count()).sum();
    let show_spark = iw as usize >= tabs_w + spark_w + 1;
    let mut tabs = Vec::new();
    let mut x = ix;
    for (label, v) in labels0.iter().zip(View::ALL) {
        let w = label.chars().count() as u16;
        app.hits.borrow_mut().tabs.push((Rect::new(x, frame.y + 1, w, 1), v));
        x += w;
        if v == app.view {
            tabs.push(Span::styled(label.clone(), Style::default().fg(Color::Black).bg(th.down).add_modifier(Modifier::BOLD)));
        } else {
            tabs.push(s(label.clone(), th.dim));
        }
    }
    put(buf, ix, frame.y + 1, iw, Line::from(tabs));
    if show_spark {
        let line = Line::from(vec![
            s("▼", th.down),
            s(spark(&app.mon.rx, 8), th.down),
            s(" ▲", th.up),
            s(spark(&app.mon.tx, 8), th.up),
            s(" ", th.dim),
        ]);
        put_right(buf, ix, frame.y + 1, iw, line);
    }
    hsep(buf, frame, frame.y + 2, th, None);

    // footer: key hints, or a flashing alert toast
    let fy = frame.y + frame.height - 3;
    hsep(buf, frame, fy, th, None);
    let line = if let Some((msg, level)) = app.alerts.active_toast() {
        let col = level_color(th, level);
        let icon = if level == Level::Info { "✔" } else { "⚠" };
        let on = level == Level::Info || (app.tick / 4) % 2 == 0;
        let st = if on {
            Style::default().fg(Color::Black).bg(col).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(col).add_modifier(Modifier::BOLD)
        };
        Line::from(Span::styled(format!(" {icon} {msg} "), st))
    } else {
        let mut spans = Vec::new();
        for (k, d) in hints(app) {
            spans.push(sb(format!(" [{k}]"), th.good));
            spans.push(s(format!(" {d} "), th.dim));
        }
        Line::from(spans)
    };
    put(buf, ix, fy + 1, iw, line);

    Some((frame, Rect::new(ix, frame.y + 3, iw, frame.height - 6)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braille_graph_fills_from_the_bottom() {
        let area = Rect::new(0, 0, 4, 2);
        let mut buf = Buffer::empty(area);
        let data: VecDeque<f64> = (0..8).map(|_| 1.0).collect();
        draw_series(&mut buf, 0, 0, 4, 2, &data, 1.0, Color::White, Color::Gray, Color::DarkGray, true);
        // (the leftmost column fades because it is smoothed against "no data")
        assert_eq!(buf[(1, 1)].symbol(), "⣿");
        assert_eq!(buf[(1, 0)].symbol(), "⣿");
    }

    #[test]
    fn block_graph_scales() {
        let area = Rect::new(0, 0, 2, 1);
        let mut buf = Buffer::empty(area);
        let data: VecDeque<f64> = [0.5, 1.0].into_iter().collect();
        draw_series(&mut buf, 0, 0, 2, 1, &data, 1.0, Color::White, Color::Gray, Color::DarkGray, false);
        assert_eq!(buf[(0, 0)].symbol(), "▄");
        assert_eq!(buf[(1, 0)].symbol(), "█");
    }
}
