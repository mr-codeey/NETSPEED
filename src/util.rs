//! Small helpers: number formatting, dates (no chrono needed), paths, commands.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Format a rate given in bytes per second.
pub fn fmt_rate(bytes_per_s: f64, as_bytes: bool) -> String {
    if as_bytes {
        let b = bytes_per_s;
        if b >= 1e9 {
            format!("{:.2} GB/s", b / 1e9)
        } else if b >= 1e6 {
            format!("{:.2} MB/s", b / 1e6)
        } else if b >= 1e3 {
            format!("{:.0} KB/s", b / 1e3)
        } else {
            format!("{:.0} B/s", b)
        }
    } else {
        let bits = bytes_per_s * 8.0;
        if bits >= 1e9 {
            format!("{:.2} Gbps", bits / 1e9)
        } else if bits >= 1e6 {
            format!("{:.1} Mbps", bits / 1e6)
        } else if bits >= 1e3 {
            format!("{:.0} Kbps", bits / 1e3)
        } else {
            format!("{:.0} bps", bits)
        }
    }
}

pub fn fmt_bytes(b: u64) -> String {
    let b = b as f64;
    if b >= 1e12 {
        format!("{:.2} TB", b / 1e12)
    } else if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{b:.0} B")
    }
}

pub fn fmt_uptime(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

// ───────────── dates ─────────────

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn parse_tz(s: &str) -> Option<i64> {
    if s.len() != 5 {
        return None;
    }
    let sign = match &s[..1] {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let h: i64 = s[1..3].parse().ok()?;
    let m: i64 = s[3..5].parse().ok()?;
    Some(sign * (h * 3600 + m * 60))
}

/// Local UTC offset in seconds (asks `date +%z` once).
pub fn tz_offset_secs() -> i64 {
    static TZ: OnceLock<i64> = OnceLock::new();
    *TZ.get_or_init(|| run_cmd("date", &["+%z"]).and_then(|s| parse_tz(s.trim())).unwrap_or(0))
}

pub fn local_now() -> i64 {
    unix_now() + tz_offset_secs()
}

/// Days since 1970-01-01 in local time.
pub fn today() -> i64 {
    local_now().div_euclid(86_400)
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn fmt_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn fmt_hms(local_secs: i64) -> String {
    let s = local_secs.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

// ───────────── paths and processes ─────────────

fn base_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(fallback)))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("netspeed")
}

pub fn config_dir() -> PathBuf {
    base_dir("XDG_CONFIG_HOME", ".config")
}

pub fn data_dir() -> PathBuf {
    base_dir("XDG_DATA_HOME", ".local/share")
}

/// Run a command and return stdout if it succeeded.
pub fn run_cmd(cmd: &str, args: &[&str]) -> Option<String> {
    Command::new(cmd)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
}

pub fn truncate(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        s.to_string()
    } else if w == 0 {
        String::new()
    } else {
        let mut t: String = s.chars().take(w - 1).collect();
        t.push('…');
        t
    }
}


// ───────────── misc helpers ─────────────

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len() * 4 / 3 + 4);
    for chunk in data.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Copy text to the clipboard: wl-copy / xclip / xsel when present, plus the
/// OSC 52 escape sequence that most modern terminals (kitty, foot, ...) honour.
pub fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    use std::process::Stdio;
    let tools: [(&str, &[&str]); 3] =
        [("wl-copy", &[]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["--clipboard", "--input"])];
    for (cmd, args) in tools {
        if let Ok(mut child) =
            Command::new(cmd).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
        {
            if let Some(mut si) = child.stdin.take() {
                let _ = si.write_all(text.as_bytes());
            }
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            break;
        }
    }
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = out.flush();
}

/// Value of `"key":` in a JSON blob (string or bare number/bool). No full parser needed.
pub fn json_field(s: &str, key: &str) -> Option<String> {
    let pat = format!("\"{key}\":");
    let i = s.find(&pat)? + pat.len();
    let rest = s[i..].trim_start();
    if let Some(r) = rest.strip_prefix('"') {
        let mut out = String::new();
        let mut esc = false;
        for ch in r.chars() {
            if esc {
                out.push(ch);
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                return Some(out);
            } else {
                out.push(ch);
            }
        }
        None
    } else {
        let end = rest.find(|c| c == ',' || c == '}' || c == '\n').unwrap_or(rest.len());
        Some(rest[..end].trim().to_string())
    }
}

/// Text between `<tag>` and `</tag>` (first match).
pub fn xml_tag(s: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let i = s.find(&open)? + open.len();
    let j = s[i..].find(&format!("</{tag}>"))?;
    Some(s[i..i + j].trim().to_string())
}

/// True when `cmd` is found on PATH.
pub fn which(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
        .unwrap_or(false)
}

pub fn is_private_ip(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
        std::net::IpAddr::V6(v) => v.is_loopback() || (v.segments()[0] & 0xfe00) == 0xfc00 || (v.segments()[0] & 0xffc0) == 0xfe80,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for d in [0, 1, 59, 365, 18_000, 20_400, 25_000] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y as i64, m, dd), d);
        }
        assert_eq!(fmt_date(0), "1970-01-01");
        assert_eq!(days_from_civil(2026, 11, 12), 20_769);
    }

    #[test]
    fn tz_parsing() {
        assert_eq!(parse_tz("+0300"), Some(10_800));
        assert_eq!(parse_tz("-0530"), Some(-19_800));
        assert_eq!(parse_tz("x"), None);
    }

    #[test]
    fn formats() {
        assert_eq!(fmt_rate(12_500_000.0, false), "100.0 Mbps");
        assert_eq!(fmt_rate(1_500_000.0, true), "1.50 MB/s");
        assert_eq!(truncate("abcdef", 4), "abc…");
    }

    #[test]
    fn base64_and_json_helpers() {
        assert_eq!(base64(b"hello"), "aGVsbG8=");
        assert_eq!(base64(b"ab"), "YWI=");
        let j = r#"{"ip":"1.2.3.4","asn":13335,"org":"Cloud\"flare","ok":true}"#;
        assert_eq!(json_field(j, "ip").as_deref(), Some("1.2.3.4"));
        assert_eq!(json_field(j, "asn").as_deref(), Some("13335"));
        assert_eq!(json_field(j, "org").as_deref(), Some("Cloud\"flare"));
        assert_eq!(xml_tag("<a><b> x </b></a>", "b").as_deref(), Some("x"));
    }
}
