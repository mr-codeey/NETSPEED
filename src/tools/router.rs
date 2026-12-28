//! Router information over UPnP IGD (no login needed, if UPnP is enabled on
//! the router): WAN address, uptime, traffic counters and the port forwards.

use std::time::Duration;

use crate::discovery::{http_get, parse_upnp_desc, ssdp_search};
use crate::util::xml_tag;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortMap {
    pub ext_port: u16,
    pub proto: String,
    pub internal: String,
    pub int_port: u16,
    pub desc: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default)]
pub struct RouterInfo {
    pub location: String,
    pub friendly: String,
    pub manufacturer: String,
    pub model: String,
    pub ext_ip: Option<String>,
    pub status: Option<String>,
    pub uptime: Option<u64>,
    pub bytes_rx: Option<u64>,
    pub bytes_tx: Option<u64>,
    pub rate_down: Option<u64>,
    pub rate_up: Option<u64>,
    pub mappings: Vec<PortMap>,
    /// (control URL, service type) of a service that advertises a `Reboot` action
    pub reboot: Option<(String, String)>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    pub stype: String,
    pub control: String,
    pub scpd: String,
}

pub fn parse_services(xml: &str) -> Vec<Service> {
    xml.split("<service>")
        .skip(1)
        .filter_map(|chunk| {
            let chunk = chunk.split("</service>").next()?;
            Some(Service {
                stype: xml_tag(chunk, "serviceType")?,
                control: xml_tag(chunk, "controlURL")?,
                scpd: xml_tag(chunk, "SCPDURL").unwrap_or_default(),
            })
        })
        .collect()
}

pub fn join_url(location: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        return path.to_string();
    }
    let scheme_end = location.find("://").map(|i| i + 3).unwrap_or(0);
    let host_end = location[scheme_end..].find('/').map(|i| i + scheme_end).unwrap_or(location.len());
    format!("{}/{}", &location[..host_end], path.trim_start_matches('/'))
}

pub fn soap_envelope(stype: &str, action: &str, args: &[(&str, &str)]) -> String {
    let args: String = args.iter().map(|(k, v)| format!("<{k}>{v}</{k}>")).collect();
    format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{stype}\">{args}</u:{action}></s:Body></s:Envelope>"
    )
}

pub fn soap_call(control_url: &str, stype: &str, action: &str, args: &[(&str, &str)]) -> Result<String, String> {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(4)).build();
    let res = agent
        .post(control_url)
        .set("Content-Type", "text/xml; charset=\"utf-8\"")
        .set("SOAPAction", &format!("\"{stype}#{action}\""))
        .send_string(&soap_envelope(stype, action, args));
    match res {
        Ok(r) => r.into_string().map_err(|e| e.to_string()),
        Err(ureq::Error::Status(code, r)) => {
            let body = r.into_string().unwrap_or_default();
            Err(format!("{code} {}", xml_tag(&body, "errorDescription").unwrap_or_default()).trim().to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

fn num(s: Option<String>) -> Option<u64> {
    s.and_then(|v| v.trim().parse().ok())
}

pub fn gather() -> RouterInfo {
    let mut info = RouterInfo::default();
    let found = ssdp_search("urn:schemas-upnp-org:device:InternetGatewayDevice:1", Duration::from_millis(1800));
    let Some((_, reply)) = found.into_iter().next() else {
        info.note = Some("No UPnP router answered. UPnP may be switched off on your router.".into());
        return info;
    };
    info.location = reply.location.clone();
    let Some(xml) = http_get(&reply.location, 3) else {
        info.note = Some("The router did not return its description.".into());
        return info;
    };
    let d = parse_upnp_desc(&xml);
    info.friendly = d.friendly;
    info.manufacturer = d.manufacturer;
    info.model = d.model;
    let services = parse_services(&xml);
    let wan = services.iter().find(|s| s.stype.contains("WANIPConnection") || s.stype.contains("WANPPPConnection"));
    let common = services.iter().find(|s| s.stype.contains("WANCommonInterfaceConfig"));

    if let Some(s) = wan {
        let url = join_url(&reply.location, &s.control);
        if let Ok(r) = soap_call(&url, &s.stype, "GetStatusInfo", &[]) {
            info.status = xml_tag(&r, "NewConnectionStatus");
            info.uptime = num(xml_tag(&r, "NewUptime"));
        }
        if let Ok(r) = soap_call(&url, &s.stype, "GetExternalIPAddress", &[]) {
            info.ext_ip = xml_tag(&r, "NewExternalIPAddress");
        }
        for i in 0..64 {
            let idx = i.to_string();
            let Ok(r) = soap_call(&url, &s.stype, "GetGenericPortMappingEntry", &[("NewPortMappingIndex", idx.as_str())]) else { break };
            info.mappings.push(PortMap {
                ext_port: num(xml_tag(&r, "NewExternalPort")).unwrap_or(0) as u16,
                proto: xml_tag(&r, "NewProtocol").unwrap_or_default(),
                internal: xml_tag(&r, "NewInternalClient").unwrap_or_default(),
                int_port: num(xml_tag(&r, "NewInternalPort")).unwrap_or(0) as u16,
                desc: xml_tag(&r, "NewPortMappingDescription").unwrap_or_default(),
                enabled: xml_tag(&r, "NewEnabled").map_or(true, |e| e.trim() != "0"),
            });
        }
    }
    if let Some(s) = common {
        let url = join_url(&reply.location, &s.control);
        info.bytes_rx = soap_call(&url, &s.stype, "GetTotalBytesReceived", &[]).ok().and_then(|r| num(xml_tag(&r, "NewTotalBytesReceived")));
        info.bytes_tx = soap_call(&url, &s.stype, "GetTotalBytesSent", &[]).ok().and_then(|r| num(xml_tag(&r, "NewTotalBytesSent")));
        if let Ok(r) = soap_call(&url, &s.stype, "GetCommonLinkProperties", &[]) {
            info.rate_down = num(xml_tag(&r, "NewLayer1DownstreamMaxBitRate"));
            info.rate_up = num(xml_tag(&r, "NewLayer1UpstreamMaxBitRate"));
        }
    }
    // Only offer a reboot when the router itself says it supports one.
    for s in services.iter().take(14) {
        if s.scpd.is_empty() {
            continue;
        }
        if http_get(&join_url(&reply.location, &s.scpd), 2).map_or(false, |x| x.contains("<name>Reboot</name>")) {
            info.reboot = Some((join_url(&reply.location, &s.control), s.stype.clone()));
            break;
        }
    }
    if info.ext_ip.is_none() && info.status.is_none() && common.is_none() {
        info.note = Some("The router answered but exposes no WAN information over UPnP.".into());
    }
    info
}

pub fn reboot(control_url: &str, stype: &str) -> Result<String, String> {
    soap_call(control_url, stype, "Reboot", &[]).map(|_| "Reboot command accepted by the router.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: &str = "<root><device><serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>/ctl/IPConn</controlURL><SCPDURL>/IPConn.xml</SCPDURL></service><service><serviceType>urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1</serviceType><controlURL>http://192.168.1.1:5000/ctl/Common</controlURL><SCPDURL>/Common.xml</SCPDURL></service></serviceList></device></root>";

    #[test]
    fn parses_service_list_and_urls() {
        let s = parse_services(DESC);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].control, "/ctl/IPConn");
        assert_eq!(join_url("http://192.168.1.1:49152/rootDesc.xml", &s[0].control), "http://192.168.1.1:49152/ctl/IPConn");
        assert_eq!(join_url("http://192.168.1.1:49152/rootDesc.xml", &s[1].control), "http://192.168.1.1:5000/ctl/Common");
        assert_eq!(join_url("http://gw", "x.xml"), "http://gw/x.xml");
    }

    #[test]
    fn builds_a_soap_envelope() {
        let e = soap_envelope("urn:x:service:WANIPConnection:1", "GetGenericPortMappingEntry", &[("NewPortMappingIndex", "3")]);
        assert!(e.contains("<u:GetGenericPortMappingEntry xmlns:u=\"urn:x:service:WANIPConnection:1\">"));
        assert!(e.contains("<NewPortMappingIndex>3</NewPortMappingIndex>"));
        assert!(e.ends_with("</u:GetGenericPortMappingEntry></s:Body></s:Envelope>"));
    }

    #[test]
    fn reads_a_status_response() {
        let r = "<s:Envelope><s:Body><u:GetStatusInfoResponse><NewConnectionStatus>Connected</NewConnectionStatus><NewLastConnectionError>ERROR_NONE</NewLastConnectionError><NewUptime>86400</NewUptime></u:GetStatusInfoResponse></s:Body></s:Envelope>";
        assert_eq!(xml_tag(r, "NewConnectionStatus").as_deref(), Some("Connected"));
        assert_eq!(num(xml_tag(r, "NewUptime")), Some(86400));
    }
}
