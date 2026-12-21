//! Rolling back what the ledger records. A setting is reverted only while it still holds the value
//! AI-DNS applied; anything changed since is left alone and reported.

use std::net::IpAddr;

use super::Deps;
use crate::hosts::HostsFile;
use crate::ledger::{self, Change, Ledger, Undo};
use crate::platform::SysError;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub reverted: usize,
    pub changed_since: usize,
    pub failed: usize,
    /// A resolver configuration file changed, so the resolver must reload it.
    pub resolver_touched: bool,
}

impl Summary {
    pub fn clean(&self) -> bool {
        self.failed == 0
    }
}

fn s(value: impl ToString) -> String {
    value.to_string()
}

fn list(addresses: &[IpAddr]) -> String {
    if addresses.is_empty() {
        "DHCP".into()
    } else {
        addresses
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Says what was restored, or in a dry run what would be.
fn restored(deps: &mut Deps, dry_run: bool, change: &Change, key: &str, args: &[String]) {
    if dry_run {
        deps.note("DryRun.Restore", &[change.what()]);
    } else {
        deps.ok(key, args);
    }
}

/// What to do with one record and how to do it. Errors are system failures.
fn undo_one(
    deps: &mut Deps,
    change: &Change,
    known: &[IpAddr],
    delete_hosts: bool,
    dry_run: bool,
    summary: &mut Summary,
) -> Result<Undo, SysError> {
    let p = deps.platform;
    match change {
        Change::AdapterDns {
            adapter,
            name,
            before_v4,
            before_v6,
            applied,
        } => {
            let Some(current) = p
                .adapters()?
                .into_iter()
                .find(|a| a.id.eq_ignore_ascii_case(adapter))
            else {
                deps.note("Rollback.AdapterMissing", std::slice::from_ref(name));
                return Ok(Undo::Nothing);
            };
            let decision =
                ledger::undo_adapter_dns(before_v4, applied.as_deref(), &current.static_v4, known);
            match decision {
                Undo::Revert => {
                    if !dry_run {
                        p.set_static_dns(adapter, before_v4, before_v6)?;
                    }
                    let args = [name.clone(), list(before_v4)];
                    restored(deps, dry_run, change, "Rollback.Adapter", &args);
                }
                Undo::ChangedSince => deps.note(
                    "Rollback.AdapterChanged",
                    &[name.clone(), list(&current.static_v4)],
                ),
                Undo::Nothing => {}
            }
            Ok(decision)
        }
        Change::Ipv6Off { adapter, name } => {
            let current = p
                .adapters()?
                .into_iter()
                .find(|a| a.id.eq_ignore_ascii_case(adapter));
            match current.and_then(|a| a.ipv6_enabled) {
                Some(false) => {
                    if !dry_run {
                        p.set_ipv6(adapter, true)?;
                    }
                    let args = std::slice::from_ref(name);
                    restored(deps, dry_run, change, "Rollback.Ipv6", args);
                    Ok(Undo::Revert)
                }
                _ => Ok(Undo::Nothing),
            }
        }
        Change::Nrpt {
            id,
            namespaces,
            servers,
        } => {
            let rules = p.nrpt_rules()?;
            let Some(rule) = rules.iter().find(|r| r.id.eq_ignore_ascii_case(id)) else {
                return Ok(Undo::Nothing);
            };
            if rule.namespaces != *namespaces || rule.servers != *servers {
                deps.note("Rollback.NrptChanged", &[namespaces.join(", ")]);
                return Ok(Undo::ChangedSince);
            }
            if !dry_run {
                p.remove_nrpt(id)?;
            }
            let args = [namespaces.join(", ")];
            restored(deps, dry_run, change, "Rollback.Nrpt", &args);
            Ok(Undo::Revert)
        }
        Change::Doh { address, template } => {
            let current = p
                .doh_entries()?
                .into_iter()
                .find(|e| e.address == *address)
                .map(|e| e.template);
            let decision = ledger::undo_doh(template.as_deref(), current.as_deref());
            match decision {
                Undo::Revert => {
                    if !dry_run {
                        p.remove_doh(*address)?;
                    }
                    restored(deps, dry_run, change, "Rollback.Doh", &[s(address)]);
                }
                Undo::ChangedSince => deps.note("Rollback.DohChanged", &[s(address)]),
                Undo::Nothing => {}
            }
            Ok(decision)
        }
        Change::Policy {
            key,
            name,
            before,
            applied,
            created_keys,
        } => {
            let current = p.policy(key, name)?;
            let decision = ledger::undo_policy(before.as_ref(), applied, current.as_ref());
            let path = format!("{key}\\{name}");
            match decision {
                Undo::Revert => {
                    if !dry_run {
                        match before {
                            Some(value) => p.set_policy(key, name, value)?,
                            None => p.remove_policy(key, name)?,
                        }
                    }
                    // Without an earlier value the setting is removed rather than set back.
                    let (key, value) = match before {
                        Some(value) => ("Rollback.Policy", value.display()),
                        None => ("Rollback.PolicyRemoved", String::new()),
                    };
                    restored(deps, dry_run, change, key, &[path, value]);
                }
                Undo::ChangedSince => deps.note("Rollback.PolicyChanged", &[path]),
                Undo::Nothing => {}
            }
            if decision != Undo::ChangedSince && !dry_run {
                let mut keys = created_keys.clone();
                keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
                for k in keys {
                    p.remove_empty_key(&k)?;
                }
            }
            Ok(decision)
        }
        Change::HostsMarked => {
            let path = p.hosts_path();
            let Some(bytes) = p.read_file(&path)? else {
                return Ok(Undo::Nothing);
            };
            let mut file = HostsFile::parse(&bytes);
            let count = file.restore(delete_hosts);
            if count == 0 {
                return Ok(Undo::Nothing);
            }
            if !dry_run {
                p.write_file(&path, &file.to_bytes())?;
            }
            let key = if delete_hosts {
                "Rollback.HostsDeleted"
            } else {
                "Rollback.Hosts"
            };
            restored(deps, dry_run, change, key, &[s(count)]);
            Ok(Undo::Revert)
        }
        Change::File {
            path,
            before,
            written_sha256,
            before_link,
            created_dirs,
        } => {
            let before_bytes = before.as_deref().and_then(ledger::decode_bytes);
            let decision = match p.read_link(path)? {
                Some(link) if Some(&link) == before_link.as_ref() => Undo::Nothing,
                Some(_) => Undo::ChangedSince,
                None => {
                    let current = p.read_file(path)?;
                    match (current.as_deref(), before_link) {
                        (Some(c), Some(_)) if ledger::sha256_hex(c) == *written_sha256 => {
                            Undo::Revert
                        }
                        (_, Some(_)) => Undo::ChangedSince,
                        _ => ledger::undo_file(
                            written_sha256,
                            before_bytes.as_deref(),
                            current.as_deref(),
                        ),
                    }
                }
            };
            match decision {
                Undo::Revert => {
                    if !dry_run {
                        match (&before_bytes, before_link) {
                            (_, Some(target)) => p.make_link(path, target)?,
                            (Some(b), None) => p.write_file(path, b)?,
                            (None, None) => {
                                p.remove_file(path)?;
                                for dir in created_dirs {
                                    if !p.remove_empty_key(dir).unwrap_or(false) {
                                        break;
                                    }
                                }
                            }
                        }
                    }
                    summary.resolver_touched |=
                        path == &p.resolver_config_path() || path == "/etc/resolv.conf";
                    let args = std::slice::from_ref(path);
                    restored(deps, dry_run, change, "Rollback.File", args);
                }
                Undo::ChangedSince => deps.note("Rollback.FileChanged", std::slice::from_ref(path)),
                Undo::Nothing => {}
            }
            Ok(decision)
        }
    }
}

/// Rolls back the records selected by `filter`, newest first. Reverted and already-restored
/// records are dropped from the ledger; failed ones stay for the next attempt; records changed
/// since stay out of the ledger, because they are no longer AI-DNS's to restore.
pub fn rollback(
    deps: &mut Deps,
    ledger: &mut Ledger,
    filter: &dyn Fn(&Change) -> bool,
    delete_hosts: bool,
    dry_run: bool,
) -> Summary {
    let mut summary = Summary::default();
    let known = ledger.known_addresses.clone();
    let targets: Vec<Change> = ledger
        .records
        .iter()
        .rev()
        .filter(|r| filter(&r.change))
        .map(|r| r.change.clone())
        .collect();
    for change in targets {
        match undo_one(deps, &change, &known, delete_hosts, dry_run, &mut summary) {
            Ok(decision) => {
                match decision {
                    Undo::Revert => summary.reverted += 1,
                    Undo::ChangedSince => summary.changed_since += 1,
                    Undo::Nothing => {}
                }
                if !dry_run {
                    ledger.forget(&change.target());
                }
            }
            Err(e) => {
                summary.failed += 1;
                deps.trace(format!("rollback {}: {e}", change.target()));
                deps.fail("Rollback.Failed", &[change.what(), e.to_string()]);
            }
        }
    }
    if summary.resolver_touched
        && !dry_run
        && let Err(e) = deps.platform.reload_resolver()
    {
        summary.failed += 1;
        deps.fail("Rollback.ReloadFailed", &[e.to_string()]);
    }
    summary
}

pub fn everything(_: &Change) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::tests_support::{TestNet, deps_with};
    use crate::ledger::{RegValue, sha256_hex};
    use crate::platform::fake::{FakePlatform, State};
    use crate::platform::{DohEntry, NrptRule};

    fn ip(t: &str) -> IpAddr {
        t.parse().unwrap()
    }

    fn platform() -> FakePlatform {
        let mut wifi = crate::flow::search::tests::wifi();
        wifi.static_v4 = vec![ip("8.8.1.1"), ip("8.8.1.2")];
        wifi.ipv6_enabled = Some(false);
        let mut eth = crate::flow::search::tests::wifi();
        eth.id = "{ETH}".into();
        eth.name = "Ethernet".into();
        eth.static_v4 = vec![ip("9.9.9.9")];
        let mut state = State {
            adapters: vec![wifi, eth],
            ..State::default()
        };
        state.nrpt = vec![NrptRule {
            id: "{R1}".into(),
            namespaces: vec![".claude.ai".into()],
            servers: vec![ip("8.8.1.2")],
            comment: "AIDNS".into(),
        }];
        state.doh = vec![
            DohEntry {
                address: ip("8.8.1.1"),
                template: "https://a.example/q".into(),
                fallback_to_udp: true,
            },
            DohEntry {
                address: ip("8.8.1.2"),
                template: "https://user.example/q".into(),
                fallback_to_udp: true,
            },
        ];
        state.policies.insert(
            ("HKLM:\\P\\Chrome".into(), "DnsOverHttpsMode".into()),
            RegValue::String("off".into()),
        );
        state.policies.insert(
            ("HKLM:\\P\\Edge".into(), "DnsOverHttpsMode".into()),
            RegValue::String("automatic".into()),
        );
        state.keys = vec![
            "HKLM:".into(),
            "HKLM:\\P".into(),
            "HKLM:\\P\\Chrome".into(),
            "HKLM:\\P\\Edge".into(),
        ];
        state.files.insert(
            "hosts".into(),
            b"# AIDNS-disabled: 1.1.1.1 claude.ai\r\n".to_vec(),
        );
        state
            .files
            .insert("/etc/resolved.conf".into(), b"ours".to_vec());
        FakePlatform::windows(state)
    }

    fn ledger() -> Ledger {
        let mut l = Ledger::new("PC", "now");
        let records = vec![
            Change::AdapterDns {
                adapter: "{wifi}".into(),
                name: "Wi-Fi".into(),
                before_v4: vec![],
                before_v6: vec![],
                applied: Some(vec![ip("8.8.1.1"), ip("8.8.1.2")]),
            },
            Change::AdapterDns {
                adapter: "{ETH}".into(),
                name: "Ethernet".into(),
                before_v4: vec![ip("10.0.0.53")],
                before_v6: vec![],
                applied: Some(vec![ip("8.8.1.1")]),
            },
            Change::AdapterDns {
                adapter: "{GONE}".into(),
                name: "Old".into(),
                before_v4: vec![],
                before_v6: vec![],
                applied: None,
            },
            Change::Ipv6Off {
                adapter: "{WIFI}".into(),
                name: "Wi-Fi".into(),
            },
            Change::Ipv6Off {
                adapter: "{ETH}".into(),
                name: "Ethernet".into(),
            },
            Change::Nrpt {
                id: "{R1}".into(),
                namespaces: vec![".claude.ai".into()],
                servers: vec![ip("8.8.1.2")],
            },
            Change::Nrpt {
                id: "{R2}".into(),
                namespaces: vec![".x".into()],
                servers: vec![],
            },
            Change::Doh {
                address: ip("8.8.1.1"),
                template: Some("https://a.example/q".into()),
            },
            Change::Doh {
                address: ip("8.8.1.2"),
                template: Some("https://b.example/q".into()),
            },
            Change::Policy {
                key: "HKLM:\\P\\Chrome".into(),
                name: "DnsOverHttpsMode".into(),
                before: None,
                applied: RegValue::String("off".into()),
                created_keys: vec!["HKLM:\\P".into(), "HKLM:\\P\\Chrome".into()],
            },
            Change::Policy {
                key: "HKLM:\\P\\Edge".into(),
                name: "DnsOverHttpsMode".into(),
                before: None,
                applied: RegValue::String("off".into()),
                created_keys: vec![],
            },
            Change::HostsMarked,
            Change::File {
                path: "/etc/resolved.conf".into(),
                before: None,
                written_sha256: sha256_hex(b"ours"),
                before_link: None,
                created_dirs: vec![],
            },
        ];
        for r in records {
            l.begin(r);
        }
        l
    }

    #[test]
    fn reverts_only_what_is_still_ours() {
        let p = platform();
        let mut l = ledger();
        let summary = deps_with(&p, &TestNet::default(), |d| {
            rollback(d, &mut l, &everything, false, false)
        });
        assert_eq!(
            summary,
            Summary {
                reverted: 7,
                changed_since: 3,
                failed: 0,
                resolver_touched: false
            }
        );
        let state = p.state.borrow();
        assert!(state.adapters[0].static_v4.is_empty());
        assert_eq!(state.adapters[0].ipv6_enabled, Some(true));
        assert_eq!(state.adapters[1].static_v4, vec![ip("9.9.9.9")]);
        assert!(state.nrpt.is_empty());
        assert_eq!(state.doh.len(), 1);
        assert_eq!(state.policies.len(), 1);
        assert!(!state.keys.contains(&"HKLM:\\P\\Chrome".to_string()));
        assert!(state.keys.contains(&"HKLM:\\P".to_string()));
        assert_eq!(state.files["hosts"], b"1.1.1.1 claude.ai\r\n".to_vec());
        assert!(!state.files.contains_key("/etc/resolved.conf"));
        assert!(l.is_empty());
    }

    #[test]
    fn dry_runs_and_failures_keep_the_ledger() {
        let p = platform();
        let mut l = ledger();
        let before = p.state.borrow().clone();
        let dry = deps_with(&p, &TestNet::default(), |d| {
            rollback(d, &mut l, &everything, true, true)
        });
        assert_eq!(dry.reverted, 7);
        assert_eq!(l.records.len(), 13);
        assert_eq!(p.state.borrow().adapters, before.adapters);
        assert_eq!(p.state.borrow().files, before.files);

        p.state.borrow_mut().failing = vec!["set_static_dns".into(), "remove_nrpt".into()];
        let failed = deps_with(&p, &TestNet::default(), |d| {
            rollback(
                d,
                &mut l,
                &|c| matches!(c, Change::AdapterDns { .. } | Change::Nrpt { .. }),
                false,
                false,
            )
        });
        assert_eq!(failed.failed, 2);
        assert!(!failed.clean());
        assert!(l.find("dns:{wifi}").is_some() && l.find("nrpt:{r1}").is_some());
        assert!(l.find("dns:{gone}").is_none());
    }

    #[test]
    fn deletes_hosts_lines_and_reloads_the_resolver() {
        let p = FakePlatform::linux(State::default());
        let path = "/etc/systemd/resolved.conf.d/ai-dns.conf";
        p.state
            .borrow_mut()
            .files
            .insert(path.into(), b"ours".to_vec());
        p.state.borrow_mut().files.insert(
            "hosts".into(),
            b"# AIDNS-disabled: 1.1.1.1 a.com\n".to_vec(),
        );
        let mut l = Ledger::new("PC", "now");
        l.begin(Change::File {
            path: path.into(),
            before: Some(ledger::encode_bytes(b"old")),
            written_sha256: sha256_hex(b"ours"),
            before_link: None,
            created_dirs: vec![],
        });
        l.begin(Change::HostsMarked);
        let summary = deps_with(&p, &TestNet::default(), |d| {
            rollback(d, &mut l, &everything, true, false)
        });
        assert!(summary.resolver_touched && summary.clean());
        assert_eq!(p.state.borrow().files[path], b"old".to_vec());
        assert_eq!(p.state.borrow().files["hosts"], Vec::<u8>::new());
        assert_eq!(p.state.borrow().reloads, 1);

        p.state
            .borrow_mut()
            .files
            .insert(path.into(), b"edited".to_vec());
        p.state.borrow_mut().failing.push("reload_resolver".into());
        let mut l = Ledger::new("PC", "now");
        l.begin(Change::File {
            path: path.into(),
            before: None,
            written_sha256: sha256_hex(b"edited"),
            before_link: None,
            created_dirs: vec![],
        });
        l.begin(Change::HostsMarked);
        p.state.borrow_mut().files.remove("hosts");
        let failed = deps_with(&p, &TestNet::default(), |d| {
            rollback(d, &mut l, &everything, false, false)
        });
        assert_eq!(failed.failed, 1);
        let mut l = Ledger::new("PC", "now");
        l.begin(Change::File {
            path: path.into(),
            before: None,
            written_sha256: "other".into(),
            before_link: None,
            created_dirs: vec![],
        });
        p.state
            .borrow_mut()
            .files
            .insert(path.into(), b"x".to_vec());
        let changed = deps_with(&p, &TestNet::default(), |d| {
            rollback(d, &mut l, &everything, false, false)
        });
        assert_eq!(changed.changed_since, 1);
    }

    #[test]
    fn a_link_is_restored_only_over_our_file() {
        let p = FakePlatform::linux(State::default());
        let path = "/etc/resolv.conf";
        let record = || Change::File {
            path: path.into(),
            before: None,
            written_sha256: sha256_hex(b"ours"),
            before_link: Some("stub".into()),
            created_dirs: vec![],
        };
        let run = |l: &mut Ledger| {
            deps_with(&p, &TestNet::default(), |d| {
                rollback(d, l, &everything, false, false)
            })
        };
        for (link, file, changed) in [
            (Some("stub"), None, 0),
            (Some("other"), None, 1),
            (None, Some(&b"someone else's"[..]), 1),
            (None, None, 1),
        ] {
            let mut state = p.state.borrow_mut();
            state.links.clear();
            state.files.clear();
            if let Some(link) = link {
                state.links.insert(path.into(), link.into());
            }
            if let Some(file) = file {
                state.files.insert(path.into(), file.to_vec());
            }
            drop(state);
            let mut l = Ledger::new("PC", "now");
            l.begin(record());
            assert_eq!(run(&mut l).changed_since, changed, "{link:?} {file:?}");
        }
    }

    #[test]
    fn changed_missing_and_restored_values() {
        let p = FakePlatform::windows(State::default());
        p.state.borrow_mut().nrpt.push(crate::platform::NrptRule {
            id: "{R}".into(),
            namespaces: vec![".changed".into()],
            servers: vec![],
            comment: crate::platform::MARK.into(),
        });
        p.state
            .borrow_mut()
            .policies
            .insert(("HKLM:\\Q".into(), "A".into()), RegValue::DWord(0));
        let mut l = Ledger::new("PC", "now");
        for change in [
            Change::Nrpt {
                id: "{R}".into(),
                namespaces: vec![".mine".into()],
                servers: vec![],
            },
            Change::Doh {
                address: ip("8.8.4.4"),
                template: None,
            },
            Change::Policy {
                key: "HKLM:\\Q".into(),
                name: "A".into(),
                before: Some(RegValue::DWord(7)),
                applied: RegValue::DWord(0),
                created_keys: vec![],
            },
            Change::Policy {
                key: "HKLM:\\Q".into(),
                name: "B".into(),
                before: None,
                applied: RegValue::DWord(0),
                created_keys: vec![],
            },
        ] {
            l.begin(change);
        }
        let summary = deps_with(&p, &TestNet::default(), |d| {
            rollback(d, &mut l, &everything, false, false)
        });
        assert_eq!((summary.reverted, summary.changed_since), (1, 1));
        assert_eq!(
            p.state.borrow().policies[&("HKLM:\\Q".to_string(), "A".to_string())],
            RegValue::DWord(7)
        );
    }
}
