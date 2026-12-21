//! Linux: systemd-resolved through a drop-in file of its own, or a plain /etc/resolv.conf.
//! Adapters, NRPT, DNS-over-HTTPS and registry policies do not exist here; browser policies are
//! files written through the generic file operations.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aidns_core::environment::is_virtual_adapter;
use aidns_core::ledger::RegValue;
use aidns_core::platform::{
    Adapter, Capabilities, DohEntry, NrptRule, Platform, PlatformKind, ProcessInfo, Route,
    ServiceInfo, SysError, SysResult,
};

use crate::{exec, files, iso_time, unix_now};

pub const RESOLVED_DROP_IN: &str = "/etc/systemd/resolved.conf.d/ai-dns.conf";
pub const RESOLV_CONF: &str = "/etc/resolv.conf";

pub struct LinuxPlatform {
    kind: PlatformKind,
}

fn run(program: &str, args: &[&str]) -> SysResult<String> {
    let out = exec::run(program, args, None, Duration::from_secs(30))
        .map_err(|e| SysError::Failed(format!("{program}: {e}")))?;
    if out.success() {
        Ok(out.stdout)
    } else {
        Err(SysError::Failed(out.describe(program)))
    }
}

/// systemd-resolved is in charge when /etc/resolv.conf points at its stub.
pub fn detect_kind(resolv_conf_target: Option<&Path>, resolved_running: bool) -> PlatformKind {
    let stub = resolv_conf_target.is_some_and(|t| t.to_string_lossy().contains("systemd/resolve"));
    if stub && resolved_running {
        PlatformKind::LinuxResolved
    } else {
        PlatformKind::LinuxResolvConf
    }
}

/// DNS servers per link from `resolvectl dns`: "Link 2 (eth0): 1.1.1.1 8.8.8.8".
pub fn parse_resolvectl_dns(text: &str) -> Vec<(String, Vec<IpAddr>)> {
    text.lines()
        .filter_map(|line| {
            let (head, servers) = line.split_once(':')?;
            let name = head
                .split_once('(')
                .map(|(_, rest)| rest.trim_end_matches(')').to_string())
                .unwrap_or_else(|| head.trim().to_string());
            let list = servers
                .split_whitespace()
                .filter_map(|s| s.split('#').next()?.parse().ok())
                .collect();
            Some((name, list))
        })
        .collect()
}

/// Default routes from `ip -o route show default` (IPv4 or IPv6 output).
pub fn parse_default_routes(text: &str, v6: bool) -> Vec<Route> {
    text.lines()
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let device = words
                .iter()
                .position(|w| *w == "dev")
                .and_then(|i| words.get(i + 1))?;
            let metric = words
                .iter()
                .position(|w| *w == "metric")
                .and_then(|i| words.get(i + 1))
                .and_then(|m| m.parse().ok())
                .unwrap_or(0);
            Some(Route {
                adapter_id: device.to_string(),
                metric,
                v6,
                ..Route::default()
            })
        })
        .collect()
}

impl LinuxPlatform {
    pub fn new() -> LinuxPlatform {
        let target = std::fs::read_link(RESOLV_CONF).ok();
        let running = run("systemctl", &["is-active", "--quiet", "systemd-resolved"]).is_ok();
        LinuxPlatform {
            kind: detect_kind(target.as_deref(), running),
        }
    }

    pub fn prepare_data_dir(&self) -> SysResult<()> {
        for (dir, mode) in [
            // The window runs as the user and reads the state; the logs stay private.
            (self.data_dir(), 0o755),
            (PathBuf::from("/etc/ai-dns"), 0o755),
        ] {
            if files::is_link(&dir) {
                return Err(SysError::Failed(format!("{} is a link", dir.display())));
            }
            std::fs::create_dir_all(&dir).map_err(|e| SysError::Failed(e.to_string()))?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode))
                .map_err(|e| SysError::Failed(e.to_string()))?;
        }
        Ok(())
    }
}

impl Default for LinuxPlatform {
    fn default() -> Self {
        LinuxPlatform::new()
    }
}

impl Platform for LinuxPlatform {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            kind: self.kind,
            per_service_routes: false,
            split: self.kind == PlatformKind::LinuxResolved,
            doh: false,
            ipv6_toggle: false,
            browser_policies: true,
        }
    }

    fn computer_name(&self) -> String {
        std::fs::read_to_string("/etc/hostname")
            .map(|h| h.trim().to_string())
            .unwrap_or_default()
    }

    fn now(&self) -> String {
        iso_time(unix_now())
    }

    fn adapters(&self) -> SysResult<Vec<Adapter>> {
        let routes4 = run("ip", &["-o", "-4", "route", "show", "default"])
            .map(|t| parse_default_routes(&t, false))
            .unwrap_or_default();
        let routes6 = run("ip", &["-o", "-6", "route", "show", "default"])
            .map(|t| parse_default_routes(&t, true))
            .unwrap_or_default();
        let dns = run("resolvectl", &["dns"])
            .map(|t| parse_resolvectl_dns(&t))
            .unwrap_or_default();
        let mut adapters = Vec::new();
        for entry in std::fs::read_dir("/sys/class/net")
            .map_err(|e| SysError::Failed(e.to_string()))?
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "lo" {
                continue;
            }
            let state = std::fs::read_to_string(entry.path().join("operstate")).unwrap_or_default();
            let servers = dns
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, s)| s.clone())
                .unwrap_or_default();
            adapters.push(Adapter {
                id: name.clone(),
                virtual_adapter: is_virtual_adapter(&name, "")
                    || name.starts_with("wg")
                    || name.starts_with("veth")
                    || name.starts_with("br-")
                    || name.starts_with("virbr"),
                description: String::new(),
                up: matches!(state.trim(), "up" | "unknown"),
                gateway_v4: routes4.iter().any(|r| r.adapter_id == name),
                gateway_v6: routes6.iter().any(|r| r.adapter_id == name),
                dns: servers,
                static_v4: Vec::new(),
                static_v6: Vec::new(),
                ipv6_enabled: None,
                name,
            });
        }
        Ok(adapters)
    }

    fn set_static_dns(&self, _: &str, _: &[IpAddr], _: &[IpAddr]) -> SysResult<()> {
        Err(SysError::Unsupported)
    }
    fn set_ipv6(&self, _: &str, _: bool) -> SysResult<()> {
        Err(SysError::Unsupported)
    }
    fn nrpt_rules(&self) -> SysResult<Vec<NrptRule>> {
        Ok(Vec::new())
    }
    fn add_nrpt(&self, _: &[String], _: &[IpAddr], _: &str) -> SysResult<String> {
        Err(SysError::Unsupported)
    }
    fn remove_nrpt(&self, _: &str) -> SysResult<()> {
        Err(SysError::Unsupported)
    }
    fn doh_entries(&self) -> SysResult<Vec<DohEntry>> {
        Ok(Vec::new())
    }
    fn add_doh(&self, _: IpAddr, _: &str, _: bool) -> SysResult<()> {
        Err(SysError::Unsupported)
    }
    fn remove_doh(&self, _: IpAddr) -> SysResult<()> {
        Err(SysError::Unsupported)
    }
    fn policy(&self, _: &str, _: &str) -> SysResult<Option<RegValue>> {
        Ok(None)
    }
    fn set_policy(&self, _: &str, _: &str, _: &RegValue) -> SysResult<()> {
        Err(SysError::Unsupported)
    }
    fn remove_policy(&self, _: &str, _: &str) -> SysResult<()> {
        Ok(())
    }
    fn key_exists(&self, dir: &str) -> SysResult<bool> {
        Ok(std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()))
    }
    fn remove_empty_key(&self, dir: &str) -> SysResult<bool> {
        files::check_path(Path::new(dir))?;
        // Fails on a folder that still holds anything.
        Ok(std::fs::remove_dir(dir).is_ok())
    }

    fn read_file(&self, path: &str) -> SysResult<Option<Vec<u8>>> {
        files::read(path)
    }
    fn write_file(&self, path: &str, content: &[u8]) -> SysResult<()> {
        if path == RESOLV_CONF && files::is_link(Path::new(path)) {
            // A resolv.conf managed by another program is a link; it is replaced by a file of ours.
            std::fs::remove_file(path).map_err(|e| SysError::Failed(e.to_string()))?;
        }
        files::write(path, content)
    }
    fn remove_file(&self, path: &str) -> SysResult<()> {
        files::remove(path)
    }
    fn read_link(&self, path: &str) -> SysResult<Option<String>> {
        files::read_link(path)
    }
    fn make_link(&self, path: &str, target: &str) -> SysResult<()> {
        files::make_link(path, target)
    }
    fn hosts_path(&self) -> String {
        "/etc/hosts".into()
    }
    fn resolver_config_path(&self) -> String {
        if self.kind == PlatformKind::LinuxResolved {
            RESOLVED_DROP_IN.into()
        } else {
            RESOLV_CONF.into()
        }
    }

    fn flush_dns(&self) -> SysResult<()> {
        if self.kind == PlatformKind::LinuxResolved {
            run("resolvectl", &["flush-caches"]).map(|_| ())
        } else {
            Ok(())
        }
    }

    fn drop_connections(&self, addresses: &[IpAddr]) -> SysResult<usize> {
        let mut closed = 0;
        for address in addresses {
            let out = run(
                "ss",
                &[
                    "-H",
                    "-t",
                    "-K",
                    "dst",
                    &address.to_string(),
                    "dport",
                    "=",
                    ":443",
                ],
            )?;
            closed += out.lines().count();
        }
        Ok(closed)
    }

    fn refresh_policies(&self) -> SysResult<()> {
        // Browsers watch their managed policy folders themselves.
        Ok(())
    }

    fn reload_resolver(&self) -> SysResult<()> {
        if self.kind == PlatformKind::LinuxResolved {
            run("systemctl", &["restart", "systemd-resolved"]).map(|_| ())
        } else {
            Ok(())
        }
    }

    fn processes(&self) -> SysResult<Vec<ProcessInfo>> {
        Ok(crate::processes())
    }

    fn services(&self) -> SysResult<Vec<ServiceInfo>> {
        let text = run(
            "systemctl",
            &[
                "list-units",
                "--type=service",
                "--state=running",
                "--no-legend",
                "--plain",
            ],
        )?;
        Ok(text
            .lines()
            .filter_map(|l| l.split_whitespace().next())
            .map(|unit| ServiceInfo {
                name: unit.trim_end_matches(".service").to_string(),
                running: true,
            })
            .collect())
    }

    fn default_routes(&self) -> SysResult<Vec<Route>> {
        let mut routes = parse_default_routes(
            &run("ip", &["-o", "-4", "route", "show", "default"])?,
            false,
        );
        routes.extend(parse_default_routes(
            &run("ip", &["-o", "-6", "route", "show", "default"]).unwrap_or_default(),
            true,
        ));
        Ok(routes)
    }

    fn data_dir(&self) -> PathBuf {
        PathBuf::from("/var/lib/ai-dns")
    }

    fn settings_path(&self) -> String {
        "/etc/ai-dns/settings.json".into()
    }

    fn legacy_dir(&self) -> Option<String> {
        None
    }

    fn remove_legacy_dir(&self) -> SysResult<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tool_output() {
        assert_eq!(
            detect_kind(
                Some(Path::new("../run/systemd/resolve/stub-resolv.conf")),
                true
            ),
            PlatformKind::LinuxResolved
        );
        assert_eq!(
            detect_kind(
                Some(Path::new("../run/systemd/resolve/stub-resolv.conf")),
                false
            ),
            PlatformKind::LinuxResolvConf
        );
        assert_eq!(detect_kind(None, true), PlatformKind::LinuxResolvConf);
        let dns = parse_resolvectl_dns(
            "Global: 1.1.1.1#cloudflare-dns.com\nLink 2 (eth0): 192.168.0.1 fe80::1%2 9.9.9.9\nLink 3 (wg0):\n",
        );
        assert_eq!(dns[0].0, "Global");
        assert_eq!(
            dns[1],
            (
                "eth0".to_string(),
                vec!["192.168.0.1".parse().unwrap(), "9.9.9.9".parse().unwrap()]
            )
        );
        assert!(dns[2].1.is_empty());
        let routes = parse_default_routes(
            "default via 192.168.0.1 dev eth0 proto dhcp metric 100\ndefault dev wg0 scope link\nbroken\n",
            false,
        );
        assert_eq!(
            routes,
            vec![
                Route {
                    adapter_id: "eth0".into(),
                    metric: 100,
                    ..Route::default()
                },
                Route {
                    adapter_id: "wg0".into(),
                    metric: 0,
                    ..Route::default()
                }
            ]
        );
    }

    #[test]
    fn reads_the_system() {
        let p = LinuxPlatform::new();
        assert!(p.adapters().is_ok());
        assert!(p.now().ends_with('Z'));
        assert_eq!(p.hosts_path(), "/etc/hosts");
        assert!(p.set_ipv6("x", true).is_err());
        assert!(p.nrpt_rules().unwrap().is_empty());
        assert!(!p.capabilities().doh);
    }
}
