//! QR codes for sharing the Wi-Fi password with a phone.

/// Escape the characters that have meaning in the WIFI: URI format.
fn esc(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

pub fn wifi_payload(ssid: &str, password: &str) -> String {
    if password.is_empty() {
        format!("WIFI:T:nopass;S:{};;", esc(ssid))
    } else {
        format!("WIFI:T:WPA;S:{};P:{};;", esc(ssid), esc(password))
    }
}

/// Dark/light module grid including a 2-module quiet zone.
pub fn matrix(data: &str) -> Option<Vec<Vec<bool>>> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let w = code.width();
    let colors = code.to_colors();
    let q = 2;
    let n = w + 2 * q;
    let mut m = vec![vec![false; n]; n];
    for y in 0..w {
        for x in 0..w {
            m[y + q][x + q] = colors[y * w + x] == qrcode::Color::Dark;
        }
    }
    Some(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_escapes_special_characters() {
        assert_eq!(wifi_payload("Home", "pa;ss"), "WIFI:T:WPA;S:Home;P:pa\\;ss;;");
        assert_eq!(wifi_payload("Cafe:1", ""), "WIFI:T:nopass;S:Cafe\\:1;;");
    }

    #[test]
    fn matrix_is_square_and_has_dark_modules() {
        let m = matrix(&wifi_payload("Home", "secret123")).unwrap();
        assert!(m.len() >= 25);
        assert!(m.iter().all(|r| r.len() == m.len()));
        assert!(m.iter().flatten().any(|d| *d));
    }
}
