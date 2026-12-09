//! Recognises other software that changes how DNS and HTTPS behave: DPI bypass tools such as
//! zapret and GoodbyeDPI, VPN clients, local DNS proxies. Only reads; nothing here is ever changed.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::domain;
use crate::platform::{Adapter, ProcessInfo, Route, ServiceInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ToolKind {
    Zapret,
    GoodbyeDpi,
    ByeDpi,
    SpoofDpi,
    Vpn,
    DnsProxy,
    Warp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    pub kind: ToolKind,
    /// The process or service it was found by.
    pub name: String,
    /// It redirects every DNS query on port 53 (GoodbyeDPI --dns-addr).
    pub redirects_dns: bool,
    /// Host list files named on its command line.
    pub hostlists: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Environment {
    pub tools: Vec<Tool>,
    /// The adapter the default route goes through when it is a VPN or tunnel.
    pub tunnel_default_route: Option<String>,
    /// The system proxy is a program on this computer, so browsers do not use DNS of their own.
    pub local_proxy: Option<String>,
    /// An adapter uses a DNS server on this computer (a local filtering or encrypting proxy).
    pub local_dns: Option<String>,
    /// Hostlists of DPI tools that contain domains of the checked services: (file, domains).
    pub hostlist_overlap: Vec<(String, Vec<String>)>,
}

impl Environment {
    pub fn has(&self, kind: ToolKind) -> bool {
        self.tools.iter().any(|t| t.kind == kind)
    }

    pub fn redirects_dns(&self) -> bool {
        self.tools.iter().any(|t| t.redirects_dns)
    }

    pub fn dpi_tool(&self) -> bool {
        self.tools.iter().any(|t| {
            matches!(
                t.kind,
                ToolKind::Zapret | ToolKind::GoodbyeDpi | ToolKind::ByeDpi | ToolKind::SpoofDpi
            )
        })
    }

    /// The current DNS should be kept and only the services' names routed to the smart DNS.
    pub fn prefers_split(&self) -> bool {
        self.dpi_tool()
            || self.local_dns.is_some()
            || self.has(ToolKind::Warp)
            || self.has(ToolKind::DnsProxy)
    }
}

fn base_name(name: &str) -> String {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    file.strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file)
        .to_ascii_lowercase()
}

const BROWSERS: &[(&str, &str)] = &[
    ("chrome", "Google Chrome"),
    ("msedge", "Microsoft Edge"),
    ("firefox", "Firefox"),
    ("brave", "Brave"),
    ("opera", "Opera"),
    ("vivaldi", "Vivaldi"),
    ("chromium", "Chromium"),
    ("librewolf", "LibreWolf"),
    ("browser", "Yandex Browser"),
];

/// The browsers running now, by name, each once.
pub fn running_browsers(processes: &[ProcessInfo]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for p in processes {
        let name = base_name(&p.name);
        if let Some((_, label)) = BROWSERS.iter().find(|(exe, _)| *exe == name)
            && !found.iter().any(|f| f == label)
        {
            found.push((*label).to_string());
        }
    }
    found
}

const VPN: &[&str] = &[
    "openvpn",
    "openvpn-gui",
    "wireguard",
    "amneziawg",
    "amneziavpn",
    "v2rayn",
    "v2ray",
    "nekoray",
    "nekobox",
    "hiddify",
    "outline",
    "happ",
    "happd",
    "clash",
    "clash-verge",
    "mihomo",
    "sing-box",
    "xray",
    "throne",
    "karing",
    "protonvpn",
    "nordvpn",
    "expressvpn",
    "openconnect",
];
const DNS_PROXY: &[&str] = &[
    "dnscrypt-proxy",
    "adguard",
    "adguardhome",
    "adguardsvc",
    "yogadns",
    "acrylicservice",
    "acrylicui",
    "nextdns",
    "technitium",
    "dnsproxy",
    "stubby",
];

fn classify(name: &str) -> Option<ToolKind> {
    let n = base_name(name);
    match n.as_str() {
        "winws" | "winws2" | "nfqws" | "tpws" | "zapret" => Some(ToolKind::Zapret),
        "goodbyedpi" => Some(ToolKind::GoodbyeDpi),
        "ciadpi" | "byedpi" | "byedpictl" => Some(ToolKind::ByeDpi),
        "spoofdpi" | "spoof-dpi" => Some(ToolKind::SpoofDpi),
        "warp-svc" | "warp-cli" | "cloudflare warp" | "cloudflarewarp" => Some(ToolKind::Warp),
        _ if VPN.contains(&n.as_str()) => Some(ToolKind::Vpn),
        _ if DNS_PROXY.contains(&n.as_str()) => Some(ToolKind::DnsProxy),
        _ if n.starts_with("zapret") || n.starts_with("winws") => Some(ToolKind::Zapret),
        _ => None,
    }
}

/// Splits a command line into arguments, honouring double quotes.
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    args.push(std::mem::take(&mut current));
                    any = false;
                }
            }
            c => {
                current.push(c);
                any = true;
            }
        }
    }
    if any {
        args.push(current);
    }
    args
}

fn hostlists(args: &[String]) -> Vec<String> {
    let mut lists = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        for option in [
            "--hostlist",
            "--hostlist-auto",
            "--hostlist-exclude",
            "--blacklist",
        ] {
            if option == "--hostlist-exclude" {
                continue;
            }
            if let Some(value) = arg.strip_prefix(&format!("{option}=")) {
                lists.push(value.trim_matches('"').to_string());
            } else if arg == option
                && let Some(next) = args.get(i + 1)
            {
                lists.push(next.clone());
            }
        }
    }
    lists
}

/// Recognises tools from the running processes and installed services.
pub fn detect_tools(processes: &[ProcessInfo], services: &[ServiceInfo]) -> Vec<Tool> {
    let mut tools: Vec<Tool> = Vec::new();
    for p in processes {
        let Some(kind) = classify(&p.name) else {
            continue;
        };
        let args = split_command_line(&p.command_line);
        let redirects_dns = kind == ToolKind::GoodbyeDpi
            && args
                .iter()
                .any(|a| a == "--dns-addr" || a.starts_with("--dns-addr="));
        let lists = if matches!(kind, ToolKind::Zapret | ToolKind::GoodbyeDpi) {
            hostlists(&args)
        } else {
            Vec::new()
        };
        match tools
            .iter_mut()
            .find(|t| t.kind == kind && t.name == base_name(&p.name))
        {
            Some(t) => {
                t.redirects_dns |= redirects_dns;
                for l in lists {
                    if !t.hostlists.contains(&l) {
                        t.hostlists.push(l);
                    }
                }
            }
            None => tools.push(Tool {
                kind,
                name: base_name(&p.name),
                redirects_dns,
                hostlists: lists,
            }),
        }
    }
    for s in services.iter().filter(|s| s.running) {
        let lower = s.name.to_ascii_lowercase();
        let kind = if lower.starts_with("zapret") || lower.starts_with("winws") {
            Some(ToolKind::Zapret)
        } else if lower.starts_with("goodbyedpi") {
            Some(ToolKind::GoodbyeDpi)
        } else if lower == "cloudflarewarp" {
            Some(ToolKind::Warp)
        } else {
            classify(&lower)
        };
        if let Some(kind) = kind
            && !tools.iter().any(|t| t.kind == kind)
        {
            tools.push(Tool {
                kind,
                name: s.name.clone(),
                redirects_dns: false,
                hostlists: Vec::new(),
            });
        }
    }
    tools
}

/// The checked domains a DPI tool's host list contains.
pub fn hostlist_matches(content: &[u8], domains: &[String]) -> Vec<String> {
    let text = String::from_utf8_lossy(content);
    let mut found = Vec::new();
    for line in text.lines() {
        let entry = line
            .split('#')
            .next()
            .unwrap_or("")
            .trim()
            .trim_start_matches("*.")
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if entry.is_empty() {
            continue;
        }
        for d in domains {
            if domain::overlaps(&entry, d) && !found.contains(d) {
                found.push(d.clone());
            }
        }
    }
    found
}

/// The adapter that carries the traffic of the internet, when it is a tunnel: the owner of the
/// two half routes some tunnels add, else the default route with the lowest total metric.
pub fn tunnel_route(routes: &[Route], adapters: &[Adapter]) -> Option<String> {
    let ipv4 = || routes.iter().filter(|r| !r.v6);
    let carrier = ipv4().find(|r| r.prefix == 1).or_else(|| {
        ipv4()
            .filter(|r| r.prefix == 0)
            .min_by_key(|r| r.effective_metric())
    })?;
    adapters
        .iter()
        .find(|a| a.id == carrier.adapter_id && a.virtual_adapter)
        .map(|a| a.name.clone())
}

pub fn local_dns(adapters: &[Adapter]) -> Option<String> {
    adapters
        .iter()
        .filter(|a| a.up && !a.virtual_adapter)
        .find(|a| a.dns.iter().any(IpAddr::is_loopback))
        .map(|a| a.name.clone())
}

/// Adapter names and descriptions that belong to VPN clients, virtual machines and tunnels.
pub fn is_virtual_adapter(name: &str, description: &str) -> bool {
    const PATTERNS: &[&str] = &[
        "radmin",
        "hamachi",
        "zerotier",
        "tailscale",
        "virtualbox",
        "vmware",
        "hyper-v",
        "vethernet",
        "tap-windows",
        "wintun",
        "wireguard",
        "openvpn",
        "amneziawg",
        "sing-box",
        "happ",
        "clash",
        "xray",
        "v2ray",
        "npcap",
        "loopback",
        "bluetooth",
        "tun",
        "wsl",
        "docker",
        "cloudflare warp",
    ];
    let label = format!("{name} {description}").to_ascii_lowercase();
    PATTERNS.iter().any(|p| {
        if *p == "tun" {
            label.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
                w == "tun" || (w.starts_with("tun") && w[3..].bytes().all(|b| b.is_ascii_digit()))
            })
        } else {
            label.contains(p)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(name: &str, line: &str) -> ProcessInfo {
        ProcessInfo {
            name: name.into(),
            command_line: line.into(),
        }
    }

    fn adapter(id: &str, virtual_adapter: bool, dns: &[&str]) -> Adapter {
        Adapter {
            id: id.into(),
            name: format!("{id}-name"),
            description: String::new(),
            up: true,
            gateway_v4: true,
            gateway_v6: false,
            virtual_adapter,
            dns: dns.iter().map(|d| d.parse().unwrap()).collect(),
            static_v4: vec![],
            static_v6: vec![],
            ipv6_enabled: Some(true),
        }
    }

    #[test]
    fn command_lines() {
        assert_eq!(
            split_command_line(
                r#"C:\z\winws.exe --hostlist="C:\z lists\list.txt" --wf-tcp=443  x"#
            ),
            vec![
                r"C:\z\winws.exe",
                r"--hostlist=C:\z lists\list.txt",
                "--wf-tcp=443",
                "x"
            ]
        );
        assert_eq!(split_command_line(r#"a "" b"#), vec!["a", "", "b"]);
        assert!(split_command_line("   ").is_empty());
    }

    #[test]
    fn recognises_tools() {
        let processes = vec![
            process(
                r"C:\zapret\bin\winws.exe",
                r#"winws.exe --wf-tcp=443 --hostlist="C:\zapret\lists\list-general.txt" --new --hostlist C:\zapret\lists\other.txt --hostlist-exclude=C:\x.txt"#,
            ),
            process(
                "winws.exe",
                "winws.exe --hostlist=C:\\zapret\\lists\\list-general.txt --hostlist-auto=C:\\auto.txt",
            ),
            process(
                "goodbyedpi.exe",
                "goodbyedpi.exe -9 --dns-addr 77.88.8.8 --dns-port 1253 --blacklist russia.txt",
            ),
            process("ciadpi.exe", "ciadpi --split 1"),
            process("Happ.exe", ""),
            process("dnscrypt-proxy", ""),
            process("explorer.exe", ""),
            process("zapret-gui.exe", ""),
        ];
        let services = vec![
            ServiceInfo {
                name: "zapret".into(),
                running: true,
            },
            ServiceInfo {
                name: "CloudflareWARP".into(),
                running: true,
            },
            ServiceInfo {
                name: "GoodbyeDPI".into(),
                running: false,
            },
            ServiceInfo {
                name: "AdGuardSvc".into(),
                running: true,
            },
            ServiceInfo {
                name: "Spooler".into(),
                running: true,
            },
        ];
        let tools = detect_tools(&processes, &services);
        let zapret = tools.iter().find(|t| t.name == "winws").unwrap();
        assert_eq!(
            zapret.hostlists,
            vec![
                r"C:\zapret\lists\list-general.txt",
                r"C:\zapret\lists\other.txt",
                r"C:\auto.txt"
            ]
        );
        let gdpi = tools
            .iter()
            .find(|t| t.kind == ToolKind::GoodbyeDpi)
            .unwrap();
        assert!(gdpi.redirects_dns);
        assert_eq!(gdpi.hostlists, vec!["russia.txt"]);
        for kind in [
            ToolKind::ByeDpi,
            ToolKind::Vpn,
            ToolKind::DnsProxy,
            ToolKind::Warp,
        ] {
            assert!(tools.iter().any(|t| t.kind == kind), "{kind:?}");
        }
        assert!(tools.iter().any(|t| t.name == "zapret-gui"));
        assert_eq!(
            tools.iter().filter(|t| t.kind == ToolKind::Zapret).count(),
            2
        );
        let env = Environment {
            tools,
            ..Environment::default()
        };
        assert!(env.redirects_dns() && env.dpi_tool() && env.prefers_split());
        assert!(!Environment::default().prefers_split());
        let spoof = detect_tools(
            &[process("spoofdpi", "")],
            &[ServiceInfo {
                name: "winws1".into(),
                running: true,
            }],
        );
        assert_eq!(
            spoof.iter().map(|t| t.kind).collect::<Vec<_>>(),
            vec![ToolKind::SpoofDpi, ToolKind::Zapret]
        );
    }

    #[test]
    fn hostlists_and_adapters() {
        let domains = vec![
            "chatgpt.com".to_string(),
            "claude.ai".to_string(),
            "openai.com".to_string(),
        ];
        let list = b"youtube.com\n# chatgpt.com\n*.claude.ai\nopenai.com.\nchatgpt.com # yes\n\n";
        assert_eq!(
            hostlist_matches(list, &domains),
            vec!["claude.ai", "openai.com", "chatgpt.com"]
        );
        assert!(hostlist_matches(b"discord.gg", &domains).is_empty());

        let adapters = vec![
            adapter("wifi", false, &["192.168.0.1"]),
            adapter("tun", true, &["10.0.0.1"]),
            adapter("eth", false, &["127.0.0.1"]),
        ];
        let routes = vec![
            Route {
                adapter_id: "wifi".into(),
                metric: 25,
                ..Route::default()
            },
            Route {
                adapter_id: "tun".into(),
                metric: 5,
                ..Route::default()
            },
            Route {
                adapter_id: "wifi".into(),
                metric: 1,
                v6: true,
                ..Route::default()
            },
        ];
        assert_eq!(
            tunnel_route(&routes, &adapters).as_deref(),
            Some("tun-name")
        );
        assert_eq!(tunnel_route(&routes[..1], &adapters), None);
        assert_eq!(tunnel_route(&[], &adapters), None);

        let route = |id: &str, metric: u32, interface_metric: u32, prefix: u8| Route {
            adapter_id: id.into(),
            metric,
            interface_metric,
            prefix,
            v6: false,
        };
        let by_interface_metric = vec![route("wifi", 0, 55, 0), route("tun", 0, 0, 0)];
        assert_eq!(
            tunnel_route(&by_interface_metric, &adapters).as_deref(),
            Some("tun-name"),
            "the interface metric counts"
        );
        let idle_tunnel = vec![route("wifi", 0, 55, 0), route("tun", 0, 9000, 0)];
        assert_eq!(tunnel_route(&idle_tunnel, &adapters), None);
        let halves = vec![
            route("wifi", 0, 25, 0),
            route("tun", 0, 5, 1),
            route("tun", 0, 5, 1),
        ];
        assert_eq!(
            tunnel_route(&halves, &adapters).as_deref(),
            Some("tun-name"),
            "two half routes beat the default route"
        );
        let physical_halves = vec![route("tun", 0, 1, 0), route("wifi", 0, 25, 1)];
        assert_eq!(tunnel_route(&physical_halves, &adapters), None);
        assert_eq!(local_dns(&adapters).as_deref(), Some("eth-name"));
        assert_eq!(local_dns(&adapters[..2]), None);
        assert!(is_virtual_adapter("Happ", "Wintun Userspace Tunnel"));
        assert!(is_virtual_adapter("tun0", ""));
        assert!(is_virtual_adapter(
            "vEthernet (WSL)",
            "Hyper-V Virtual Ethernet Adapter"
        ));
        assert!(!is_virtual_adapter(
            "Беспроводная сеть",
            "Intel(R) Wi-Fi 6 AX201"
        ));
        assert!(!is_virtual_adapter(
            "Ethernet",
            "Realtek PCIe GbE Family Controller (Tuning)"
        ));
        assert!(!is_virtual_adapter("tunnel-less", "x"));
    }

    #[test]
    fn finds_running_browsers_once() {
        let list = running_browsers(&[
            process(r"C:\Program Files\Google\Chrome\Application\chrome.exe", ""),
            process("chrome.exe", ""),
            process("/usr/lib/firefox/firefox", ""),
            process("notepad.exe", ""),
        ]);
        assert_eq!(list, vec!["Google Chrome", "Firefox"]);
    }

    #[test]
    fn only_dpi_tools_count_as_dpi() {
        let vpn = Environment {
            tools: detect_tools(&[process("openvpn.exe", "")], &[]),
            ..Environment::default()
        };
        assert!(!vpn.dpi_tool());
        let dpi = Environment {
            tools: detect_tools(&[process("spoofdpi", "")], &[]),
            ..Environment::default()
        };
        assert!(dpi.dpi_tool());
    }
}
