//! Colour themes and the persistent user configuration.

use std::fs;

use ratatui::style::Color;

use crate::util::config_dir;

#[derive(Clone, Copy)]
pub struct Theme {
    pub name: &'static str,
    /// download colour (+ darker shade for graph gradients)
    pub down: Color,
    pub down_dk: Color,
    /// upload colour
    pub up: Color,
    pub up_dk: Color,
    /// semantic colours: healthy / problem / caution
    pub good: Color,
    pub bad: Color,
    pub warn: Color,
    pub border: Color,
    pub dim: Color,
    pub faint: Color,
    pub text: Color,
}

pub const THEMES: [Theme; 4] = [
    Theme {
        name: "Matrix",
        down: Color::Rgb(63, 185, 80),
        down_dk: Color::Rgb(24, 100, 40),
        up: Color::Rgb(248, 81, 73),
        up_dk: Color::Rgb(140, 40, 40),
        good: Color::Rgb(63, 185, 80),
        bad: Color::Rgb(248, 81, 73),
        warn: Color::Rgb(227, 179, 65),
        border: Color::Rgb(35, 134, 54),
        dim: Color::Rgb(125, 133, 144),
        faint: Color::Rgb(48, 54, 61),
        text: Color::Rgb(201, 209, 217),
    },
    Theme {
        name: "Cyberpunk",
        down: Color::Rgb(0, 229, 255),
        down_dk: Color::Rgb(0, 95, 120),
        up: Color::Rgb(255, 56, 200),
        up_dk: Color::Rgb(120, 25, 100),
        good: Color::Rgb(0, 229, 255),
        bad: Color::Rgb(255, 64, 129),
        warn: Color::Rgb(255, 230, 0),
        border: Color::Rgb(122, 60, 255),
        dim: Color::Rgb(135, 125, 175),
        faint: Color::Rgb(50, 40, 85),
        text: Color::Rgb(232, 226, 255),
    },
    Theme {
        name: "Amber",
        down: Color::Rgb(255, 176, 0),
        down_dk: Color::Rgb(125, 82, 0),
        up: Color::Rgb(255, 84, 40),
        up_dk: Color::Rgb(130, 42, 20),
        good: Color::Rgb(255, 176, 0),
        bad: Color::Rgb(255, 84, 40),
        warn: Color::Rgb(255, 224, 110),
        border: Color::Rgb(150, 100, 0),
        dim: Color::Rgb(150, 112, 45),
        faint: Color::Rgb(62, 46, 16),
        text: Color::Rgb(255, 205, 110),
    },
    Theme {
        name: "Ocean",
        down: Color::Rgb(64, 160, 255),
        down_dk: Color::Rgb(25, 70, 120),
        up: Color::Rgb(255, 150, 40),
        up_dk: Color::Rgb(125, 70, 15),
        good: Color::Rgb(64, 160, 255),
        bad: Color::Rgb(255, 150, 40),
        warn: Color::Rgb(240, 228, 66),
        border: Color::Rgb(50, 100, 160),
        dim: Color::Rgb(125, 133, 144),
        faint: Color::Rgb(40, 50, 62),
        text: Color::Rgb(205, 215, 228),
    },
];

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub theme: usize,
    pub braille: bool,
    pub as_bytes: bool,
    /// 0 = off for all the numeric thresholds
    pub ping_warn_ms: u32,
    pub loss_warn_pct: u32,
    pub min_down: u32,
    pub min_up: u32,
    pub cap_gb: u32,
    pub reset_day: u32,
    pub bell: bool,
    pub notify: bool,
    pub sound: bool,
    pub rdns: bool,
    pub geoip: bool,
    pub mouse: bool,
    /// 0 = auto, 1 = compact, 2 = full
    pub layout: u8,
    pub gauge: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            theme: 0,
            braille: true,
            as_bytes: false,
            ping_warn_ms: 100,
            loss_warn_pct: 5,
            min_down: 0,
            min_up: 0,
            cap_gb: 0,
            reset_day: 1,
            bell: true,
            notify: false,
            sound: true,
            rdns: true,
            geoip: false,
            mouse: true,
            layout: 0,
            gauge: false,
        }
    }
}

impl Config {
    pub fn theme(&self) -> Theme {
        THEMES[self.theme % THEMES.len()]
    }

    pub fn load() -> Config {
        let mut c = Config::default();
        if let Ok(text) = fs::read_to_string(config_dir().join("config")) {
            c.apply(&text);
        }
        c
    }

    pub fn apply(&mut self, text: &str) {
        let b = |v: &str| matches!(v, "1" | "true" | "yes" | "on");
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let n = v.parse::<u32>().ok();
            match k {
                "theme" => {
                    if let Some(i) = THEMES.iter().position(|t| t.name.eq_ignore_ascii_case(v)) {
                        self.theme = i;
                    }
                }
                "graph" => self.braille = v.eq_ignore_ascii_case("braille"),
                "units" => self.as_bytes = v.eq_ignore_ascii_case("bytes"),
                "ping_warn_ms" => self.ping_warn_ms = n.unwrap_or(self.ping_warn_ms),
                "loss_warn_pct" => self.loss_warn_pct = n.unwrap_or(self.loss_warn_pct),
                "min_down_mbps" => self.min_down = n.unwrap_or(self.min_down),
                "min_up_mbps" => self.min_up = n.unwrap_or(self.min_up),
                "cap_gb" => self.cap_gb = n.unwrap_or(self.cap_gb),
                "reset_day" => self.reset_day = n.unwrap_or(self.reset_day).clamp(1, 28),
                "bell" => self.bell = b(v),
                "notify" => self.notify = b(v),
                "sound" => self.sound = b(v),
                "rdns" => self.rdns = b(v),
                "geoip" => self.geoip = b(v),
                "mouse" => self.mouse = b(v),
                "layout" => {
                    self.layout = match v {
                        "compact" => 1,
                        "full" => 2,
                        _ => 0,
                    }
                }
                "speedometer" => self.gauge = b(v),
                _ => {}
            }
        }
    }

    pub fn to_text(&self) -> String {
        format!(
            "# netspeed settings (edited from the Settings tab)\n\
             theme={}\ngraph={}\nunits={}\nping_warn_ms={}\nloss_warn_pct={}\n\
             min_down_mbps={}\nmin_up_mbps={}\ncap_gb={}\nreset_day={}\nbell={}\nnotify={}\n\
             sound={}\nrdns={}\ngeoip={}\nmouse={}\nlayout={}\nspeedometer={}\n",
            self.theme().name.to_lowercase(),
            if self.braille { "braille" } else { "blocks" },
            if self.as_bytes { "bytes" } else { "bits" },
            self.ping_warn_ms,
            self.loss_warn_pct,
            self.min_down,
            self.min_up,
            self.cap_gb,
            self.reset_day,
            self.bell,
            self.notify,
            self.sound,
            self.rdns,
            self.geoip,
            self.mouse,
            ["auto", "compact", "full"][self.layout as usize % 3],
            self.gauge,
        )
    }

    pub fn save(&self) {
        let dir = config_dir();
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(dir.join("config"), self.to_text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips() {
        let mut c = Config::default();
        c.theme = 2;
        c.braille = false;
        c.cap_gb = 500;
        c.reset_day = 15;
        c.notify = true;
        let mut d = Config::default();
        d.apply(&c.to_text());
        assert_eq!(c, d);
    }

    #[test]
    fn bad_values_are_ignored() {
        let mut c = Config::default();
        c.apply("reset_day=99\nping_warn_ms=abc\ntheme=nope\n");
        assert_eq!(c.reset_day, 28);
        assert_eq!(c.ping_warn_ms, 100);
        assert_eq!(c.theme, 0);
    }
}
