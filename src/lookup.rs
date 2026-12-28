//! Background reverse-DNS and GeoIP lookups with a cache. GeoIP uses
//! ipwho.is and is only used when the user enables it in Settings.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::util::{data_dir, is_private_ip, json_field, run_cmd};

#[derive(Clone, Debug, PartialEq)]
pub struct Geo {
    pub cc: String,
    pub country: String,
    pub city: String,
    pub org: String,
}

#[derive(Clone, Debug, Default)]
pub struct Info {
    pub host: Option<String>,
    pub geo: Option<Geo>,
}

#[derive(Default)]
struct Cache {
    host: HashMap<IpAddr, Option<String>>,
    geo: HashMap<IpAddr, Option<Geo>>,
    asked_host: HashSet<IpAddr>,
    asked_geo: HashSet<IpAddr>,
}

#[derive(Clone)]
pub struct Lookup {
    cache: Arc<Mutex<Cache>>,
    tx: SyncSender<(IpAddr, bool, bool)>,
}

pub fn parse_geo(json: &str) -> Option<Geo> {
    if json_field(json, "success").as_deref() == Some("false") {
        return None;
    }
    let cc = json_field(json, "country_code")?;
    Some(Geo {
        cc,
        country: json_field(json, "country").unwrap_or_default(),
        city: json_field(json, "city").unwrap_or_default(),
        org: json_field(json, "org").or_else(|| json_field(json, "isp")).unwrap_or_default(),
    })
}

fn geo_path() -> std::path::PathBuf {
    data_dir().join("geo.tsv")
}

pub fn rdns(ip: IpAddr) -> Option<String> {
    let out = run_cmd("getent", &["hosts", &ip.to_string()])?;
    out.split_whitespace().nth(1).map(|s| s.trim_end_matches('.').to_string())
}

pub fn fetch_geo(ip: IpAddr) -> Option<Geo> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(4)).user_agent("netspeed").build();
    let body = agent.get(&format!("https://ipwho.is/{ip}")).call().ok()?.into_string().ok()?;
    parse_geo(&body)
}

impl Lookup {
    pub fn new() -> Self {
        let mut cache = Cache::default();
        if let Ok(t) = fs::read_to_string(geo_path()) {
            for l in t.lines() {
                let f: Vec<&str> = l.split('\t').collect();
                if let (Some(ip), true) = (f.first().and_then(|s| s.parse::<IpAddr>().ok()), f.len() >= 5) {
                    cache.geo.insert(ip, Some(Geo { cc: f[1].into(), country: f[2].into(), city: f[3].into(), org: f[4].into() }));
                    cache.asked_geo.insert(ip);
                }
            }
        }
        let cache = Arc::new(Mutex::new(cache));
        let (tx, rx) = sync_channel::<(IpAddr, bool, bool)>(256);
        let worker = cache.clone();
        thread::spawn(move || {
            while let Ok((ip, want_host, want_geo)) = rx.recv() {
                if want_host {
                    let h = rdns(ip);
                    worker.lock().unwrap().host.insert(ip, h);
                }
                if want_geo {
                    let g = fetch_geo(ip);
                    if let Some(g) = &g {
                        let _ = fs::create_dir_all(data_dir());
                        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(geo_path()) {
                            let _ = writeln!(f, "{ip}\t{}\t{}\t{}\t{}", g.cc, g.country, g.city, g.org);
                        }
                    }
                    worker.lock().unwrap().geo.insert(ip, g);
                    thread::sleep(Duration::from_millis(800)); // be polite to the free service
                }
            }
        });
        Lookup { cache, tx }
    }

    /// Queue lookups that have not been asked for yet (cheap to call every frame).
    pub fn request(&self, ip: IpAddr, want_host: bool, want_geo: bool) {
        let mut c = self.cache.lock().unwrap();
        let host = want_host && c.asked_host.insert(ip);
        let geo = want_geo && !is_private_ip(&ip) && c.asked_geo.insert(ip);
        drop(c);
        if host || geo {
            let _ = self.tx.try_send((ip, host, geo));
        }
    }

    pub fn get(&self, ip: IpAddr) -> Info {
        let c = self.cache.lock().unwrap();
        Info { host: c.host.get(&ip).cloned().flatten(), geo: c.geo.get(&ip).cloned().flatten() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipwho_json() {
        let j = r#"{"ip":"1.1.1.1","success":true,"type":"IPv4","country":"Australia","country_code":"AU","region":"Queensland","city":"South Brisbane","flag":{"emoji":"x"},"connection":{"asn":13335,"org":"Cloudflare, Inc.","isp":"Cloudflare, Inc."}}"#;
        let g = parse_geo(j).unwrap();
        assert_eq!((g.cc.as_str(), g.country.as_str(), g.city.as_str()), ("AU", "Australia", "South Brisbane"));
        assert_eq!(g.org, "Cloudflare, Inc.");
        assert!(parse_geo(r#"{"success":false,"message":"Invalid IP"}"#).is_none());
    }
}
