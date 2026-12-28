//! Well-known port names and a simple risk rating (used by the port scanner,
//! the security audit and the connection list).

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Risk {
    Info,
    Medium,
    High,
}

pub fn service(port: u16) -> Option<&'static str> {
    Some(match port {
        20 | 21 => "ftp",
        22 => "ssh",
        23 => "telnet",
        25 | 587 => "smtp",
        53 => "dns",
        67 | 68 => "dhcp",
        80 => "http",
        110 => "pop3",
        111 => "rpcbind",
        123 => "ntp",
        135 => "msrpc",
        137..=139 => "netbios",
        143 | 993 => "imap",
        161 => "snmp",
        389 => "ldap",
        443 => "https",
        445 => "smb",
        515 => "lpd",
        548 => "afp",
        631 => "ipp",
        853 => "dot",
        873 => "rsync",
        1080 => "socks",
        1194 => "openvpn",
        1433 => "mssql",
        1883 => "mqtt",
        1900 => "ssdp",
        2049 => "nfs",
        2375 | 2376 => "docker",
        3000 => "dev-http",
        3306 => "mysql",
        3389 => "rdp",
        5000 => "upnp/flask",
        5060 => "sip",
        5222 => "xmpp",
        5353 => "mdns",
        5432 => "postgres",
        5555 => "adb",
        5900..=5902 => "vnc",
        6379 => "redis",
        6881 => "bittorrent",
        7000 => "airplay",
        8000 | 8008 | 8080 | 8081 | 8888 => "http-alt",
        8443 => "https-alt",
        9000 => "web/portainer",
        9090 => "web/prometheus",
        9100 => "jetdirect",
        9200 | 9300 => "elasticsearch",
        11211 => "memcached",
        27017 => "mongodb",
        51820 => "wireguard",
        _ => return None,
    })
}

/// Risk of a service being reachable from other machines, with a short reason.
pub fn risk(port: u16) -> (Risk, &'static str) {
    match port {
        23 => (Risk::High, "telnet sends passwords in clear text"),
        21 => (Risk::High, "ftp is unencrypted"),
        445 | 139 | 137 | 138 | 135 => (Risk::High, "Windows file sharing, a common attack target"),
        3389 => (Risk::High, "remote desktop exposed"),
        5900..=5902 => (Risk::High, "VNC remote screen exposed"),
        3306 | 5432 | 1433 | 6379 | 27017 | 11211 | 9200 | 9300 => (Risk::High, "database or cache should not listen on the network"),
        2375 | 2376 => (Risk::High, "Docker API exposed (full control of the machine)"),
        5555 => (Risk::High, "Android debug bridge"),
        161 => (Risk::High, "SNMP often has default community strings"),
        22 => (Risk::Medium, "ssh is fine if keys are used and root login is off"),
        80 | 8000 | 8008 | 8080 | 8081 | 8888 | 3000 | 9000 | 9090 => (Risk::Medium, "web service reachable from the network"),
        111 | 2049 | 873 => (Risk::Medium, "network file service"),
        25 | 110 | 143 => (Risk::Medium, "mail service"),
        631 | 515 | 9100 => (Risk::Medium, "printing service"),
        53 => (Risk::Medium, "DNS server reachable from the network"),
        389 => (Risk::Medium, "directory service"),
        5353 | 1900 | 67 | 68 | 123 => (Risk::Info, "normal local-network discovery / time service"),
        _ => (Risk::Info, "no known issue"),
    }
}

/// Ports tried by the "common" scan mode.
pub const COMMON_PORTS: &[u16] = &[
    20, 21, 22, 23, 25, 53, 67, 80, 81, 110, 111, 123, 135, 137, 138, 139, 143, 161, 389, 443, 445, 465, 515, 548, 554,
    587, 631, 636, 853, 873, 993, 995, 1025, 1080, 1194, 1433, 1521, 1723, 1883, 1900, 2049, 2082, 2375, 2376, 3000,
    3128, 3306, 3389, 4443, 5000, 5060, 5222, 5353, 5432, 5555, 5601, 5672, 5900, 5901, 5984, 6379, 6443, 6667, 7000,
    7547, 8000, 8008, 8009, 8080, 8081, 8123, 8291, 8443, 8554, 8728, 8888, 9000, 9090, 9100, 9200, 9300, 10000,
    11211, 15672, 27017, 32400, 37215, 49152, 49153, 51820, 52869, 55443, 60000,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_risks() {
        assert_eq!(service(443), Some("https"));
        assert_eq!(risk(23).0, Risk::High);
        assert_eq!(risk(22).0, Risk::Medium);
        assert_eq!(risk(40000).0, Risk::Info);
        assert!(COMMON_PORTS.windows(2).all(|w| w[0] < w[1]), "common ports sorted and unique");
    }
}
