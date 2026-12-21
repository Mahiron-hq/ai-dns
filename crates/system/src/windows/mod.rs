//! Windows: native reads of adapters and routes, the registry for policies and the DnsClient
//! cmdlets for DNS servers, IPv6 bindings, NRPT and DNS-over-HTTPS.

mod native;
mod powershell;
pub use powershell::release;

use std::net::IpAddr;
use std::path::PathBuf;

use aidns_core::environment::is_virtual_adapter;
use aidns_core::ledger::RegValue;
use aidns_core::platform::{
    Adapter, Capabilities, DohEntry, NrptRule, Platform, PlatformKind, ProcessInfo, Route,
    ServiceInfo, SysError, SysResult,
};
use serde_json::{Value, json};
use winreg::RegKey;
use winreg::enums::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE, REG_DWORD,
    REG_EXPAND_SZ, REG_SZ,
};

use crate::{files, iso_time, unix_now};

const HKLM: &str = "HKLM:\\";
const INTERNET_SETTINGS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";

/// The first proxy of a ProxyServer value that runs on this computer.
fn local_proxy_address(value: &str) -> Option<String> {
    value
        .split(';')
        .map(|part| part.split_once('=').map_or(part, |(_, address)| address))
        .map(|address| {
            address
                .trim()
                .trim_start_matches("http://")
                .trim_start_matches("socks5://")
        })
        .find(|address| {
            let host = address.rsplit_once(':').map_or(*address, |(h, _)| h);
            matches!(host, "127.0.0.1" | "localhost" | "[::1]")
        })
        .map(str::to_string)
}
const SERVICE_PATTERNS: &[&str] = &[
    "zapret",
    "winws",
    "goodbyedpi",
    "windivert",
    "cloudflarewarp",
    "adguard",
    "dnscrypt",
    "acrylic",
    "yogadns",
    "nextdns",
];

pub struct WindowsPlatform {
    program_data: PathBuf,
    system_root: PathBuf,
}

fn failed(error: impl std::fmt::Display) -> SysError {
    SysError::Failed(error.to_string())
}

fn subkey(key: &str) -> SysResult<&str> {
    key.strip_prefix(HKLM)
        .ok_or_else(|| failed(format!("not an HKLM key: {key}")))
}

fn hklm() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}

fn addresses(text: &str) -> Vec<IpAddr> {
    text.split([',', ' ', ';'])
        .filter_map(|a| a.trim().parse().ok())
        .collect()
}

fn registry_string(path: &str, name: &str) -> Option<String> {
    hklm()
        .open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY)
        .ok()?
        .get_value::<String, _>(name)
        .ok()
}

fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Value::String(s) => vec![s.clone()],
        _ => Vec::new(),
    }
}

impl WindowsPlatform {
    pub fn new() -> WindowsPlatform {
        let program_data = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\ProgramData"));
        let system_root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        WindowsPlatform {
            program_data,
            system_root,
        }
    }

    pub fn build_number() -> u32 {
        registry_string(
            "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion",
            "CurrentBuildNumber",
        )
        .and_then(|b| b.parse().ok())
        .unwrap_or(0)
    }

    /// Creates the data directory and restricts writing to administrators and SYSTEM.
    pub fn prepare_data_dir(&self) -> SysResult<()> {
        let dir = self.data_dir();
        if files::is_link(&dir) {
            return Err(failed(format!(
                "{} is a link or reparse point",
                dir.display()
            )));
        }
        std::fs::create_dir_all(&dir).map_err(failed)?;
        let icacls = self.system_root.join("System32\\icacls.exe");
        let path = dir.to_string_lossy().into_owned();
        let args = [
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
            "*S-1-5-32-545:(OI)(CI)RX",
            "/setowner",
            "*S-1-5-32-544",
        ];
        let mut all = vec![path.as_str()];
        all.extend_from_slice(&args[..5]);
        let out = crate::exec::run(
            &icacls.to_string_lossy(),
            &all,
            None,
            std::time::Duration::from_secs(30),
        )
        .map_err(failed)?;
        if !out.success() {
            return Err(failed(out.describe("icacls")));
        }
        let owner = crate::exec::run(
            &icacls.to_string_lossy(),
            &[path.as_str(), args[5], args[6], "/T", "/C"],
            None,
            std::time::Duration::from_secs(30),
        )
        .map_err(failed)?;
        if owner.success() {
            Ok(())
        } else {
            Err(failed(owner.describe("icacls")))
        }
    }

    fn adapter_index(&self, id: &str) -> SysResult<u32> {
        native::adapters()?
            .into_iter()
            .find(|a| a.guid.eq_ignore_ascii_case(id))
            .map(|a| a.index)
            .ok_or_else(|| failed(format!("adapter {id} not found")))
    }
}

impl Default for WindowsPlatform {
    fn default() -> Self {
        WindowsPlatform::new()
    }
}

impl Platform for WindowsPlatform {
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            kind: PlatformKind::Windows,
            per_service_routes: true,
            split: true,
            doh: Self::build_number() >= 22000,
            ipv6_toggle: true,
            browser_policies: true,
        }
    }

    fn computer_name(&self) -> String {
        std::env::var("COMPUTERNAME").unwrap_or_default()
    }

    fn now(&self) -> String {
        iso_time(unix_now())
    }

    fn adapters(&self) -> SysResult<Vec<Adapter>> {
        let tcpip = "SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces\\";
        let tcpip6 = "SYSTEM\\CurrentControlSet\\Services\\Tcpip6\\Parameters\\Interfaces\\";
        Ok(native::adapters()?
            .into_iter()
            .map(|a| Adapter {
                static_v4: registry_string(&format!("{tcpip}{}", a.guid), "NameServer")
                    .map(|t| addresses(&t))
                    .unwrap_or_default(),
                static_v6: registry_string(&format!("{tcpip6}{}", a.guid), "NameServer")
                    .map(|t| addresses(&t))
                    .unwrap_or_default(),
                virtual_adapter: a.tunnel || is_virtual_adapter(&a.name, &a.description),
                id: a.guid,
                name: a.name,
                description: a.description,
                up: a.up,
                gateway_v4: a.gateway_v4,
                gateway_v6: a.gateway_v6,
                dns: a.dns,
                ipv6_enabled: Some(a.ipv6_bound),
            })
            .collect())
    }

    fn set_static_dns(&self, adapter: &str, v4: &[IpAddr], v6: &[IpAddr]) -> SysResult<()> {
        let index = self.adapter_index(adapter)?;
        let servers: Vec<String> = v4.iter().chain(v6).map(ToString::to_string).collect();
        powershell::call("set_dns", json!({ "index": index, "servers": servers })).map(|_| ())
    }

    fn set_ipv6(&self, adapter: &str, enabled: bool) -> SysResult<()> {
        powershell::call("ipv6", json!({ "guid": adapter, "enabled": enabled })).map(|_| ())
    }

    fn nrpt_rules(&self) -> SysResult<Vec<NrptRule>> {
        let value = powershell::call("nrpt_list", json!({}))?;
        Ok(value
            .as_array()
            .into_iter()
            .flatten()
            .map(|r| NrptRule {
                id: r["Name"].as_str().unwrap_or_default().to_string(),
                namespaces: strings(&r["Namespace"]),
                servers: strings(&r["NameServers"])
                    .iter()
                    .filter_map(|s| s.parse().ok())
                    .collect(),
                comment: r["Comment"].as_str().unwrap_or_default().to_string(),
            })
            .collect())
    }

    fn add_nrpt(
        &self,
        namespaces: &[String],
        servers: &[IpAddr],
        comment: &str,
    ) -> SysResult<String> {
        let servers: Vec<String> = servers.iter().map(ToString::to_string).collect();
        let value = powershell::call(
            "nrpt_add",
            json!({ "namespaces": namespaces, "servers": servers, "comment": comment }),
        )?;
        value
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| failed("the new rule has no name"))
    }

    fn remove_nrpt(&self, id: &str) -> SysResult<()> {
        powershell::call("nrpt_remove", json!({ "name": id })).map(|_| ())
    }

    fn doh_entries(&self) -> SysResult<Vec<DohEntry>> {
        if !self.capabilities().doh {
            return Ok(Vec::new());
        }
        let value = powershell::call("doh_list", json!({}))?;
        Ok(value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                Some(DohEntry {
                    address: e["ServerAddress"].as_str()?.parse().ok()?,
                    template: e["DohTemplate"].as_str().unwrap_or_default().to_string(),
                    fallback_to_udp: e["AllowFallbackToUdp"].as_bool().unwrap_or(true),
                })
            })
            .collect())
    }

    fn add_doh(&self, address: IpAddr, template: &str, fallback_to_udp: bool) -> SysResult<()> {
        powershell::call("doh_add", json!({ "address": address.to_string(), "template": template, "fallback": fallback_to_udp })).map(|_| ())
    }

    fn remove_doh(&self, address: IpAddr) -> SysResult<()> {
        powershell::call("doh_remove", json!({ "address": address.to_string() })).map(|_| ())
    }

    fn policy(&self, key: &str, name: &str) -> SysResult<Option<RegValue>> {
        let Ok(k) = hklm().open_subkey_with_flags(subkey(key)?, KEY_READ | KEY_WOW64_64KEY) else {
            return Ok(None);
        };
        let Ok(raw) = k.get_raw_value(name) else {
            return Ok(None);
        };
        match raw.vtype {
            REG_SZ | REG_EXPAND_SZ => Ok(Some(RegValue::String(
                k.get_value::<String, _>(name).map_err(failed)?,
            ))),
            REG_DWORD => Ok(Some(RegValue::DWord(
                k.get_value::<u32, _>(name).map_err(failed)?,
            ))),
            other => Err(failed(format!(
                "{key}\\{name} has an unexpected type {other:?}"
            ))),
        }
    }

    fn set_policy(&self, key: &str, name: &str, value: &RegValue) -> SysResult<()> {
        let (k, _) = hklm()
            .create_subkey_with_flags(subkey(key)?, KEY_WRITE | KEY_WOW64_64KEY)
            .map_err(failed)?;
        match value {
            RegValue::String(s) => k.set_value(name, s),
            RegValue::DWord(d) => k.set_value(name, d),
        }
        .map_err(failed)
    }

    fn remove_policy(&self, key: &str, name: &str) -> SysResult<()> {
        let Ok(k) = hklm().open_subkey_with_flags(subkey(key)?, KEY_WRITE | KEY_WOW64_64KEY) else {
            return Ok(());
        };
        match k.delete_value(name) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(failed(e)),
        }
    }

    fn key_exists(&self, key: &str) -> SysResult<bool> {
        Ok(hklm()
            .open_subkey_with_flags(subkey(key)?, KEY_READ | KEY_WOW64_64KEY)
            .is_ok())
    }

    fn remove_empty_key(&self, key: &str) -> SysResult<bool> {
        let path = subkey(key)?;
        let Ok(k) = hklm().open_subkey_with_flags(path, KEY_READ | KEY_WOW64_64KEY) else {
            return Ok(false);
        };
        let info = k.query_info().map_err(failed)?;
        if info.values > 0 || info.sub_keys > 0 {
            return Ok(false);
        }
        let (parent, leaf) = path
            .rsplit_once('\\')
            .ok_or_else(|| failed(format!("{key} has no parent")))?;
        let parent_key = hklm()
            .open_subkey_with_flags(parent, KEY_WRITE | KEY_WOW64_64KEY)
            .map_err(failed)?;
        parent_key.delete_subkey(leaf).map_err(failed)?;
        Ok(true)
    }

    fn read_file(&self, path: &str) -> SysResult<Option<Vec<u8>>> {
        files::read(path)
    }

    fn write_file(&self, path: &str, content: &[u8]) -> SysResult<()> {
        files::write(path, content)
    }

    fn remove_file(&self, path: &str) -> SysResult<()> {
        files::remove(path)
    }

    fn read_link(&self, _: &str) -> SysResult<Option<String>> {
        Ok(None)
    }

    fn make_link(&self, path: &str, _: &str) -> SysResult<()> {
        Err(SysError::Failed(format!(
            "{path}: links are not made on Windows"
        )))
    }

    fn hosts_path(&self) -> String {
        self.system_root
            .join("System32\\drivers\\etc\\hosts")
            .to_string_lossy()
            .into_owned()
    }

    fn resolver_config_path(&self) -> String {
        String::new()
    }

    fn flush_dns(&self) -> SysResult<()> {
        powershell::call("flush", json!({})).map(|_| ())
    }

    fn drop_connections(&self, addresses: &[IpAddr]) -> SysResult<usize> {
        native::drop_connections(addresses, 443)
    }

    fn refresh_policies(&self) -> SysResult<()> {
        native::refresh_policies()
    }

    fn reload_resolver(&self) -> SysResult<()> {
        Ok(())
    }

    fn processes(&self) -> SysResult<Vec<ProcessInfo>> {
        Ok(crate::processes())
    }

    fn services(&self) -> SysResult<Vec<ServiceInfo>> {
        let root = hklm()
            .open_subkey_with_flags(
                "SYSTEM\\CurrentControlSet\\Services",
                KEY_READ | KEY_WOW64_64KEY,
            )
            .map_err(failed)?;
        let names: Vec<String> = root
            .enum_keys()
            .filter_map(Result::ok)
            .filter(|n| {
                let lower = n.to_ascii_lowercase();
                SERVICE_PATTERNS.iter().any(|p| lower.starts_with(p))
            })
            .collect();
        Ok(names
            .into_iter()
            .map(|name| ServiceInfo {
                running: native::service_running(&name),
                name,
            })
            .collect())
    }

    fn default_routes(&self) -> SysResult<Vec<Route>> {
        native::default_routes()
    }

    fn local_proxy(&self) -> Option<String> {
        let key = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey_with_flags(INTERNET_SETTINGS, KEY_READ)
            .ok()?;
        if key.get_value::<u32, _>("ProxyEnable").ok()? == 0 {
            return None;
        }
        let server: String = key.get_value("ProxyServer").ok()?;
        local_proxy_address(&server)
    }

    fn data_dir(&self) -> PathBuf {
        self.program_data.join("AI-DNS")
    }

    fn settings_path(&self) -> String {
        self.data_dir()
            .join("settings.json")
            .to_string_lossy()
            .into_owned()
    }

    fn legacy_dir(&self) -> Option<String> {
        Some(
            self.program_data
                .join("AIDNS")
                .to_string_lossy()
                .into_owned(),
        )
    }

    fn remove_legacy_dir(&self) -> SysResult<()> {
        match self.legacy_dir() {
            Some(dir) => files::remove_tree(&dir),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes harmless test entries and removes them again: an NRPT rule for a reserved name, a
    /// DoH template for a documentation address and a policy value under a key of its own.
    /// Needs administrator rights, so it runs only on request: cargo test -- --ignored
    #[test]
    #[ignore = "changes system settings briefly; needs administrator rights"]
    fn writes_and_removes_test_entries() {
        let p = WindowsPlatform::new();
        let server: IpAddr = "203.0.113.53".parse().unwrap();
        let id = p
            .add_nrpt(&[".aidns-test.invalid".into()], &[server], "AIDNS-TEST")
            .unwrap();
        assert!(
            p.nrpt_rules()
                .unwrap()
                .iter()
                .any(|r| r.id == id && r.comment == "AIDNS-TEST" && r.servers == vec![server])
        );
        p.remove_nrpt(&id).unwrap();
        assert!(!p.nrpt_rules().unwrap().iter().any(|r| r.id == id));

        if p.capabilities().doh {
            p.add_doh(server, "https://doh.aidns-test.invalid/dns-query", false)
                .unwrap();
            let entry = p
                .doh_entries()
                .unwrap()
                .into_iter()
                .find(|e| e.address == server)
                .unwrap();
            assert!(!entry.fallback_to_udp);
            p.remove_doh(server).unwrap();
            assert!(!p.doh_entries().unwrap().iter().any(|e| e.address == server));
        }

        let key = "HKLM:\\SOFTWARE\\Policies\\AIDNS-Test\\Inner";
        p.set_policy(key, "Mode", &RegValue::String("off".into()))
            .unwrap();
        p.set_policy(key, "Flag", &RegValue::DWord(0)).unwrap();
        assert_eq!(
            p.policy(key, "Mode").unwrap(),
            Some(RegValue::String("off".into()))
        );
        assert_eq!(p.policy(key, "Flag").unwrap(), Some(RegValue::DWord(0)));
        assert!(!p.remove_empty_key(key).unwrap());
        p.remove_policy(key, "Mode").unwrap();
        p.remove_policy(key, "Flag").unwrap();
        assert!(p.remove_empty_key(key).unwrap());
        assert!(
            p.remove_empty_key("HKLM:\\SOFTWARE\\Policies\\AIDNS-Test")
                .unwrap()
        );
        assert!(!p.key_exists(key).unwrap());
        p.flush_dns().unwrap();
    }

    /// Switches IPv6 off and on and sets a static DNS server on the adapter named by
    /// AIDNS_TEST_ADAPTER, then puts both back. CI runs it on its throwaway machine; elsewhere,
    /// name an adapter that is not in use.
    #[test]
    #[ignore = "changes the adapter named by AIDNS_TEST_ADAPTER; needs administrator rights"]
    fn toggles_ipv6_and_dns_of_the_test_adapter() {
        let Ok(name) = std::env::var("AIDNS_TEST_ADAPTER") else {
            return;
        };
        let key = name.trim();
        let p = WindowsPlatform::new();
        let find = || {
            p.adapters()
                .unwrap()
                .into_iter()
                .find(|a| a.name.eq_ignore_ascii_case(key) || a.id.eq_ignore_ascii_case(key))
                .unwrap_or_else(|| panic!("no adapter {name}"))
        };
        // The adapter list takes a moment to follow a change.
        let wait_for = |what: &str, done: &dyn Fn(&Adapter) -> bool| {
            for _ in 0..50 {
                if done(&find()) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            panic!("{what} did not happen: {:?}", find());
        };
        let before = find();

        p.set_ipv6(&before.id, false).unwrap();
        let off = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            wait_for("IPv6 off", &|a| a.ipv6_enabled == Some(false));
        }));
        p.set_ipv6(&before.id, before.ipv6_enabled == Some(true))
            .unwrap();
        off.unwrap();
        wait_for("IPv6 restore", &|a| a.ipv6_enabled == before.ipv6_enabled);

        let server: IpAddr = "203.0.113.53".parse().unwrap();
        p.set_static_dns(&before.id, &[server], &before.static_v6)
            .unwrap();
        let set = find().static_v4;
        p.set_static_dns(&before.id, &before.static_v4, &before.static_v6)
            .unwrap();
        assert_eq!(set, vec![server]);
        assert_eq!(find().static_v4, before.static_v4);
    }

    /// Closes a real connection: only this test's own, found by its remote address.
    #[test]
    #[ignore = "needs administrator rights and the internet"]
    fn drops_a_real_connection() {
        use std::io::{Read, Write};
        use std::net::{TcpStream, ToSocketAddrs};
        let address = ("example.com", 443)
            .to_socket_addrs()
            .unwrap()
            .find(std::net::SocketAddr::is_ipv4)
            .unwrap();
        let mut stream = TcpStream::connect(address).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let p = WindowsPlatform::new();
        assert!(p.drop_connections(&[address.ip()]).unwrap() >= 1);
        let alive = stream.write_all(b"x").is_ok() && stream.read(&mut [0; 1]).is_ok();
        assert!(!alive, "the connection is still open");
        p.refresh_policies().unwrap();
    }

    #[test]
    fn only_a_proxy_on_this_computer_counts() {
        assert_eq!(
            local_proxy_address("127.0.0.1:10808").as_deref(),
            Some("127.0.0.1:10808")
        );
        assert_eq!(
            local_proxy_address("http=localhost:8080;https=localhost:8080").as_deref(),
            Some("localhost:8080")
        );
        assert_eq!(
            local_proxy_address("socks=127.0.0.1:1080").as_deref(),
            Some("127.0.0.1:1080")
        );
        assert_eq!(local_proxy_address("proxy.corp.example:3128"), None);
        assert_eq!(local_proxy_address(""), None);
    }

    #[test]
    fn reads_the_system_without_changing_it() {
        let p = WindowsPlatform::new();
        let adapters = p.adapters().unwrap();
        assert!(adapters.iter().any(|a| a.name.contains("Loopback") || a.up));
        assert!(adapters.iter().all(|a| a.id.starts_with('{')));
        assert!(!p.default_routes().unwrap().is_empty());
        assert!(p.services().is_ok());
        assert!(!p.processes().unwrap().is_empty());
        assert!(p.hosts_path().ends_with("drivers\\etc\\hosts"));
        assert!(p.read_file(&p.hosts_path()).unwrap().is_some());
        assert!(p.data_dir().ends_with("AI-DNS"));
        assert!(p.settings_path().ends_with("settings.json"));
        assert!(p.legacy_dir().unwrap().ends_with("AIDNS"));
        assert!(WindowsPlatform::build_number() > 10000);
        assert_eq!(p.capabilities().kind, PlatformKind::Windows);
        assert!(!p.computer_name().is_empty());
        assert!(p.now().ends_with('Z'));
        assert!(p.resolver_config_path().is_empty());
        assert!(p.reload_resolver().is_ok());
        assert!(
            p.policy("HKLM:\\SOFTWARE\\Policies\\AIDNS-test-missing", "x")
                .unwrap()
                .is_none()
        );
        assert!(
            !p.key_exists("HKLM:\\SOFTWARE\\Policies\\AIDNS-test-missing")
                .unwrap()
        );
        assert!(
            !p.remove_empty_key("HKLM:\\SOFTWARE\\Policies\\AIDNS-test-missing")
                .unwrap()
        );
        assert!(
            p.remove_policy("HKLM:\\SOFTWARE\\Policies\\AIDNS-test-missing", "x")
                .is_ok()
        );
        assert!(p.policy("HKCU:\\x", "y").is_err());
        assert!(p.nrpt_rules().is_ok());
        assert!(p.doh_entries().is_ok());
        assert!(
            p.adapter_index("{00000000-0000-0000-0000-000000000000}")
                .is_err()
        );
        assert_eq!(
            addresses("1.1.1.1, 8.8.8.8 bad"),
            vec![
                "1.1.1.1".parse::<IpAddr>().unwrap(),
                "8.8.8.8".parse().unwrap()
            ]
        );
        assert_eq!(strings(&json!("a")), vec!["a"]);
        assert!(strings(&json!(1)).is_empty());
    }
}
