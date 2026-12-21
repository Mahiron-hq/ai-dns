//! What the flows need from the operating system. aidns-system implements it for Windows and
//! Linux; tests use the in-memory implementation in `fake`.

use std::net::IpAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::ledger::RegValue;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SysError {
    #[error("not supported on this system")]
    Unsupported,
    #[error("{0}")]
    Failed(String),
}

pub type SysResult<T> = Result<T, SysError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlatformKind {
    Windows,
    /// systemd-resolved: drop-in files with routing domains.
    LinuxResolved,
    /// A plain /etc/resolv.conf.
    LinuxResolvConf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub kind: PlatformKind,
    /// Different names can be sent to different servers (NRPT on Windows).
    pub per_service_routes: bool,
    /// Only some names can be sent to the smart DNS while the rest keeps the current DNS.
    pub split: bool,
    /// The system can use DNS over HTTPS for a server address.
    pub doh: bool,
    pub ipv6_toggle: bool,
    pub browser_policies: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adapter {
    /// A stable identifier: the interface GUID on Windows, the link name on Linux.
    pub id: String,
    pub name: String,
    pub description: String,
    pub up: bool,
    pub gateway_v4: bool,
    pub gateway_v6: bool,
    /// VPN, virtual machine and tunnel adapters.
    pub virtual_adapter: bool,
    /// The DNS servers in use, static or from DHCP.
    pub dns: Vec<IpAddr>,
    /// Statically configured servers; empty means DHCP.
    pub static_v4: Vec<IpAddr>,
    pub static_v6: Vec<IpAddr>,
    pub ipv6_enabled: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NrptRule {
    pub id: String,
    pub namespaces: Vec<String>,
    pub servers: Vec<IpAddr>,
    pub comment: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DohEntry {
    pub address: IpAddr,
    pub template: String,
    pub fallback_to_udp: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ProcessInfo {
    pub name: String,
    pub command_line: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ServiceInfo {
    pub name: String,
    pub running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Route {
    pub adapter_id: String,
    /// The metric of the route itself.
    pub metric: u32,
    /// The metric of the interface; Windows adds it to the route metric.
    pub interface_metric: u32,
    /// 0 for a default route, 1 for the two halves some tunnels use instead.
    pub prefix: u8,
    pub v6: bool,
}

impl Route {
    pub fn effective_metric(&self) -> u64 {
        u64::from(self.metric) + u64::from(self.interface_metric)
    }
}

pub trait Platform {
    fn capabilities(&self) -> Capabilities;
    fn computer_name(&self) -> String;
    fn now(&self) -> String;

    fn adapters(&self) -> SysResult<Vec<Adapter>>;
    /// Sets the static DNS servers of an adapter; empty lists return it to DHCP.
    fn set_static_dns(&self, adapter: &str, v4: &[IpAddr], v6: &[IpAddr]) -> SysResult<()>;
    fn set_ipv6(&self, adapter: &str, enabled: bool) -> SysResult<()>;

    fn nrpt_rules(&self) -> SysResult<Vec<NrptRule>>;
    /// Adds a rule and returns its identifier.
    fn add_nrpt(
        &self,
        namespaces: &[String],
        servers: &[IpAddr],
        comment: &str,
    ) -> SysResult<String>;
    fn remove_nrpt(&self, id: &str) -> SysResult<()>;

    fn doh_entries(&self) -> SysResult<Vec<DohEntry>>;
    fn add_doh(&self, address: IpAddr, template: &str, fallback_to_udp: bool) -> SysResult<()>;
    fn remove_doh(&self, address: IpAddr) -> SysResult<()>;

    fn policy(&self, key: &str, name: &str) -> SysResult<Option<RegValue>>;
    fn set_policy(&self, key: &str, name: &str, value: &RegValue) -> SysResult<()>;
    fn remove_policy(&self, key: &str, name: &str) -> SysResult<()>;
    /// A registry key on Windows, a folder on Linux.
    fn key_exists(&self, key: &str) -> SysResult<bool>;
    /// Removes a key (on Linux a folder) that holds nothing; returns whether it was removed.
    fn remove_empty_key(&self, key: &str) -> SysResult<bool>;

    fn read_file(&self, path: &str) -> SysResult<Option<Vec<u8>>>;
    /// Replaces a file atomically; refuses links and reparse points.
    fn write_file(&self, path: &str, content: &[u8]) -> SysResult<()>;
    fn remove_file(&self, path: &str) -> SysResult<()>;
    /// The target of a symbolic link at `path`, or None when it is not a link.
    fn read_link(&self, path: &str) -> SysResult<Option<String>>;
    /// Replaces whatever is at `path` with a symbolic link to `target`.
    fn make_link(&self, path: &str, target: &str) -> SysResult<()>;
    fn hosts_path(&self) -> String;
    /// Where the resolver configuration lives on Linux; empty on Windows.
    fn resolver_config_path(&self) -> String;

    fn flush_dns(&self) -> SysResult<()>;
    /// Closes the open TCP connections to port 443 of these addresses and returns how many.
    fn drop_connections(&self, addresses: &[IpAddr]) -> SysResult<usize>;
    /// Tells running programs that the machine policies changed.
    fn refresh_policies(&self) -> SysResult<()>;
    /// Makes the resolver read its configuration again (Linux); a no-op on Windows.
    fn reload_resolver(&self) -> SysResult<()>;

    fn processes(&self) -> SysResult<Vec<ProcessInfo>>;
    fn services(&self) -> SysResult<Vec<ServiceInfo>>;
    fn default_routes(&self) -> SysResult<Vec<Route>>;
    /// The proxy of the system when it is a program on this computer, such as "127.0.0.1:10808".
    fn local_proxy(&self) -> Option<String> {
        None
    }
    fn data_dir(&self) -> PathBuf;
    /// Where settings.json lives: next to the data on Windows, in /etc on Linux.
    fn settings_path(&self) -> String;
    /// The data directory of AI-DNS 1.x and older builds, if this system can have one.
    fn legacy_dir(&self) -> Option<String>;
    fn remove_legacy_dir(&self) -> SysResult<()>;
}

/// Hyphen-free namespace for NRPT comments and resolved drop-ins.
pub const MARK: &str = "AIDNS";

pub mod fake {
    //! An in-memory platform for tests: it applies every change to plain data and can be told to
    //! fail a given operation.

    use std::cell::RefCell;
    use std::collections::BTreeMap;

    use super::*;

    #[derive(Debug, Clone, Default)]
    pub struct State {
        pub adapters: Vec<Adapter>,
        pub nrpt: Vec<NrptRule>,
        pub doh: Vec<DohEntry>,
        pub policies: BTreeMap<(String, String), RegValue>,
        pub keys: Vec<String>,
        pub files: BTreeMap<String, Vec<u8>>,
        /// Symbolic links: path -> target.
        pub links: BTreeMap<String, String>,
        pub processes: Vec<ProcessInfo>,
        pub services: Vec<ServiceInfo>,
        pub routes: Vec<Route>,
        pub proxy: Option<String>,
        pub flushes: u32,
        pub reloads: u32,
        /// Operation names that fail, such as "set_static_dns" or "add_nrpt".
        pub failing: Vec<String>,
        /// Operations called, in order.
        pub calls: Vec<String>,
        pub dropped: Vec<IpAddr>,
        pub next_id: u32,
        /// Writes to this path succeed this many more times, then fail.
        pub write_budget: Option<(String, usize)>,
    }

    pub struct FakePlatform {
        pub state: RefCell<State>,
        pub caps: Capabilities,
    }

    impl FakePlatform {
        pub fn windows(state: State) -> Self {
            FakePlatform {
                state: RefCell::new(state),
                caps: Capabilities {
                    kind: PlatformKind::Windows,
                    per_service_routes: true,
                    split: true,
                    doh: true,
                    ipv6_toggle: true,
                    browser_policies: true,
                },
            }
        }

        pub fn linux(state: State) -> Self {
            FakePlatform {
                state: RefCell::new(state),
                caps: Capabilities {
                    kind: PlatformKind::LinuxResolved,
                    per_service_routes: false,
                    split: true,
                    doh: false,
                    ipv6_toggle: false,
                    browser_policies: true,
                },
            }
        }

        fn call(&self, name: &str) -> SysResult<()> {
            let mut state = self.state.borrow_mut();
            state.calls.push(name.to_string());
            if state.failing.iter().any(|f| f == name) {
                Err(SysError::Failed(format!("{name} failed")))
            } else {
                Ok(())
            }
        }

        fn key_parents(key: &str) -> Vec<String> {
            let mut parts = Vec::new();
            let mut current = String::new();
            for segment in key.split('\\') {
                if !current.is_empty() {
                    current.push('\\');
                }
                current.push_str(segment);
                parts.push(current.clone());
            }
            parts
        }
    }

    impl Platform for FakePlatform {
        fn capabilities(&self) -> Capabilities {
            self.caps
        }
        fn computer_name(&self) -> String {
            "TEST-PC".into()
        }
        fn now(&self) -> String {
            "2026-11-27T10:00:00".into()
        }
        fn adapters(&self) -> SysResult<Vec<Adapter>> {
            self.call("adapters")?;
            Ok(self.state.borrow().adapters.clone())
        }
        fn set_static_dns(&self, adapter: &str, v4: &[IpAddr], v6: &[IpAddr]) -> SysResult<()> {
            self.call("set_static_dns")?;
            let mut state = self.state.borrow_mut();
            let a = state
                .adapters
                .iter_mut()
                .find(|a| a.id.eq_ignore_ascii_case(adapter))
                .ok_or_else(|| SysError::Failed("no adapter".into()))?;
            a.static_v4 = v4.to_vec();
            a.static_v6 = v6.to_vec();
            a.dns = if v4.is_empty() {
                vec![
                    "192.168.0.1"
                        .parse()
                        .map_err(|_| SysError::Failed("ip".into()))?,
                ]
            } else {
                v4.to_vec()
            };
            Ok(())
        }
        fn set_ipv6(&self, adapter: &str, enabled: bool) -> SysResult<()> {
            self.call("set_ipv6")?;
            let mut state = self.state.borrow_mut();
            let a = state
                .adapters
                .iter_mut()
                .find(|a| a.id.eq_ignore_ascii_case(adapter))
                .ok_or_else(|| SysError::Failed("no adapter".into()))?;
            a.ipv6_enabled = Some(enabled);
            Ok(())
        }
        fn nrpt_rules(&self) -> SysResult<Vec<NrptRule>> {
            self.call("nrpt_rules")?;
            Ok(self.state.borrow().nrpt.clone())
        }
        fn add_nrpt(
            &self,
            namespaces: &[String],
            servers: &[IpAddr],
            comment: &str,
        ) -> SysResult<String> {
            self.call("add_nrpt")?;
            let mut state = self.state.borrow_mut();
            state.next_id += 1;
            let id = format!("{{RULE-{}}}", state.next_id);
            state.nrpt.push(NrptRule {
                id: id.clone(),
                namespaces: namespaces.to_vec(),
                servers: servers.to_vec(),
                comment: comment.into(),
            });
            Ok(id)
        }
        fn remove_nrpt(&self, id: &str) -> SysResult<()> {
            self.call("remove_nrpt")?;
            self.state.borrow_mut().nrpt.retain(|r| r.id != id);
            Ok(())
        }
        fn doh_entries(&self) -> SysResult<Vec<DohEntry>> {
            self.call("doh_entries")?;
            Ok(self.state.borrow().doh.clone())
        }
        fn add_doh(&self, address: IpAddr, template: &str, fallback_to_udp: bool) -> SysResult<()> {
            self.call("add_doh")?;
            self.state.borrow_mut().doh.push(DohEntry {
                address,
                template: template.into(),
                fallback_to_udp,
            });
            Ok(())
        }
        fn remove_doh(&self, address: IpAddr) -> SysResult<()> {
            self.call("remove_doh")?;
            self.state.borrow_mut().doh.retain(|d| d.address != address);
            Ok(())
        }
        fn policy(&self, key: &str, name: &str) -> SysResult<Option<RegValue>> {
            self.call("policy")?;
            Ok(self
                .state
                .borrow()
                .policies
                .get(&(key.to_string(), name.to_string()))
                .cloned())
        }
        fn set_policy(&self, key: &str, name: &str, value: &RegValue) -> SysResult<()> {
            self.call("set_policy")?;
            let mut state = self.state.borrow_mut();
            for parent in Self::key_parents(key) {
                if !state.keys.contains(&parent) {
                    state.keys.push(parent);
                }
            }
            state
                .policies
                .insert((key.to_string(), name.to_string()), value.clone());
            Ok(())
        }
        fn remove_policy(&self, key: &str, name: &str) -> SysResult<()> {
            self.call("remove_policy")?;
            self.state
                .borrow_mut()
                .policies
                .remove(&(key.to_string(), name.to_string()));
            Ok(())
        }
        fn key_exists(&self, key: &str) -> SysResult<bool> {
            self.call("key_exists")?;
            Ok(self.state.borrow().keys.iter().any(|k| k == key))
        }
        fn remove_empty_key(&self, key: &str) -> SysResult<bool> {
            self.call("remove_empty_key")?;
            let mut state = self.state.borrow_mut();
            let prefix = format!("{key}\\");
            let busy = state.policies.keys().any(|(k, _)| k == key)
                || state.keys.iter().any(|k| k.starts_with(&prefix));
            if busy || !state.keys.iter().any(|k| k == key) {
                return Ok(false);
            }
            state.keys.retain(|k| k != key);
            Ok(true)
        }
        fn read_file(&self, path: &str) -> SysResult<Option<Vec<u8>>> {
            self.call("read_file")?;
            let state = self.state.borrow();
            if state.links.contains_key(path) {
                return Err(SysError::Failed(format!("{path}: a link or reparse point")));
            }
            Ok(state.files.get(path).cloned())
        }
        fn write_file(&self, path: &str, content: &[u8]) -> SysResult<()> {
            self.call("write_file")?;
            let mut state = self.state.borrow_mut();
            if let Some((limited, left)) = state.write_budget.as_mut()
                && limited == path
            {
                if *left == 0 {
                    return Err(SysError::Failed(format!("{path}: disk full")));
                }
                *left -= 1;
            }
            state.links.remove(path);
            state.files.insert(path.to_string(), content.to_vec());
            Ok(())
        }
        fn remove_file(&self, path: &str) -> SysResult<()> {
            self.call("remove_file")?;
            self.state.borrow_mut().files.remove(path);
            Ok(())
        }
        fn read_link(&self, path: &str) -> SysResult<Option<String>> {
            self.call("read_link")?;
            Ok(self.state.borrow().links.get(path).cloned())
        }
        fn make_link(&self, path: &str, target: &str) -> SysResult<()> {
            self.call("make_link")?;
            let mut state = self.state.borrow_mut();
            state.files.remove(path);
            state.links.insert(path.to_string(), target.to_string());
            Ok(())
        }
        fn hosts_path(&self) -> String {
            "hosts".into()
        }
        fn resolver_config_path(&self) -> String {
            if self.caps.kind == PlatformKind::Windows {
                String::new()
            } else {
                "/etc/systemd/resolved.conf.d/ai-dns.conf".into()
            }
        }
        fn flush_dns(&self) -> SysResult<()> {
            self.call("flush_dns")?;
            self.state.borrow_mut().flushes += 1;
            Ok(())
        }
        fn drop_connections(&self, addresses: &[IpAddr]) -> SysResult<usize> {
            self.call("drop_connections")?;
            self.state.borrow_mut().dropped.extend_from_slice(addresses);
            Ok(addresses.len())
        }
        fn refresh_policies(&self) -> SysResult<()> {
            self.call("refresh_policies")
        }
        fn reload_resolver(&self) -> SysResult<()> {
            self.call("reload_resolver")?;
            self.state.borrow_mut().reloads += 1;
            Ok(())
        }
        fn processes(&self) -> SysResult<Vec<ProcessInfo>> {
            self.call("processes")?;
            Ok(self.state.borrow().processes.clone())
        }
        fn services(&self) -> SysResult<Vec<ServiceInfo>> {
            self.call("services")?;
            Ok(self.state.borrow().services.clone())
        }
        fn default_routes(&self) -> SysResult<Vec<Route>> {
            self.call("default_routes")?;
            Ok(self.state.borrow().routes.clone())
        }
        fn local_proxy(&self) -> Option<String> {
            self.state.borrow().proxy.clone()
        }
        fn data_dir(&self) -> PathBuf {
            PathBuf::from("data")
        }
        fn settings_path(&self) -> String {
            "data/settings.json".into()
        }
        fn legacy_dir(&self) -> Option<String> {
            (self.caps.kind == PlatformKind::Windows).then(|| "legacy".into())
        }
        fn remove_legacy_dir(&self) -> SysResult<()> {
            self.call("remove_legacy_dir")?;
            self.state
                .borrow_mut()
                .files
                .retain(|k, _| !k.starts_with("legacy/"));
            Ok(())
        }
    }
}
