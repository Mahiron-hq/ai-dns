//! A scripted network and helpers shared by the flow tests.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;

use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};

use super::{Collector, Deps, Unattended};
use crate::evaluate::check_key;
use crate::platform::Platform;
use crate::probe::{
    DnsQuery, DnsResult, FetchRequest, FetchResult, HttpsRequest, HttpsResult, Network, ProbeError,
};

pub const KEY_SEED: [u8; 32] = [7; 32];

pub fn public_key() -> [u8; 32] {
    SigningKey::from_bytes(&KEY_SEED).verifying_key().to_bytes()
}

pub fn sign(content: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD
        .encode(SigningKey::from_bytes(&KEY_SEED).sign(content).to_bytes())
}

#[derive(Default)]
pub struct TestNet {
    pub fetches: RefCell<VecDeque<FetchResult>>,
    /// (server, name, over DoH) -> result; anything else times out.
    pub dns: RefCell<HashMap<(IpAddr, String, bool), DnsResult>>,
    /// check key -> result; anything else cannot connect.
    pub https: RefCell<HashMap<String, HttpsResult>>,
    pub system: RefCell<HashMap<String, Vec<IpAddr>>>,
    /// What the system resolves to after its next answer, as after a DNS change.
    pub system_then: RefCell<Option<HashMap<String, Vec<IpAddr>>>>,
    /// How many of the next system lookups get no answer.
    pub silent_resolves: Cell<usize>,
    pub intercepted: Cell<bool>,
    pub requests: RefCell<Vec<String>>,
}

impl TestNet {
    pub fn answer(&self, server: &str, name: &str, addresses: &[&str]) {
        let result = DnsResult {
            answered: true,
            rcode: Some(0),
            addresses: addresses.iter().filter_map(|a| a.parse().ok()).collect(),
            rtt_ms: Some(30.0),
            error: if addresses.is_empty() {
                ProbeError::EmptyAnswer
            } else {
                ProbeError::None
            },
        };
        self.dns
            .borrow_mut()
            .insert((ip(server), name.to_string(), false), result);
    }

    pub fn doh_answer(&self, server: &str, name: &str, addresses: &[&str]) {
        self.answer(server, name, addresses);
        let r = self
            .dns
            .borrow_mut()
            .remove(&(ip(server), name.to_string(), false));
        if let Some(r) = r {
            self.dns
                .borrow_mut()
                .insert((ip(server), name.to_string(), true), r);
        }
    }

    pub fn page(&self, address: &str, host: &str, path: &str, status: u16, body: &str) {
        let r = HttpsResult {
            tcp_ok: true,
            tls_ok: true,
            status: Some(status),
            complete: true,
            body: body.into(),
            tls_ms: Some(40.0),
            connect_ms: Some(20.0),
            ..HttpsResult::default()
        };
        self.https
            .borrow_mut()
            .insert(check_key(ip(address), host, path), r);
    }

    pub fn resolve(&self, name: &str, addresses: &[&str]) {
        self.system
            .borrow_mut()
            .insert(name.to_string(), addresses.iter().map(|a| ip(a)).collect());
    }
}

pub fn ip(text: &str) -> IpAddr {
    text.parse()
        .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED))
}

impl Network for TestNet {
    fn dns(&self, queries: &[DnsQuery]) -> Vec<DnsResult> {
        queries
            .iter()
            .map(|q| {
                self.requests.borrow_mut().push(format!(
                    "dns {} {}{}",
                    q.server,
                    q.name,
                    if q.doh.is_some() { " doh" } else { "" }
                ));
                self.dns
                    .borrow()
                    .get(&(q.server, q.name.clone(), q.doh.is_some()))
                    .cloned()
                    .unwrap_or(DnsResult {
                        error: ProbeError::Timeout,
                        ..DnsResult::default()
                    })
            })
            .collect()
    }

    fn https(&self, requests: &[HttpsRequest]) -> Vec<HttpsResult> {
        requests
            .iter()
            .map(|r| {
                self.requests
                    .borrow_mut()
                    .push(format!("https {} {}{}", r.address, r.host, r.path));
                self.https
                    .borrow()
                    .get(&check_key(r.address, &r.host, &r.path))
                    .cloned()
                    .unwrap_or(HttpsResult {
                        error: ProbeError::ConnectTimeout,
                        ..HttpsResult::default()
                    })
            })
            .collect()
    }

    fn fetch(&self, requests: &[FetchRequest]) -> Vec<FetchResult> {
        requests
            .iter()
            .map(|r| {
                self.requests.borrow_mut().push(format!("fetch {}", r.url));
                self.fetches.borrow_mut().pop_front().unwrap_or_default()
            })
            .collect()
    }

    fn system_resolve(&self, names: &[String]) -> Vec<Result<Vec<IpAddr>, String>> {
        if let Some(left) = self.silent_resolves.get().checked_sub(1) {
            self.silent_resolves.set(left);
            return vec![Err("no answer".to_string()); names.len()];
        }
        let answers = names
            .iter()
            .map(|n| {
                self.system
                    .borrow()
                    .get(n)
                    .cloned()
                    .ok_or_else(|| "no answer".to_string())
            })
            .collect();
        if let Some(next) = self.system_then.borrow_mut().take() {
            *self.system.borrow_mut() = next;
        }
        answers
    }

    fn dns_intercepted(&self) -> bool {
        self.intercepted.get()
    }
}

pub fn deps_with<R>(platform: &dyn Platform, net: &TestNet, f: impl FnOnce(&mut Deps) -> R) -> R {
    deps_with_bundle(platform, net, super::catalog::tests::BUNDLED, f)
}

pub fn deps_with_bundle<R>(
    platform: &dyn Platform,
    net: &TestNet,
    bundle: &[u8],
    f: impl FnOnce(&mut Deps) -> R,
) -> R {
    let mut reporter = Collector::default();
    let mut interaction = Unattended::default();
    let mut deps = Deps {
        platform,
        network: net,
        reporter: &mut reporter,
        interaction: &mut interaction,
        bundled_catalog: bundle,
        catalog_keys: vec![public_key()],
    };
    f(&mut deps)
}
