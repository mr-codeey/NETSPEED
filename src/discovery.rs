//! Friendly device names and types from mDNS (Bonjour/Avahi) and UPnP (SSDP).

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::dns::{self, Message, RData};
use crate::util::xml_tag;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub ip: Option<Ipv4Addr>,
    pub name: String,
    pub kind: String,
    pub model: String,
    pub services: Vec<String>,
}

/// Guess a device type from a service name or UPnP device type.
pub fn classify(s: &str) -> Option<&'static str> {
    let s = s.to_lowercase();
    let table: [(&[&str], &str); 8] = [
        (&["internetgateway", "wanconnection"], "Router"),
        (&["printer", "ipp", "pdl-datastream", "scanner"], "Printer"),
        (&["googlecast", "airplay", "raop", "mediarenderer", "dial", "roku", "androidtv"], "TV / media player"),
        (&["spotify", "sonos", "speaker"], "Speaker"),
        (&["homekit", "hap", "matter", "hue", "zigbee"], "Smart home"),
        (&["smb", "afpovertcp", "nfs", "mediaserver", "nas", "webdav"], "File / media server"),
        (&["workstation", "companion-link", "sftp-ssh", "device-info", "rdlink"], "Computer"),
        (&["ssh"], "Computer"),
    ];
    table.iter().find(|(keys, _)| keys.iter().any(|k| s.contains(k))).map(|(_, kind)| *kind)
}

/// "_googlecast._tcp.local" -> "googlecast"
fn service_label(name: &str) -> String {
    name.trim_start_matches('_').split("._").next().unwrap_or(name).to_string()
}

const MDNS_SERVICES: [&str; 18] = [
    "_services._dns-sd._udp.local", "_googlecast._tcp.local", "_airplay._tcp.local", "_raop._tcp.local",
    "_ipp._tcp.local", "_printer._tcp.local", "_http._tcp.local", "_smb._tcp.local", "_ssh._tcp.local",
    "_spotify-connect._tcp.local", "_hap._tcp.local", "_homekit._tcp.local", "_workstation._tcp.local",
    "_device-info._tcp.local", "_companion-link._tcp.local", "_sftp-ssh._tcp.local", "_afpovertcp._tcp.local",
    "_nfs._tcp.local",
];

/// Fold one mDNS response into the per-device table.
pub fn absorb_mdns(found: &mut HashMap<Ipv4Addr, Found>, msg: &Message, src: Ipv4Addr) {
    let f = found.entry(src).or_insert_with(|| Found { ip: Some(src), ..Default::default() });
    for rr in msg.all() {
        match &rr.data {
            RData::Ptr(inst) if rr.name.starts_with('_') && !rr.name.starts_with("_services") => {
                let svc = service_label(&rr.name);
                if !f.services.contains(&svc) {
                    f.services.push(svc);
                }
                if f.name.is_empty() {
                    f.name = inst.split("._").next().unwrap_or(inst).to_string();
                }
            }
            RData::Srv { target, .. } => {
                let host = target.trim_end_matches(".local").to_string();
                if !host.is_empty() {
                    f.name = host;
                }
            }
            RData::A(a) if *a == src && rr.name.ends_with(".local") && !rr.name.starts_with('_') => {
                f.name = rr.name.trim_end_matches(".local").to_string();
            }
            RData::Txt(items) => {
                for t in items {
                    if let Some(m) = t.strip_prefix("model=").or_else(|| t.strip_prefix("md=")) {
                        f.model = m.to_string();
                    }
                }
            }
            _ => {}
        }
    }
}

fn finish_kinds(found: &mut HashMap<Ipv4Addr, Found>) {
    for f in found.values_mut() {
        f.kind = f.services.iter().find_map(|s| classify(s)).unwrap_or("").to_string();
    }
    found.retain(|_, f| !f.services.is_empty() || !f.name.is_empty());
}

pub fn mdns_scan(wait: Duration) -> HashMap<Ipv4Addr, Found> {
    let mut found = HashMap::new();
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return found };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(150)));
    let dest: SocketAddr = "224.0.0.251:5353".parse().unwrap();
    for name in MDNS_SERVICES {
        // class IN with the "unicast response" bit so replies come straight back to us
        let q = dns::build_query(0, name, dns::TYPE_PTR, 0x8001, false);
        let _ = sock.send_to(&q, dest);
    }
    let end = Instant::now() + wait;
    let mut buf = [0u8; 4096];
    while Instant::now() < end {
        if let Ok((n, SocketAddr::V4(from))) = sock.recv_from(&mut buf) {
            if let Some(m) = dns::parse_message(&buf[..n]) {
                absorb_mdns(&mut found, &m, *from.ip());
            }
        }
    }
    finish_kinds(&mut found);
    found
}

#[derive(Debug, Default, PartialEq)]
pub struct SsdpReply {
    pub location: String,
    pub server: String,
    pub st: String,
}

pub fn parse_ssdp(text: &str) -> Option<SsdpReply> {
    let mut r = SsdpReply::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        match k.trim().to_ascii_lowercase().as_str() {
            "location" => r.location = v.trim().to_string(),
            "server" => r.server = v.trim().to_string(),
            "st" | "nt" => r.st = v.trim().to_string(),
            _ => {}
        }
    }
    (!r.location.is_empty()).then_some(r)
}

pub fn ssdp_search(st: &str, wait: Duration) -> Vec<(Ipv4Addr, SsdpReply)> {
    let mut out = Vec::new();
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return out };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(150)));
    let req = format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {st}\r\n\r\n");
    let _ = sock.send_to(req.as_bytes(), "239.255.255.250:1900");
    let end = Instant::now() + wait;
    let mut buf = [0u8; 4096];
    while Instant::now() < end {
        if let Ok((n, SocketAddr::V4(from))) = sock.recv_from(&mut buf) {
            if let Some(r) = parse_ssdp(&String::from_utf8_lossy(&buf[..n])) {
                if !out.iter().any(|(ip, o): &(Ipv4Addr, SsdpReply)| ip == from.ip() && o.location == r.location) {
                    out.push((*from.ip(), r));
                }
            }
        }
    }
    out
}

#[derive(Debug, Default, PartialEq)]
pub struct UpnpDesc {
    pub friendly: String,
    pub manufacturer: String,
    pub model: String,
    pub device_type: String,
}

pub fn parse_upnp_desc(xml: &str) -> UpnpDesc {
    UpnpDesc {
        friendly: xml_tag(xml, "friendlyName").unwrap_or_default(),
        manufacturer: xml_tag(xml, "manufacturer").unwrap_or_default(),
        model: xml_tag(xml, "modelName").unwrap_or_default(),
        device_type: xml_tag(xml, "deviceType").unwrap_or_default(),
    }
}

pub fn http_get(url: &str, secs: u64) -> Option<String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(secs)).build();
    agent.get(url).call().ok()?.into_string().ok()
}

pub fn ssdp_scan(wait: Duration) -> HashMap<Ipv4Addr, Found> {
    let replies = ssdp_search("ssdp:all", wait);
    let mut locations: Vec<(Ipv4Addr, String, String)> = Vec::new();
    for (ip, r) in replies {
        if !locations.iter().any(|(i, l, _)| *i == ip && *l == r.location) {
            locations.push((ip, r.location, r.st));
        }
    }
    locations.truncate(24);
    let (tx, rx) = mpsc::channel();
    for (ip, loc, st) in locations {
        let tx = tx.clone();
        thread::spawn(move || {
            let desc = http_get(&loc, 2).map(|x| parse_upnp_desc(&x));
            let _ = tx.send((ip, st, desc));
        });
    }
    drop(tx);
    let mut found: HashMap<Ipv4Addr, Found> = HashMap::new();
    let deadline = Instant::now() + Duration::from_millis(2500);
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok((ip, st, desc)) = rx.recv_timeout(left) else { break };
        let f = found.entry(ip).or_insert_with(|| Found { ip: Some(ip), ..Default::default() });
        if let Some(d) = desc {
            if f.name.is_empty() && !d.friendly.is_empty() {
                f.name = d.friendly.clone();
            }
            if f.model.is_empty() {
                f.model = format!("{} {}", d.manufacturer, d.model).trim().to_string();
            }
            if f.kind.is_empty() {
                f.kind = classify(&d.device_type).or_else(|| classify(&st)).unwrap_or("").to_string();
            }
        } else if f.kind.is_empty() {
            f.kind = classify(&st).unwrap_or("").to_string();
        }
    }
    found.retain(|_, f| !f.name.is_empty() || !f.kind.is_empty() || !f.model.is_empty());
    found
}

/// Run both discoveries at the same time and merge the answers by IP.
pub fn discover() -> HashMap<Ipv4Addr, Found> {
    let m = thread::spawn(|| mdns_scan(Duration::from_millis(1800)));
    let s = thread::spawn(|| ssdp_scan(Duration::from_millis(1800)));
    let mut all = m.join().unwrap_or_default();
    for (ip, u) in s.join().unwrap_or_default() {
        let e = all.entry(ip).or_insert_with(|| Found { ip: Some(ip), ..Default::default() });
        if e.name.is_empty() {
            e.name = u.name;
        }
        if e.kind.is_empty() {
            e.kind = u.kind;
        }
        if e.model.is_empty() {
            e.model = u.model;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::Rr;

    #[test]
    fn classifies_services() {
        assert_eq!(classify("googlecast"), Some("TV / media player"));
        assert_eq!(classify("urn:schemas-upnp-org:device:InternetGatewayDevice:1"), Some("Router"));
        assert_eq!(classify("ipp"), Some("Printer"));
        assert_eq!(classify("http"), None);
        assert_eq!(service_label("_googlecast._tcp.local"), "googlecast");
    }

    #[test]
    fn folds_mdns_records() {
        let src: Ipv4Addr = "192.168.1.40".parse().unwrap();
        let msg = Message {
            answers: vec![Rr { name: "_googlecast._tcp.local".into(), rtype: 12, data: RData::Ptr("Living Room TV._googlecast._tcp.local".into()) }],
            additional: vec![
                Rr { name: "x".into(), rtype: 33, data: RData::Srv { port: 8009, target: "Living-Room-TV.local".into() } },
                Rr { name: "x".into(), rtype: 16, data: RData::Txt(vec!["md=Chromecast Ultra".into(), "ve=05".into()]) },
            ],
            ..Default::default()
        };
        let mut found = HashMap::new();
        absorb_mdns(&mut found, &msg, src);
        finish_kinds(&mut found);
        let f = &found[&src];
        assert_eq!(f.name, "Living-Room-TV");
        assert_eq!(f.model, "Chromecast Ultra");
        assert_eq!(f.kind, "TV / media player");
        assert_eq!(f.services, vec!["googlecast".to_string()]);
    }

    #[test]
    fn parses_ssdp_and_upnp_description() {
        let r = parse_ssdp("HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age=120\r\nLOCATION: http://192.168.1.1:49152/rootDesc.xml\r\nSERVER: Linux UPnP/1.1\r\nST: upnp:rootdevice\r\n\r\n").unwrap();
        assert_eq!(r.location, "http://192.168.1.1:49152/rootDesc.xml");
        assert_eq!(r.st, "upnp:rootdevice");
        let d = parse_upnp_desc("<root><device><deviceType>urn:schemas-upnp-org:device:InternetGatewayDevice:1</deviceType><friendlyName>HomeRouter</friendlyName><manufacturer>Acme</manufacturer><modelName>AX1</modelName></device></root>");
        assert_eq!(d.friendly, "HomeRouter");
        assert_eq!(classify(&d.device_type), Some("Router"));
        assert!(parse_ssdp("junk").is_none());
    }
}
