//! netspeed - a colourful terminal network toolkit.
//!
//! Tabs: Dashboard, Speed test, Connections, Processes, Devices, Wi-Fi,
//! Tools (diagnostics), Usage (data cap) and Settings.

mod alerts;
mod conns;
mod devices;
mod discovery;
mod dns;
mod lookup;
mod monitor;
mod ports;
mod procs;
mod qr;
mod settings;
mod sound;
mod speedtest;
mod sys;
mod tools;
mod ui;
mod usage;
mod util;
mod wifi;

use std::cell::RefCell;
use std::io;
use std::net::IpAddr;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::Rect;
use ratatui::DefaultTerminal;

use alerts::{Alerts, Level};
use conns::{Conn, ConnsState};
use devices::DevicesState;
use lookup::Lookup;
use monitor::{spawn_ping_probe, Latency, Monitor, PingMsg};
use procs::ProcState;
use settings::{Config, THEMES};
use speedtest::{Phase, TestState};
use sys::{default_gateway, local_ip};
use tools::{Tool, ToolCtx, ToolsState};
use usage::Usage;
use wifi::WifiState;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Dashboard,
    SpeedTest,
    Connections,
    Processes,
    Devices,
    Wifi,
    Tools,
    Usage,
    Settings,
}

impl View {
    pub const ALL: [View; 9] = [
        View::Dashboard,
        View::SpeedTest,
        View::Connections,
        View::Processes,
        View::Devices,
        View::Wifi,
        View::Tools,
        View::Usage,
        View::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            View::Dashboard => "Dashboard",
            View::SpeedTest => "Speed test",
            View::Connections => "Connections",
            View::Processes => "Processes",
            View::Devices => "Devices",
            View::Wifi => "Wi-Fi",
            View::Tools => "Tools",
            View::Usage => "Usage",
            View::Settings => "Settings",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            View::Dashboard => "Dash",
            View::SpeedTest => "Test",
            View::Connections => "Conns",
            View::Processes => "Procs",
            View::Devices => "Devs",
            View::Wifi => "Wi-Fi",
            View::Tools => "Tools",
            View::Usage => "Usage",
            View::Settings => "Setup",
        }
    }

    fn index(self) -> usize {
        View::ALL.iter().position(|v| *v == self).unwrap_or(0)
    }
}

/// What a text-input box is collecting.
#[derive(Clone, Debug, PartialEq)]
pub enum InputPurpose {
    TraceTarget,
    PortTarget,
    Nick(String),
    Note(String),
    Search(View),
    RebootConfirm,
}

pub struct Input {
    pub title: String,
    pub text: String,
    pub original: String,
    pub purpose: InputPurpose,
}

pub struct ConnDetails {
    pub conn: Conn,
    pub exe: Option<String>,
    pub cmdline: Option<String>,
}

pub enum Popup {
    Conn(Box<ConnDetails>),
    Qr { ssid: String, password: String, matrix: Vec<Vec<bool>>, reveal: bool, note: Option<String> },
}

/// Clickable regions registered while drawing, used for mouse support.
#[derive(Default)]
pub struct Hits {
    pub tabs: Vec<(Rect, View)>,
    /// (area, index into the visible list)
    pub rows: Vec<(Rect, usize)>,
    pub menu: Vec<(Rect, usize)>,
}

pub const SETTINGS_ROWS: usize = 17;

pub struct App {
    pub view: View,
    pub cfg: Config,
    pub mon: Monitor,
    pub lat: Latency,
    ping_rx: Receiver<PingMsg>,
    pub test: TestState,
    pub alerts: Alerts,
    pub usage: Usage,
    pub conns: ConnsState,
    pub procs: ProcState,
    pub devs: DevicesState,
    pub wifi: WifiState,
    pub tools: ToolsState,
    pub lookup: Lookup,
    pub settings_sel: usize,
    pub input: Option<Input>,
    pub popup: Option<Popup>,
    pub hits: RefCell<Hits>,
    last_click: Option<(Instant, usize)>,
    pub tick: u64,
    pub ip: String,
    started: Instant,
    ip_at: Instant,
    usage_at: Instant,
    pub quit: bool,
}

fn step(v: u32, dir: i32, step: u32, min: u32, max: u32) -> u32 {
    if dir > 0 {
        (v + step).min(max)
    } else {
        v.saturating_sub(step).max(min)
    }
}

impl App {
    fn new(iface: Option<String>) -> Self {
        let (tx, rx) = mpsc::channel();
        spawn_ping_probe(tx);
        App {
            view: View::Dashboard,
            cfg: Config::load(),
            mon: Monitor::new(iface),
            lat: Latency::default(),
            ping_rx: rx,
            test: TestState::new(),
            alerts: Alerts::default(),
            usage: Usage::load(),
            conns: ConnsState::new(),
            procs: ProcState::new(),
            devs: DevicesState::new(),
            wifi: WifiState::new(),
            tools: ToolsState::new(),
            lookup: Lookup::new(),
            settings_sel: 0,
            input: None,
            popup: None,
            hits: RefCell::new(Hits::default()),
            last_click: None,
            tick: 0,
            ip: local_ip(),
            started: Instant::now(),
            ip_at: Instant::now(),
            usage_at: Instant::now() - Duration::from_secs(5),
            quit: false,
        }
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.alerts.push(&self.cfg, Level::Info, msg);
    }

    /// Everything that happens between frames: channels, timers, alerts.
    fn pump(&mut self) {
        while let Ok(m) = self.ping_rx.try_recv() {
            let rtt = if let PingMsg::Ok(ms) = &m { Some(*ms) } else { None };
            self.lat.push(m);
            self.alerts.on_ping(&self.cfg, rtt, self.lat.loss_pct(), self.lat.window.len());
        }

        let before = self.test.phase;
        self.test.pump();
        if before != Phase::Done && self.test.phase == Phase::Done {
            self.check_test_thresholds();
        }

        if self.usage_at.elapsed() >= Duration::from_secs(1) {
            self.usage.update();
            self.usage_at = Instant::now();
            if self.cfg.cap_gb > 0 {
                let (rx, tx) = self.usage.period_total(self.cfg.reset_day);
                let frac = (rx + tx) as f64 / (self.cfg.cap_gb as f64 * 1e9);
                self.alerts.on_cap(&self.cfg, frac);
            } else {
                self.alerts.cap_level = 0;
            }
        }
        if self.ip_at.elapsed() > Duration::from_secs(5) {
            self.ip = local_ip();
            self.ip_at = Instant::now();
        }

        if self.view == View::Connections || (self.view == View::Tools && self.tools.tool() == Tool::Audit) {
            self.conns.refresh_if_due();
        }
        if self.procs.due(self.view == View::Processes) {
            self.procs.refresh();
        }
        self.tools.poll();

        for (level, msg) in self.wifi.tick(self.view == View::Wifi) {
            self.alerts.push(&self.cfg, level, msg);
        }
        self.walking_beep();

        for msg in self.devs.poll() {
            self.alerts.push(&self.cfg, Level::Warn, msg);
        }
        let due = match self.devs.last_scan {
            Some(t) => t.elapsed() > Duration::from_secs(90),
            None => self.started.elapsed() > Duration::from_secs(2),
        };
        if due && !self.devs.scanning {
            self.devs.start_scan(&self.mon.iface);
        }
    }

    /// Walking mode: beep faster and higher the better the signal.
    fn walking_beep(&mut self) {
        if !(self.wifi.meter && self.view == View::Wifi && self.cfg.sound) {
            return;
        }
        let Some(dbm) = self.wifi.info.as_ref().and_then(|i| i.signal_dbm) else { return };
        if self.wifi.last_beep.elapsed() >= Duration::from_millis(WifiState::beep_interval(dbm)) {
            self.wifi.last_beep = Instant::now();
            sound::play(sound::Tone::Blip(WifiState::quality_level(dbm)));
        }
    }

    fn check_test_thresholds(&mut self) {
        let checks = [("Download", self.test.dl, self.cfg.min_down), ("Upload", self.test.ul, self.cfg.min_up)];
        for (name, got, min) in checks {
            if let Some(v) = got {
                if min > 0 && v < min as f64 {
                    self.alerts.push(&self.cfg, Level::Warn, format!("{name} {v:.1} Mbps is below your {min} Mbps minimum"));
                }
            }
        }
    }

    pub fn tool_ctx(&self) -> ToolCtx {
        let public = self.tools.public.as_ref();
        ToolCtx {
            gateway: default_gateway().map(IpAddr::V4),
            public_org: public.and_then(|p| p.meta.as_ref()).map(|m| m.org.clone()).filter(|o| !o.is_empty()),
            vpn: public.map(|p| p.vpn_ifaces.clone()).unwrap_or_else(tools::netinfo::vpn_ifaces),
        }
    }

    fn run_tool(&mut self, tool: Tool) {
        let ctx = self.tool_ctx();
        self.tools.start(tool, &ctx);
    }

    // ───────────── settings ─────────────

    fn adjust_setting(&mut self, dir: i32) {
        let c = &mut self.cfg;
        match self.settings_sel {
            0 => {
                let n = THEMES.len();
                c.theme = if dir > 0 { (c.theme + 1) % n } else { (c.theme + n - 1) % n };
            }
            1 => c.braille = !c.braille,
            2 => c.as_bytes = !c.as_bytes,
            3 => c.layout = if dir > 0 { (c.layout + 1) % 3 } else { (c.layout + 2) % 3 },
            4 => c.gauge = !c.gauge,
            5 => {
                c.mouse = !c.mouse;
                let _ = if c.mouse { execute!(io::stdout(), EnableMouseCapture) } else { execute!(io::stdout(), DisableMouseCapture) };
            }
            6 => c.ping_warn_ms = step(c.ping_warn_ms, dir, 10, 0, 2000),
            7 => c.loss_warn_pct = step(c.loss_warn_pct, dir, 1, 0, 100),
            8 => c.min_down = step(c.min_down, dir, 5, 0, 10_000),
            9 => c.min_up = step(c.min_up, dir, 5, 0, 10_000),
            10 => {
                let s = if c.cap_gb > 100 || (dir > 0 && c.cap_gb >= 100) { 50 } else { 10 };
                c.cap_gb = step(c.cap_gb, dir, s, 0, 100_000);
            }
            11 => c.reset_day = step(c.reset_day, dir, 1, 1, 28),
            12 => {
                c.sound = !c.sound;
                if c.sound && !sound::play(sound::Tone::Warn) {
                    self.alerts.push(&self.cfg, Level::Info, "No audio player found (install pipewire, pulseaudio or alsa-utils); the terminal bell is used instead");
                }
            }
            13 => c.bell = !c.bell,
            14 => c.notify = !c.notify,
            15 => c.rdns = !c.rdns,
            16 => c.geoip = !c.geoip,
            _ => {}
        }
        self.cfg.save();
    }

    // ───────────── navigation and tables ─────────────

    fn goto(&mut self, view: View) {
        self.view = view;
        match view {
            View::Connections => self.conns.refresh_if_due(),
            View::Devices if !self.devs.scanning && self.devs.last_scan.is_none() => self.devs.start_scan(&self.mon.iface),
            View::Tools => {
                self.conns.refresh_if_due();
                if !self.tools.auto_started {
                    self.tools.auto_started = true;
                    self.run_tool(Tool::PublicIp);
                }
            }
            _ => {}
        }
    }

    fn query_of(&self, v: View) -> String {
        match v {
            View::Connections => self.conns.query.clone(),
            View::Processes => self.procs.query.clone(),
            View::Devices => self.devs.query.clone(),
            View::Wifi => self.wifi.query.clone(),
            _ => String::new(),
        }
    }

    fn set_query(&mut self, v: View, q: String) {
        match v {
            View::Connections => (self.conns.query, self.conns.sel) = (q, 0),
            View::Processes => (self.procs.query, self.procs.sel) = (q, 0),
            View::Devices => (self.devs.query, self.devs.sel) = (q, 0),
            View::Wifi => (self.wifi.query, self.wifi.sel) = (q, 0),
            _ => {}
        }
    }

    fn cycle_sort(&mut self) {
        match self.view {
            View::Connections => (self.conns.sort, self.conns.sel) = ((self.conns.sort + 1) % 4, 0),
            View::Processes => {
                self.procs.sort = (self.procs.sort + 1) % 4;
                self.procs.sel = 0;
                self.procs.resort();
            }
            View::Devices => (self.devs.sort, self.devs.sel) = ((self.devs.sort + 1) % 4, 0),
            View::Wifi => (self.wifi.sort, self.wifi.sel) = ((self.wifi.sort + 1) % 3, 0),
            _ => {}
        }
    }

    fn open_input(&mut self, title: &str, text: String, purpose: InputPurpose) {
        self.input = Some(Input { title: title.to_string(), original: text.clone(), text, purpose });
    }

    fn move_in_view(&mut self, delta: isize) {
        match self.view {
            View::Connections => self.conns.move_sel(delta),
            View::Processes => self.procs.move_sel(delta),
            View::Devices => self.devs.move_sel(delta),
            View::Wifi => self.wifi.move_sel(delta),
            View::Tools => self.tools.move_sel(delta),
            View::Settings => self.settings_sel = (self.settings_sel as isize + delta).clamp(0, SETTINGS_ROWS as isize - 1) as usize,
            _ => {}
        }
    }

    fn open_conn_popup(&mut self) {
        let vis = self.conns.visible();
        let Some(c) = vis.get(self.conns.sel.min(vis.len().saturating_sub(1))).map(|c| (*c).clone()) else { return };
        let (exe, cmdline) = c.process.as_ref().map(|p| conns::proc_details(p.0)).unwrap_or((None, None));
        if self.cfg.rdns {
            self.lookup.request(c.remote, true, self.cfg.geoip);
        }
        self.popup = Some(Popup::Conn(Box::new(ConnDetails { conn: c, exe, cmdline })));
    }

    fn open_qr_popup(&mut self) {
        let Some(ssid) = self.wifi.info.as_ref().and_then(|i| i.ssid.clone()) else {
            self.toast("Not connected to a Wi-Fi network");
            return;
        };
        let conn = wifi::active_wifi_connection().unwrap_or_else(|| ssid.clone());
        let password = wifi::saved_password(&conn).unwrap_or_default();
        let secured = self.wifi.aps.iter().find(|a| a.in_use).map_or(false, |a| a.security != "open");
        let (matrix, note) = if password.is_empty() && secured {
            (vec![], Some("The saved password could not be read. This needs NetworkManager and permission to read secrets.".to_string()))
        } else {
            (qr::matrix(&qr::wifi_payload(&ssid, &password)).unwrap_or_default(), None)
        };
        self.popup = Some(Popup::Qr { ssid, password, matrix, reveal: false, note });
    }

    // ───────────── keyboard ─────────────

    fn input_key(&mut self, code: KeyCode) {
        let Some(inp) = self.input.as_mut() else { return };
        match code {
            KeyCode::Esc => {
                let inp = self.input.take().unwrap();
                if let InputPurpose::Search(v) = inp.purpose {
                    self.set_query(v, inp.original);
                }
            }
            KeyCode::Enter => {
                let inp = self.input.take().unwrap();
                let text = inp.text.trim().to_string();
                match inp.purpose {
                    InputPurpose::TraceTarget => {
                        self.tools.trace_target = text;
                        self.run_tool(Tool::Trace);
                    }
                    InputPurpose::PortTarget => {
                        self.tools.port_target = text;
                        self.run_tool(Tool::Ports);
                    }
                    InputPurpose::Nick(mac) => self.devs.set_nick(&mac, &text),
                    InputPurpose::Note(mac) => self.devs.set_note(&mac, &text),
                    InputPurpose::Search(_) => {}
                    InputPurpose::RebootConfirm => {
                        if text == "REBOOT" {
                            self.tools.reboot_router();
                        } else {
                            self.tools.reboot_note = Some("cancelled (you must type REBOOT)".into());
                        }
                    }
                }
            }
            KeyCode::Backspace => {
                inp.text.pop();
            }
            KeyCode::Char(c) if inp.text.chars().count() < 80 => inp.text.push(c),
            _ => {}
        }
        if let Some(inp) = &self.input {
            if let InputPurpose::Search(v) = inp.purpose {
                let t = inp.text.clone();
                self.set_query(v, t);
            }
        }
    }

    fn popup_key(&mut self, code: KeyCode) {
        match (&mut self.popup, code) {
            (Some(Popup::Conn(d)), KeyCode::Char('y' | 'Y')) => {
                let text = d.conn.remote.to_string();
                util::copy_to_clipboard(&text);
                self.toast(format!("Copied {text}"));
            }
            (Some(Popup::Conn(d)), KeyCode::Char('c' | 'C')) => {
                let text = format!("{}:{}", d.conn.remote, d.conn.rport);
                util::copy_to_clipboard(&text);
                self.toast(format!("Copied {text}"));
            }
            (Some(Popup::Qr { reveal, .. }), KeyCode::Char('v' | 'V')) => *reveal = !*reveal,
            (_, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | 'Q')) => self.popup = None,
            _ => {}
        }
    }

    /// Keys that only make sense in one view. Returns true when handled.
    fn view_key(&mut self, code: KeyCode) -> bool {
        use KeyCode::{Char, Down, Enter, Left, PageDown, PageUp, Right, Up};
        // table navigation shared by the list views
        if matches!(self.view, View::Connections | View::Processes | View::Devices | View::Wifi | View::Tools | View::Settings) {
            match code {
                Up | Char('k') => return self.nav(-1),
                Down | Char('j') => return self.nav(1),
                PageUp => return self.nav(-10),
                PageDown => return self.nav(10),
                _ => {}
            }
        }
        if matches!(self.view, View::Connections | View::Processes | View::Devices | View::Wifi) {
            match code {
                Char('/') => {
                    let (v, q) = (self.view, self.query_of(self.view));
                    self.open_input("Search", q, InputPurpose::Search(v));
                    return true;
                }
                Char('o' | 'O') => {
                    self.cycle_sort();
                    return true;
                }
                _ => {}
            }
        }
        match (self.view, code) {
            (View::Usage, Char('[')) | (View::Usage, Left) => self.usage.shift_calendar_month(-1),
            (View::Usage, Char(']')) | (View::Usage, Right) => self.usage.shift_calendar_month(1),
            (View::Usage, Char('t' | 'T')) => self.usage.calendar_today(),
            (View::Dashboard, Char('p' | 'P')) => self.mon.paused = !self.mon.paused,
            (View::Dashboard, Char('r' | 'R')) => self.mon.reset(),
            (View::SpeedTest, Char('x' | 'X')) => self.test.cancel(),
            (View::SpeedTest, Char('v' | 'V')) => {
                self.cfg.gauge = !self.cfg.gauge;
                self.cfg.save();
            }
            (View::Connections, Char('f' | 'F')) => {
                self.conns.filter = self.conns.filter.next();
                self.conns.sel = 0;
            }
            (View::Connections, Enter) => self.open_conn_popup(),
            (View::Connections, Char('y' | 'Y')) => {
                let vis = self.conns.visible();
                if let Some(c) = vis.get(self.conns.sel) {
                    let t = c.remote.to_string();
                    util::copy_to_clipboard(&t);
                    self.toast(format!("Copied {t}"));
                }
            }
            (View::Processes, Char('r' | 'R')) => self.procs.reset(),
            (View::Devices, Char('s' | 'S')) => self.devs.start_scan(&self.mon.iface),
            (View::Devices, Char('n')) => {
                if let Some(d) = self.devs.selected() {
                    let (mac, nick) = (d.mac.clone(), d.nick.clone());
                    self.open_input("Nickname for this device", nick, InputPurpose::Nick(mac));
                }
            }
            (View::Devices, Char('N')) => {
                if let Some(d) = self.devs.selected() {
                    let (mac, note) = (d.mac.clone(), d.note.clone());
                    self.open_input("Note for this device", note, InputPurpose::Note(mac));
                }
            }
            (View::Devices, Char('p' | 'P')) => {
                if let Some(d) = self.devs.selected() {
                    self.tools.port_target = d.ip.to_string();
                    self.tools.sel = Tool::ALL.iter().position(|t| *t == Tool::Ports).unwrap_or(0);
                    self.goto(View::Tools);
                    self.run_tool(Tool::Ports);
                }
            }
            (View::Wifi, Char('r' | 'R')) => self.wifi.rescan(),
            (View::Wifi, Char('d' | 'D')) => self.wifi.deep_scan(),
            (View::Wifi, Char('e' | 'E')) => self.wifi.show_events = !self.wifi.show_events,
            (View::Wifi, Char('m' | 'M')) => {
                self.wifi.meter = !self.wifi.meter;
                self.wifi.last_beep = Instant::now();
            }
            (View::Wifi, Char('p' | 'P')) => self.open_qr_popup(),
            (View::Tools, Enter | Char(' ')) => {
                let t = self.tools.tool();
                self.run_tool(t);
            }
            (View::Tools, Char('x' | 'X')) => self.tools.cancel(),
            (View::Tools, Char('e' | 'E')) => match self.tools.tool() {
                Tool::Trace => {
                    let t = self.tools.trace_target.clone();
                    self.open_input("Traceroute target (host or IP)", t, InputPurpose::TraceTarget);
                }
                Tool::Ports => {
                    let t = self.tools.port_target.clone();
                    self.open_input("Scan target (a device on your network, empty = router)", t, InputPurpose::PortTarget);
                }
                _ => {}
            },
            (View::Tools, Char('m' | 'M')) if self.tools.tool() == Tool::Ports => self.tools.port_mode = self.tools.port_mode.next(),
            (View::Tools, Char('b' | 'B')) if self.tools.tool() == Tool::Router => {
                if self.tools.router.as_ref().map_or(false, |r| r.reboot.is_some()) {
                    self.open_input("Type REBOOT to restart your router (your internet will drop)", String::new(), InputPurpose::RebootConfirm);
                } else {
                    self.tools.reboot_note = Some("this router does not advertise a reboot command over UPnP".into());
                }
            }
            (View::Settings, Left | Char('-')) => self.adjust_setting(-1),
            (View::Settings, Right | Char('+' | '=') | Enter | Char(' ')) => self.adjust_setting(1),
            _ => return false,
        }
        true
    }

    fn nav(&mut self, delta: isize) -> bool {
        self.move_in_view(delta);
        true
    }

    fn on_key(&mut self, code: KeyCode, mods: KeyModifiers) {
        if mods.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if self.input.is_some() {
            return self.input_key(code);
        }
        if self.popup.is_some() {
            return self.popup_key(code);
        }
        if self.view_key(code) {
            return;
        }
        match code {
            KeyCode::Char('q' | 'Q') | KeyCode::Esc => self.quit = true,
            KeyCode::Tab => self.goto(View::ALL[(self.view.index() + 1) % View::ALL.len()]),
            KeyCode::BackTab => self.goto(View::ALL[(self.view.index() + View::ALL.len() - 1) % View::ALL.len()]),
            KeyCode::Char(d @ '1'..='9') => self.goto(View::ALL[d as usize - '1' as usize]),
            KeyCode::Char('c' | 'C') => {
                self.cfg.theme = (self.cfg.theme + 1) % THEMES.len();
                self.cfg.save();
            }
            KeyCode::Char('g' | 'G') => {
                self.cfg.braille = !self.cfg.braille;
                self.cfg.save();
            }
            KeyCode::Char('u' | 'U') => {
                self.cfg.as_bytes = !self.cfg.as_bytes;
                self.cfg.save();
            }
            KeyCode::Char('l' | 'L') => {
                self.cfg.layout = (self.cfg.layout + 1) % 3;
                self.cfg.save();
            }
            KeyCode::Char('i' | 'I') => self.mon.next_iface(),
            KeyCode::Char('t' | 'T') => {
                self.view = View::SpeedTest;
                self.test.start();
            }
            _ => {}
        }
    }

    // ───────────── mouse ─────────────

    fn on_mouse(&mut self, m: MouseEvent) {
        if !self.cfg.mouse || self.input.is_some() {
            return;
        }
        let (col, row) = (m.column, m.row);
        let inside = |r: &Rect| col >= r.x && col < r.x + r.width && row >= r.y && row < r.y + r.height;
        match m.kind {
            MouseEventKind::ScrollUp => self.move_in_view(-3),
            MouseEventKind::ScrollDown => self.move_in_view(3),
            MouseEventKind::Down(MouseButton::Left) => {
                if self.popup.is_some() {
                    self.popup = None;
                    return;
                }
                let (tab, menu, rowhit) = {
                    let h = self.hits.borrow();
                    (
                        h.tabs.iter().find(|(r, _)| inside(r)).map(|t| t.1),
                        h.menu.iter().find(|(r, _)| inside(r)).map(|t| t.1),
                        h.rows.iter().find(|(r, _)| inside(r)).map(|t| t.1),
                    )
                };
                if let Some(v) = tab {
                    self.goto(v);
                } else if let Some(i) = menu {
                    self.tools.sel = i;
                } else if let Some(i) = rowhit {
                    let double = self.last_click.map_or(false, |(t, j)| j == i && t.elapsed() < Duration::from_millis(450));
                    self.last_click = Some((Instant::now(), i));
                    match self.view {
                        View::Connections => {
                            self.conns.sel = i;
                            if double {
                                self.open_conn_popup();
                            }
                        }
                        View::Processes => self.procs.sel = i,
                        View::Devices => self.devs.sel = i,
                        View::Wifi => self.wifi.sel = i,
                        View::Settings => {
                            self.settings_sel = i;
                            self.adjust_setting(1);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

fn run(terminal: &mut DefaultTerminal, mut app: App) -> io::Result<()> {
    let mut last_sample = Instant::now() - Duration::from_secs(1);
    while !app.quit {
        if last_sample.elapsed() >= Duration::from_millis(500) {
            app.mon.sample();
            last_sample = Instant::now();
        }
        app.pump();
        terminal.draw(|f| ui::draw(f, &app))?;
        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(k) if k.kind == KeyEventKind::Press => app.on_key(k.code, k.modifiers),
                Event::Mouse(m) => app.on_mouse(m),
                _ => {}
            }
        }
        app.tick = app.tick.wrapping_add(1);
    }
    app.usage.save();
    app.devs.save();
    sound::cleanup();
    Ok(())
}

const USAGE: &str = "netspeed - terminal network toolkit

USAGE:
    netspeed [INTERFACE]

If no interface is given, the one used by the default route is monitored.

TABS (TAB / Shift+TAB or 1-9):
    1 Dashboard    live throughput, ping, jitter, loss
    2 Speed test   ping / download / upload against Cloudflare
    3 Connections  open sockets, owner process, host names, details popup
    4 Processes    bandwidth per program (TCP, plus UDP with root)
    5 Devices      who is on your network: radar, names, notes, history
    6 Wi-Fi        signal, roaming log, nearby networks, QR code, walking mode
    7 Tools        public IP, DNS leak, DNS benchmark, traceroute, port scan,
                   bufferbloat, security audit, router info
    8 Usage        monthly data cap tracker
    9 Settings     themes, layout, alert thresholds, sound, privacy

COMMON KEYS:
    q / Esc  quit      c  next theme      g  graph style     l  layout
    u  bits/bytes      i  next iface      t  run a speed test
    /  search          o  change sort     (in table views)

Settings are stored in ~/.config/netspeed/config, data in ~/.local/share/netspeed/.";

fn main() -> io::Result<()> {
    let mut iface = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("netspeed {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            other if !other.starts_with('-') => iface = Some(other.to_string()),
            other => {
                eprintln!("unknown option: {other}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }
    let app = App::new(iface);
    let mut terminal = ratatui::init();
    // make sure the mouse is released even if we crash
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture);
        prev_hook(info);
    }));
    if app.cfg.mouse {
        let _ = execute!(io::stdout(), EnableMouseCapture);
    }
    let result = run(&mut terminal, app);
    let _ = execute!(io::stdout(), DisableMouseCapture);
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::Device;
    use crate::procs::ProcRow;
    use crate::tools::bloat::BloatPhase;
    use crate::tools::netinfo::{LeakResult, LeakRow, MetaInfo, PublicInfo, TraceInfo};
    use crate::tools::router::{PortMap, RouterInfo};
    use crate::tools::trace::{Hop, HopUpdate};
    use crate::tools::ToolMsg;
    use crate::wifi::{parse_nmcli, WifiInfo};
    use ratatui::buffer::Buffer;
    use std::sync::Once;

    fn sandbox_env() {
        static ONCE: Once = Once::new();
        ONCE.call_once(|| {
            let dir = std::env::temp_dir().join(format!("netspeed-test-{}", std::process::id()));
            std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
            std::env::set_var("XDG_DATA_HOME", dir.join("data"));
        });
    }

    fn dump(buf: &Buffer) -> String {
        let a = buf.area;
        (0..a.height)
            .map(|y| (0..a.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn conn(proto: &'static str, local: &str, lport: u16, remote: &str, rport: u16, state: &'static str, p: Option<(u32, &str)>) -> Conn {
        Conn {
            proto,
            local: local.parse().unwrap(),
            lport,
            remote: remote.parse().unwrap(),
            rport,
            state,
            inode: lport as u64,
            process: p.map(|(a, b)| (a, b.to_string())),
        }
    }

    fn fake_app() -> App {
        sandbox_env();
        let mut app = App::new(Some("lo".into()));
        app.cfg = Config::default();
        for i in 0..120 {
            let v = 5e6 + 4e6 * ((i as f64) / 6.0).sin();
            monitor::push_capped(&mut app.mon.rx, v);
            monitor::push_capped(&mut app.mon.tx, v / 4.0);
            app.test.hist.push_back(40.0 + 30.0 * ((i as f64) / 9.0).sin());
        }
        app.mon.rx_now = 11e6;
        app.mon.tx_now = 2.7e6;
        app.mon.rx_peak = 12e6;
        app.mon.tx_peak = 4e6;
        app.mon.rx_total = 1_200_000_000;
        app.mon.tx_total = 340_000_000;
        for ms in [14.0, 16.0, 15.0, 90.0, 18.0] {
            app.lat.push(PingMsg::Ok(ms));
        }
        app.test.phase = Phase::Download;
        app.test.live = 87.4;
        app.test.progress = 0.68;
        app.test.ping = Some(14.0);
        app.cfg.cap_gb = 500;
        let t = util::today();
        for d in 0..40 {
            app.usage.days.insert(t - d, (3_000_000_000 + d as u64 * 90_000_000, 600_000_000 + d as u64 * 20_000_000));
        }
        app.conns.all = vec![
            conn("tcp", "192.168.1.24", 43210, "142.250.1.1", 443, "ESTABLISHED", Some((2145, "firefox"))),
            conn("tcp", "0.0.0.0", 22, "0.0.0.0", 0, "LISTEN", Some((900, "sshd"))),
            conn("tcp", "0.0.0.0", 23, "0.0.0.0", 0, "LISTEN", Some((901, "telnetd"))),
            conn("tcp", "127.0.0.1", 5432, "0.0.0.0", 0, "LISTEN", Some((902, "postgres"))),
            conn("udp", "0.0.0.0", 5353, "0.0.0.0", 0, "UNCONN", None),
        ];
        app.procs.rows = vec![
            ProcRow { name: "firefox".into(), pid: 2145, rx: 4e6, tx: 3e5, rx_total: 900_000_000, tx_total: 50_000_000, conns: 12 },
            ProcRow { name: "curl".into(), pid: 7, rx: 0.0, tx: 0.0, rx_total: 1000, tx_total: 10, conns: 0 },
        ];
        let mut mk = |ip: &str, mac: &str, f: &dyn Fn(&mut Device)| {
            let mut d = Device::blank(ip.parse().unwrap(), mac.to_string());
            d.online = true;
            d.first_seen = util::local_now() - 86_400 * 3;
            d.last_seen = util::local_now();
            f(&mut d);
            app.devs.list.push(d);
        };
        mk("192.168.1.1", "28:6f:b9:00:00:01", &|d| {
            d.is_gateway = true;
            d.vendor = "Acme Corp".into();
            d.kind = "Router".into();
        });
        mk("192.168.1.24", "aa:bb:cc:00:00:24", &|d| d.is_me = true);
        mk("192.168.1.31", "da:a1:19:00:00:31", &|d| {
            d.vendor = "Private / random MAC".into();
            d.new_until = Some(Instant::now() + Duration::from_secs(60));
        });
        mk("192.168.1.40", "3c:22:fb:00:00:40", &|d| {
            d.friendly = "Living-Room-TV".into();
            d.kind = "TV / media player".into();
            d.model = "Chromecast".into();
            d.nick = "Lounge TV".into();
            d.note = "bought 2024".into();
        });
        mk("192.168.1.52", "b8:27:eb:00:00:52", &|d| d.online = false);
        let mac = "3c:22:fb:00:00:40".to_string();
        let now = util::local_now();
        app.devs.test_intervals(&mac, vec![(now - 3600 * 12, now - 3600 * 6), (now - 3600, 0)]);
        app.wifi.iface = Some("wlan0".into());
        app.wifi.info = Some(WifiInfo {
            iface: "wlan0".into(),
            ssid: Some("Home Net".into()),
            bssid: Some("aa:bb:cc:dd:ee:ff".into()),
            freq_mhz: Some(5180),
            signal_dbm: Some(-52),
            tx_mbps: Some(780.0),
            rx_mbps: Some(866.7),
        });
        for i in 0..100 {
            app.wifi.sig_hist.push_back(-55.0 + 8.0 * ((i as f64) / 7.0).sin());
        }
        app.wifi.aps = parse_nmcli("*:Home Net:AA\\:BB\\:CC\\:DD\\:EE\\:FF:36:5180 MHz:540 Mbit/s:78:WPA2\n :Cafe:11\\:22\\:33\\:44\\:55\\:66:1:2412 MHz:130 Mbit/s:41:WPA1 WPA2\n :Neighbor:11\\:22\\:33\\:44\\:55\\:67:1:2412 MHz:130 Mbit/s:35:WPA2\n :Printer:11\\:22\\:33\\:44\\:55\\:68:6:2437 MHz:54 Mbit/s:30:\n");
        let quiet = Config { bell: false, sound: false, ..Config::default() };
        app.alerts.push(&quiet, Level::Warn, "High latency: 230 ms (limit 100 ms)");
        app.alerts.push(&quiet, Level::Info, "Connection restored");

        // tools
        app.tools.public = Some(PublicInfo {
            v4: Some(TraceInfo { ip: "203.0.113.9".into(), loc: "DE".into(), colo: "FRA".into(), warp: false }),
            v6: None,
            meta: Some(MetaInfo { ip: "203.0.113.9".into(), asn: "64500".into(), org: "Example ISP".into(), country: "DE".into(), city: "Berlin".into(), region: "Berlin".into(), colo: "FRA".into() }),
            local_v6: vec!["2001:db8::1 (eth0)".into()],
            v6_reachable: Some(false),
            vpn_ifaces: vec![],
        });
        app.tools.leak = Some(LeakResult {
            rows: vec![LeakRow { resolver: "192.168.1.1".parse().unwrap(), label: "configured".into(), egress: Some("203.0.113.53".parse().unwrap()), host: None, geo: None }],
            verdict: "Your DNS queries are answered through Example ISP.".into(),
            bad: false,
        });
        for (n, ms) in [("Cloudflare", 12.0), ("Google", 18.0), ("system 8.8.8.8", 20.0)] {
            app.tools.apply(ToolMsg::DnsRow(dns::BenchRow { name: n.into(), ip: "1.1.1.1".parse().unwrap(), system: n.starts_with("system"), first_ms: Some(ms * 2.0), repeat_ms: Some(ms), ok: 16, total: 16 }));
        }
        for (n, a, ms) in [(1, "192.168.1.1", 1.2), (2, "10.64.0.1", 8.5), (3, "62.155.1.1", 140.0)] {
            tools::trace::apply(&mut app.tools.hops, HopUpdate { n, addr: Some(a.into()), rtts: vec![ms], timeouts: 0 });
        }
        app.tools.hops.push(Hop { n: 4, addr: None, rtts: vec![], timeouts: 2 });
        app.tools.apply(ToolMsg::PortOpen(22, Some("SSH-2.0-OpenSSH_9.6".into())));
        app.tools.apply(ToolMsg::PortOpen(80, None));
        app.tools.apply(ToolMsg::PortOpen(23, None));
        app.tools.port_progress = (96, 96);
        app.tools.port_shown_target = Some("192.168.1.1".parse().unwrap());
        for m in [
            tools::bloat::BloatMsg::Phase(BloatPhase::Idle),
            tools::bloat::BloatMsg::Sample(BloatPhase::Idle, 14.0),
            tools::bloat::BloatMsg::Sample(BloatPhase::Download, 180.0),
            tools::bloat::BloatMsg::Sample(BloatPhase::Upload, 320.0),
            tools::bloat::BloatMsg::Summary { idle: 14.0, down: 180.0, up: 320.0, down_p95: 260.0, up_p95: 400.0 },
            tools::bloat::BloatMsg::Finished,
        ] {
            app.tools.apply(ToolMsg::Bloat(m));
        }
        app.tools.apply(ToolMsg::Router(Box::new(RouterInfo {
            friendly: "HomeRouter".into(),
            manufacturer: "Acme".into(),
            model: "AX1".into(),
            ext_ip: Some("203.0.113.9".into()),
            status: Some("Connected".into()),
            uptime: Some(200_000),
            bytes_rx: Some(5_000_000_000),
            bytes_tx: Some(900_000_000),
            rate_down: Some(100_000_000),
            rate_up: Some(40_000_000),
            mappings: vec![PortMap { ext_port: 51413, proto: "TCP".into(), internal: "192.168.1.24".into(), int_port: 51413, desc: "Transmission".into(), enabled: true }],
            reboot: Some(("http://192.168.1.1/ctl".into(), "urn:x".into())),
            ..Default::default()
        })));
        app
    }

    fn render(app: &App, w: u16, h: u16) -> String {
        let area = Rect::new(0, 0, w, h);
        let mut buf = Buffer::empty(area);
        ui::render(&mut buf, area, app);
        dump(&buf)
    }

    #[test]
    fn every_view_and_tool_renders_at_every_size_and_theme() {
        let mut app = fake_app();
        for theme in 0..THEMES.len() {
            app.cfg.theme = theme;
            for braille in [true, false] {
                app.cfg.braille = braille;
                for view in View::ALL {
                    app.view = view;
                    for tool in 0..Tool::ALL.len() {
                        app.tools.sel = tool;
                        for (w, h) in [(68, 20), (80, 24), (100, 30), (120, 40), (160, 50), (220, 60), (40, 10), (24, 3), (12, 1)] {
                            let _ = render(&app, w, h);
                        }
                    }
                }
            }
        }
        // every modal and sub-mode too
        app.view = View::Wifi;
        app.wifi.meter = true;
        let _ = render(&app, 100, 30);
        app.wifi.meter = false;
        app.wifi.show_events = true;
        let _ = render(&app, 100, 30);
        app.cfg.gauge = true;
        app.view = View::SpeedTest;
        let _ = render(&app, 100, 32);
        app.input = Some(Input { title: "x".into(), text: "abc".into(), original: String::new(), purpose: InputPurpose::TraceTarget });
        let _ = render(&app, 100, 30);
        app.input = None;
        app.popup = Some(Popup::Qr { ssid: "Home".into(), password: "secret".into(), matrix: qr::matrix("WIFI:T:WPA;S:Home;P:secret;;").unwrap(), reveal: true, note: None });
        let _ = render(&app, 100, 40);
        let _ = render(&app, 70, 22);
    }

    #[test]
    fn views_show_their_content() {
        let mut app = fake_app();
        let expect = [
            (View::Dashboard, "DOWNLOAD"),
            (View::SpeedTest, "SPEEDTEST"),
            (View::Connections, "firefox"),
            (View::Processes, "firefox (2145)"),
            (View::Devices, "Lounge TV"),
            (View::Wifi, "Home Net"),
            (View::Tools, "Public IP"),
            (View::Usage, "DATA USAGE"),
            (View::Settings, "THRESHOLDS"),
        ];
        for (view, text) in expect {
            app.view = view;
            let out = render(&app, 120, 38);
            assert!(out.contains(text), "{view:?} should contain {text:?}\n{out}");
        }
        let tool_text = [
            "203.0.113.9", "Example ISP", "Cloudflare", "62.155.1.1", "OpenSSH", "GRADE", "telnetd", "HomeRouter",
        ];
        app.view = View::Tools;
        for (i, text) in tool_text.iter().enumerate() {
            app.tools.sel = i;
            let out = render(&app, 130, 40);
            assert!(out.contains(text), "tool {i} should contain {text:?}\n{out}");
        }
    }

    #[test]
    fn compact_layout_replaces_the_ui_on_small_terminals() {
        let app = fake_app();
        let out = render(&app, 50, 8);
        assert!(out.contains("NETSPEED") && out.contains("Mbps"));
        let one = render(&app, 30, 1);
        assert!(one.contains("▼"));
        let mut forced = fake_app();
        forced.cfg.layout = 1;
        assert!(render(&forced, 140, 40).contains("NETSPEED"));
    }

    #[test]
    fn ultrawide_dashboard_gets_a_latency_panel() {
        let app = fake_app();
        let out = render(&app, 200, 40);
        assert!(out.contains("LATENCY"));
        assert!(!render(&app, 120, 40).contains("LATENCY"));
    }

    #[test]
    fn search_filters_tables_live_and_escape_restores() {
        let mut app = fake_app();
        app.view = View::Connections;
        app.on_key(KeyCode::Char('/'), KeyModifiers::NONE);
        for ch in "sshd".chars() {
            app.on_key(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert_eq!(app.conns.visible().len(), 1);
        app.on_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.input.is_none() && app.conns.query == "sshd");
        app.on_key(KeyCode::Char('/'), KeyModifiers::NONE);
        app.on_key(KeyCode::Char('x'), KeyModifiers::NONE);
        assert_eq!(app.conns.visible().len(), 0);
        app.on_key(KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(app.conns.query, "sshd");
        assert!(!app.quit, "Esc closes the box instead of quitting");
        app.on_key(KeyCode::Char('o'), KeyModifiers::NONE);
        assert_eq!(app.conns.sort, 1);
    }

    #[test]
    fn nicknames_and_notes_are_editable() {
        let mut app = fake_app();
        app.view = View::Devices;
        app.devs.sel = app.devs.visible().iter().position(|&i| app.devs.list[i].ip.to_string() == "192.168.1.31").unwrap();
        app.on_key(KeyCode::Char('n'), KeyModifiers::NONE);
        for ch in "Guest phone".chars() {
            app.on_key(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        app.on_key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.devs.selected().unwrap().nick, "Guest phone");
        assert!(render(&app, 120, 38).contains("Guest phone"));
    }

    #[test]
    fn enter_opens_the_connection_popup_and_esc_closes_it() {
        let mut app = fake_app();
        app.view = View::Connections;
        app.on_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(app.popup, Some(Popup::Conn(_))));
        let out = render(&app, 110, 34);
        assert!(out.contains("Connection details") && out.contains("142.250.1.1"), "{out}");
        app.on_key(KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.popup.is_none() && !app.quit);
    }

    #[test]
    fn router_reboot_needs_the_confirmation_word() {
        let mut app = fake_app();
        app.view = View::Tools;
        app.tools.sel = 7;
        app.on_key(KeyCode::Char('b'), KeyModifiers::NONE);
        assert!(matches!(app.input.as_ref().map(|i| &i.purpose), Some(InputPurpose::RebootConfirm)));
        for ch in "nope".chars() {
            app.on_key(KeyCode::Char(ch), KeyModifiers::NONE);
        }
        app.on_key(KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.tools.reboot_note.as_deref().unwrap_or("").contains("cancelled"));
    }

    #[test]
    fn port_scan_from_the_devices_tab_refuses_public_targets_and_jumps_to_tools() {
        let mut app = fake_app();
        app.view = View::Devices;
        app.devs.sel = 0;
        app.on_key(KeyCode::Char('p'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Tools);
        assert_eq!(app.tools.tool(), Tool::Ports);
        assert_eq!(app.tools.port_target, "192.168.1.1");
    }

    #[test]
    fn number_keys_tabs_and_mouse_clicks_navigate() {
        let mut app = fake_app();
        app.on_key(KeyCode::Char('4'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Processes);
        app.on_key(KeyCode::Char('9'), KeyModifiers::NONE);
        assert_eq!(app.view, View::Settings);
        app.on_key(KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.view, View::Dashboard);
        app.on_key(KeyCode::BackTab, KeyModifiers::NONE);
        assert_eq!(app.view, View::Settings);
        // click the "Devices" tab (hit boxes are filled while drawing)
        app.view = View::Dashboard;
        let _ = render(&app, 120, 38);
        let rect = app.hits.borrow().tabs.iter().find(|(_, v)| *v == View::Devices).map(|t| t.0).unwrap();
        app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: rect.x + 1, row: rect.y, modifiers: KeyModifiers::NONE });
        assert_eq!(app.view, View::Devices);
        // double-click a connection row opens the details popup
        app.view = View::Connections;
        let _ = render(&app, 120, 38);
        let row = app.hits.borrow().rows.first().map(|r| r.0).unwrap();
        for _ in 0..2 {
            app.on_mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: row.x + 3, row: row.y, modifiers: KeyModifiers::NONE });
        }
        assert!(matches!(app.popup, Some(Popup::Conn(_))));
    }

    #[test]
    fn settings_adjust_and_clamp() {
        let mut app = fake_app();
        app.view = View::Settings;
        app.settings_sel = 6;
        for _ in 0..3 {
            app.adjust_setting(1);
        }
        assert_eq!(app.cfg.ping_warn_ms, 130);
        app.settings_sel = 11;
        for _ in 0..40 {
            app.adjust_setting(1);
        }
        assert_eq!(app.cfg.reset_day, 28);
        app.settings_sel = 3;
        app.adjust_setting(1);
        assert_eq!(app.cfg.layout, 1);
        app.cfg.sound = false;
        app.settings_sel = 15;
        let before = app.cfg.rdns;
        app.adjust_setting(1);
        assert_ne!(before, app.cfg.rdns);
    }

    #[test]
    fn dump_for_eyeballing() {
        let mut app = fake_app();
        app.cfg.geoip = true;
        for view in View::ALL {
            app.view = view;
            if view == View::Tools {
                for t in 0..Tool::ALL.len() {
                    app.tools.sel = t;
                    println!("===== Tools/{:?} =====\n{}", Tool::ALL[t], render(&app, 112, 32));
                }
            } else {
                println!("===== {view:?} =====\n{}", render(&app, 112, 32));
            }
        }
        app.view = View::Wifi;
        app.wifi.meter = true;
        println!("===== Wifi meter =====\n{}", render(&app, 100, 30));
        app.wifi.meter = false;
        app.wifi.show_events = true;
        println!("===== Wifi events =====\n{}", render(&app, 100, 20));
        app.view = View::SpeedTest;
        app.cfg.gauge = true;
        println!("===== Speed gauge =====\n{}", render(&app, 100, 34));
        app.view = View::Connections;
        app.popup = Some(Popup::Conn(Box::new(ConnDetails { conn: app.conns.all[0].clone(), exe: Some("/usr/lib/firefox/firefox".into()), cmdline: Some("firefox --new-window".into()) })));
        println!("===== Conn popup =====\n{}", render(&app, 100, 30));
        app.popup = Some(Popup::Qr { ssid: "Home Net".into(), password: "secret123".into(), matrix: qr::matrix(&qr::wifi_payload("Home Net", "secret123")).unwrap(), reveal: false, note: None });
        app.view = View::Wifi;
        println!("===== QR =====\n{}", render(&app, 100, 34));
        app.popup = None;
        app.view = View::Dashboard;
        println!("===== Compact =====\n{}", render(&app, 60, 8));
        println!("===== Ultrawide =====\n{}", render(&app, 200, 34));
    }
}
