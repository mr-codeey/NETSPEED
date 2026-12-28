//! Monthly usage calendar, inspired by a traditional desktop calendar.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;

use super::*;
use crate::settings::Theme;
use crate::util::{civil_from_days, fmt_bytes, today, truncate};
use crate::App;

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June",
    "July", "August", "September", "October", "November", "December",
];

pub fn draw(buf: &mut Buffer, c: Rect, app: &App, th: &Theme) {
    if c.width < 14 || c.height < 7 { return; }

    let month_start = app.usage.calendar_month;
    let (year, month, _) = civil_from_days(month_start);
    let month_name = MONTHS[(month.saturating_sub(1) as usize).min(11)];
    let (next_year, next_month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    let month_end = crate::util::days_from_civil(next_year, next_month, 1);

    let (mrx, mtx) = app.usage.days.range(month_start..month_end)
        .fold((0u64, 0u64), |a, (_, v)| (a.0.saturating_add(v.0), a.1.saturating_add(v.1)));
    let title = format!("◀   {month_name} {year}   ▶");
    put_center(buf, c.x, c.y, c.width, Line::from(sb(title, th.text)));
    let summary = format!("MONTH TOTAL   ↓ {}     ↑ {}     TOTAL {}", fmt_bytes(mrx), fmt_bytes(mtx), fmt_bytes(mrx.saturating_add(mtx)));
    put_center(buf, c.x, c.y + 1, c.width, Line::from(s(summary, th.dim)));

    let names = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
    let cell_w = (c.width / 7).max(1);
    for (i, name) in names.iter().enumerate() {
        let x = c.x + i as u16 * cell_w;
        let w = if i == 6 { c.x + c.width - x } else { cell_w };
        put(buf, x, c.y + 3, w, Line::from(sb(*name, th.dim)));
    }

    // Sunday-first grid, always six rows so the calendar does not jump in height.
    let weekday_offset = (month_start + 4).rem_euclid(7) as i64;
    let grid_start = month_start - weekday_offset;
    let grid_top = c.y + 4;
    let footer_y = c.y + c.height.saturating_sub(1);
    let available_h = footer_y.saturating_sub(grid_top);
    let row_h = (available_h / 6).max(1);

    for slot in 0..42i64 {
        let day = grid_start + slot;
        let col = (slot % 7) as u16;
        let row = (slot / 7) as u16;
        let x = c.x + col * cell_w;
        let w = if col == 6 { c.x + c.width - x } else { cell_w };
        let y = grid_top + row * row_h;
        if y >= footer_y { continue; }
        let (dy, dm, dd) = civil_from_days(day);
        let in_month = dy == year && dm == month;
        let (rx, tx) = app.usage.days.get(&day).copied().unwrap_or((0, 0));
        let is_today = day == today();
        let date_style = if is_today {
            Style::default().fg(th.text).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else if in_month {
            Style::default().fg(th.text)
        } else {
            Style::default().fg(th.faint)
        };
        buf.set_string(x, y, format!(" {:2} ", dd), date_style);

        if row_h >= 2 && y + 1 < footer_y {
            let traffic = if rx == 0 && tx == 0 {
                "—".to_string()
            } else {
                format!("↓{} ↑{}", compact_bytes(rx), compact_bytes(tx))
            };
            let color = if !in_month { th.faint } else if rx.saturating_add(tx) > 0 { th.good } else { th.faint };
            buf.set_string(x, y + 1, truncate(&traffic, w.saturating_sub(1) as usize), Style::default().fg(color));
        }
        if row_h >= 3 && y + 2 < footer_y {
            let total = rx.saturating_add(tx);
            let label = if total > 0 { format!("{} total", compact_bytes(total)) } else { String::new() };
            buf.set_string(x, y + 2, truncate(&label, w.saturating_sub(1) as usize), Style::default().fg(if in_month { th.dim } else { th.faint }));
        }
        // Subtle vertical and horizontal separators create distinct day cells.
        if col > 0 {
            for yy in y..(y + row_h).min(footer_y) {
                buf.set_string(x, yy, "│", Style::default().fg(th.faint));
            }
        }
        if row > 0 {
            let sep_y = y;
            if sep_y < footer_y {
                buf.set_string(x, sep_y, "┼", Style::default().fg(th.faint));
                if w > 1 { buf.set_string(x + 1, sep_y, "─".repeat(w.saturating_sub(1) as usize), Style::default().fg(th.faint)); }
            }
        }
    }

    if footer_y < c.y + c.height {
        put(buf, c.x, footer_y, c.width, Line::from(vec![
            s(" [ ] ", th.down), s("previous / next month", th.dim),
            s("   [T] ", th.up), s("today", th.dim),
            s("   ·   daily download / upload", th.faint),
        ]));
    }
}

fn compact_bytes(n: u64) -> String {
    if n >= 1_000_000_000 { format!("{:.1}G", n as f64 / 1_000_000_000.0) }
    else if n >= 1_000_000 { format!("{:.0}M", n as f64 / 1_000_000.0) }
    else if n >= 1_000 { format!("{:.0}K", n as f64 / 1_000.0) }
    else { format!("{}B", n) }
}
