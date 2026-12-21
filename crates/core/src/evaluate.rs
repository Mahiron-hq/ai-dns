//! Turns probe results into per-service verdicts and scores resolvers.

use std::collections::HashMap;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::catalog::Provider;
use crate::net;
use crate::probe::{DnsResult, HttpsRequest, HttpsResult, ProbeError};
use crate::services::{Check, Group, Kind, Mode, Service, gating};

/// Cloudflare "loc" values where the services refuse access. T1 is Tor, XX is unknown.
pub const BLOCKED_REGIONS: &[&str] = &[
    "RU", "BY", "CN", "HK", "MO", "IR", "KP", "CU", "SY", "T1", "XX",
];
/// How many addresses of one answer are tried before a service is judged unreachable.
pub const ADDRESSES_TRIED: usize = 3;
pub const REQUIRED_WEIGHT: u32 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Reason {
    NoData,
    DnsNoAnswer,
    Blackholed,
    PrivateAnswer,
    NotChecked,
    Unreachable,
    TlsForged,
    TlsRevoked,
    TlsBlocked,
    Stalled,
    Incomplete,
    NoHttp,
    NoCloudflare,
    RegionBlocked,
    HttpStatus,
    Region,
    /// Gemini: only the API confirms the region; the web app checks it again after sign-in.
    GoogleRegionApiOnly,
    GoogleRegionBlocked,
    Proxied,
    DirectGoogle,
    OpenAiRegion,
    ApiResponds,
    AnthropicDirect,
    AnthropicRegion,
    NotProxiedStatus,
    Direct,
    BlockedStatus,
    /// The site works; with AI-DNS off, an unfamiliar address says nothing about a proxy.
    SiteAnswers,
}

impl Reason {
    pub fn key(self) -> String {
        format!("Verdict.{self:?}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub ok: bool,
    /// Works by every check we can make, yet may still fail for reasons we cannot see.
    pub uncertain: bool,
    pub reason: Reason,
    pub args: Vec<String>,
    /// The address that worked, or the first one tried.
    pub address: Option<IpAddr>,
}

impl Verdict {
    /// The reason with its arguments as one nested text key, "Verdict.Region|DE".
    pub fn describe(&self) -> String {
        std::iter::once(self.reason.key())
            .chain(self.args.iter().cloned())
            .collect::<Vec<_>>()
            .join("|")
    }

    fn new(ok: bool, reason: Reason, args: &[String]) -> Self {
        Verdict {
            ok,
            uncertain: false,
            reason,
            args: args.to_vec(),
            address: None,
        }
    }

    fn fail(reason: Reason) -> Self {
        Verdict::new(false, reason, &[])
    }
}

/// Key of an HTTPS check, shared between candidates that return the same proxy address.
pub fn check_key(address: IpAddr, domain: &str, path: &str) -> String {
    format!("{address}|{domain}|{path}")
}

pub fn https_request(address: IpAddr, service: &Service, check: &Check) -> HttpsRequest {
    HttpsRequest {
        address,
        host: service.domain.clone(),
        path: check.path.clone(),
        headers: check.headers.clone(),
        max_bytes: check.max_bytes,
    }
}

/// What the evaluation knows besides a candidate's own answers.
#[derive(Debug, Clone, Default)]
pub struct Context {
    pub services: Vec<Service>,
    /// Domain -> addresses the reference resolvers returned.
    pub reference: HashMap<String, Vec<IpAddr>>,
    pub https: HashMap<String, HttpsResult>,
    /// Google front-end networks: an answer inside them is the real service, not a proxy.
    pub google_prefixes: Vec<(IpAddr, u8)>,
}

impl Context {
    pub fn result(
        &self,
        address: IpAddr,
        service: &Service,
        check: &Check,
    ) -> Option<&HttpsResult> {
        self.https
            .get(&check_key(address, &service.domain, &check.path))
    }
}

pub fn cloudflare_region(probe: Option<&HttpsResult>) -> Option<String> {
    let probe = probe?;
    if probe.status != Some(200) {
        return None;
    }
    probe.body.lines().find_map(|line| {
        let loc = line.trim_end().strip_prefix("loc=")?;
        (loc.len() == 2
            && loc
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
        .then(|| loc.to_string())
    })
}

pub fn is_cloudflare_challenge(probe: &HttpsResult) -> bool {
    probe
        .header("cf-mitigated")
        .is_some_and(|v| v.eq_ignore_ascii_case("challenge"))
}

pub fn is_cloudflare(probe: &HttpsResult) -> bool {
    probe.header("cf-ray").is_some()
        || probe
            .header("server")
            .is_some_and(|v| v.eq_ignore_ascii_case("cloudflare"))
}

/// The resolver answered with its own proxy rather than the service's real address: the address
/// is in no /16 network of the reference answers and in no Google front-end network.
pub fn is_proxied(address: IpAddr, domain: &str, context: &Context) -> bool {
    if context
        .google_prefixes
        .iter()
        .any(|(net, len)| net::in_prefix(address, *net, *len))
    {
        return false;
    }
    let IpAddr::V4(v4) = address else { return true };
    let reference = context
        .reference
        .get(domain)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    !reference
        .iter()
        .any(|r| matches!(r, IpAddr::V4(r4) if net::net16(*r4) == net::net16(v4)))
}

fn error_text(probe: &HttpsResult) -> String {
    let key = format!("ProbeError.{}", probe.error.key());
    if probe.detail.is_empty() {
        key
    } else {
        format!("{key}|{}", probe.detail)
    }
}

/// Checks that every probe of one address at least produced an HTTP answer.
fn wire_verdict(address: IpAddr, results: &[Option<&HttpsResult>]) -> Option<Verdict> {
    for r in results {
        let Some(r) = r else {
            return Some(Verdict::fail(Reason::NotChecked));
        };
        if !r.tcp_ok {
            return Some(Verdict::new(
                false,
                Reason::Unreachable,
                &[address.to_string(), error_text(r)],
            ));
        }
        if !r.tls_ok {
            return Some(match r.error {
                ProbeError::CertificateInvalid => {
                    Verdict::new(false, Reason::TlsForged, std::slice::from_ref(&r.detail))
                }
                ProbeError::CertificateRevoked => Verdict::fail(Reason::TlsRevoked),
                _ => Verdict::new(false, Reason::TlsBlocked, &[error_text(r)]),
            });
        }
        if r.stalled {
            return Some(Verdict::new(
                false,
                Reason::Stalled,
                std::slice::from_ref(&r.detail),
            ));
        }
        if r.status.is_none() {
            return Some(Verdict::new(false, Reason::NoHttp, &[error_text(r)]));
        }
    }
    None
}

fn status(r: &HttpsResult) -> u16 {
    r.status.unwrap_or(0)
}

fn status_arg(r: &HttpsResult) -> Vec<String> {
    vec![status(r).to_string()]
}

/// Judges one address of a service's answer.
fn judge_address(
    service: &Service,
    address: IpAddr,
    candidate: &HashMap<String, DnsResult>,
    context: &Context,
    depth: u8,
) -> Verdict {
    let results: Vec<Option<&HttpsResult>> = service
        .checks
        .iter()
        .map(|c| context.result(address, service, c))
        .collect();
    if let Some(v) = wire_verdict(address, &results) {
        return v;
    }
    let all: Vec<&HttpsResult> = results.into_iter().flatten().collect();
    let first = all[0];
    let last = all[all.len() - 1];
    let page_incomplete = |r: &HttpsResult| !r.complete && status(r) < 300;
    match service.kind {
        Kind::Cloudflare => {
            let Some(region) = cloudflare_region(Some(first)) else {
                return Verdict::new(false, Reason::NoCloudflare, &status_arg(first));
            };
            if BLOCKED_REGIONS.contains(&region.as_str()) {
                return Verdict::new(false, Reason::RegionBlocked, &[region]);
            }
            if all.len() > 1 && status(last) >= 500 {
                return Verdict::new(false, Reason::HttpStatus, &status_arg(last));
            }
            if all.len() > 1 && page_incomplete(last) {
                return Verdict::fail(Reason::Incomplete);
            }
            Verdict::new(true, Reason::Region, &[region])
        }
        Kind::GoogleWeb => {
            if status(first) >= 400 {
                return Verdict::new(false, Reason::HttpStatus, &status_arg(first));
            }
            if let Some(geo) = service
                .region_from
                .as_ref()
                .and_then(|id| context.services.iter().find(|s| &s.id == id))
                && depth == 0
            {
                let api = judge(geo, candidate, context, 1);
                if api.ok {
                    let mut v = Verdict::fail(Reason::GoogleRegionApiOnly);
                    v.ok = true;
                    v.uncertain = true;
                    return v;
                }
                if api.reason == Reason::GoogleRegionBlocked {
                    return Verdict::fail(Reason::GoogleRegionBlocked);
                }
            }
            if is_proxied(address, &service.domain, context) {
                let mut v = Verdict::fail(Reason::Proxied);
                v.ok = true;
                v.uncertain = true;
                return v;
            }
            Verdict::fail(Reason::DirectGoogle)
        }
        Kind::OpenAiApi => {
            if first.body.contains("unsupported_country") {
                Verdict::fail(Reason::OpenAiRegion)
            } else if status(first) == 401 {
                Verdict::new(true, Reason::ApiResponds, &[])
            } else {
                Verdict::new(false, Reason::HttpStatus, &status_arg(first))
            }
        }
        Kind::AnthropicApi => {
            if !is_proxied(address, &service.domain, context) {
                Verdict::fail(Reason::AnthropicDirect)
            } else if status(first) == 401 {
                Verdict::new(true, Reason::ApiResponds, &[])
            } else if status(first) == 403 {
                Verdict::fail(Reason::AnthropicRegion)
            } else {
                Verdict::new(false, Reason::HttpStatus, &status_arg(first))
            }
        }
        Kind::GoogleApi => {
            if first.body.contains("location is not supported") {
                Verdict::fail(Reason::GoogleRegionBlocked)
            } else if first.body.contains("API key not valid")
                || first.body.contains("API_KEY_INVALID")
            {
                Verdict::new(true, Reason::ApiResponds, &[])
            } else {
                Verdict::new(false, Reason::HttpStatus, &status_arg(first))
            }
        }
        Kind::Generic => {
            if let Some(region) = cloudflare_region(Some(first)) {
                if BLOCKED_REGIONS.contains(&region.as_str()) {
                    return Verdict::new(false, Reason::RegionBlocked, &[region]);
                }
                if all.len() > 1 && status(last) >= 500 {
                    return Verdict::new(false, Reason::HttpStatus, &status_arg(last));
                }
                return Verdict::new(true, Reason::Region, &[region]);
            }
            if is_proxied(address, &service.domain, context) {
                return Verdict::new(true, Reason::Proxied, &[]);
            }
            if all.iter().any(|r| matches!(status(r), 403 | 451)) {
                return Verdict::new(false, Reason::NotProxiedStatus, &status_arg(first));
            }
            Verdict::new(true, Reason::Direct, &[])
        }
        Kind::Strict => {
            let trace = context
                .https
                .get(&check_key(address, &service.domain, "/cdn-cgi/trace"));
            let region = cloudflare_region(trace);
            if let Some(region) = &region
                && BLOCKED_REGIONS.contains(&region.as_str())
            {
                return Verdict::new(false, Reason::RegionBlocked, std::slice::from_ref(region));
            }
            if matches!(status(last), 403 | 451) && !is_cloudflare_challenge(last) {
                return Verdict::new(false, Reason::BlockedStatus, &status_arg(last));
            }
            if status(last) >= 500 {
                return Verdict::new(false, Reason::HttpStatus, &status_arg(last));
            }
            if page_incomplete(last) {
                return Verdict::fail(Reason::Incomplete);
            }
            match region {
                Some(region) => Verdict::new(true, Reason::Region, &[region]),
                None if is_proxied(address, &service.domain, context) => {
                    Verdict::new(true, Reason::Proxied, &[])
                }
                None => Verdict::new(true, Reason::Direct, &[]),
            }
        }
    }
}

/// Judges a service through one candidate: the first of up to three answered addresses that
/// passes wins; otherwise the verdict of the first address is reported.
pub fn judge(
    service: &Service,
    candidate: &HashMap<String, DnsResult>,
    context: &Context,
    depth: u8,
) -> Verdict {
    let Some(answer) = candidate.get(&service.id) else {
        return Verdict::fail(Reason::NoData);
    };
    if !answer.ok() {
        return match answer.error {
            ProbeError::Blackholed => Verdict::fail(Reason::Blackholed),
            ProbeError::PrivateAnswer => Verdict::fail(Reason::PrivateAnswer),
            e => Verdict::new(
                false,
                Reason::DnsNoAnswer,
                &[format!("ProbeError.{}", e.key())],
            ),
        };
    }
    let mut first = None;
    for address in answer.addresses.iter().take(ADDRESSES_TRIED) {
        let mut v = judge_address(service, *address, candidate, context, depth);
        v.address = Some(*address);
        if v.ok {
            return v;
        }
        first.get_or_insert(v);
    }
    first.unwrap_or_else(|| Verdict::fail(Reason::NoData))
}

/// The HTTPS requests needed to judge a service through an answer.
pub fn requests_for(service: &Service, answer: &DnsResult) -> Vec<HttpsRequest> {
    if !answer.ok() {
        return Vec::new();
    }
    answer
        .addresses
        .iter()
        .take(ADDRESSES_TRIED)
        .flat_map(|a| {
            service
                .checks
                .iter()
                .map(move |c| https_request(*a, service, c))
        })
        .collect()
}

/// For user domains served by Cloudflare: the region check to make in a second round.
pub fn followup_requests(
    service: &Service,
    answer: &DnsResult,
    context: &Context,
) -> Vec<HttpsRequest> {
    if service.kind != Kind::Strict || !answer.ok() {
        return Vec::new();
    }
    let trace = Check {
        path: "/cdn-cgi/trace".into(),
        max_bytes: 8192,
        headers: Vec::new(),
    };
    answer
        .addresses
        .iter()
        .take(ADDRESSES_TRIED)
        .filter(|a| {
            service
                .checks
                .iter()
                .any(|c| context.result(**a, service, c).is_some_and(is_cloudflare))
        })
        .map(|a| https_request(*a, service, &trace))
        .collect()
}

/// A resolver being judged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub address: IpAddr,
    pub provider: Provider,
    pub alive: bool,
    pub dns_ms: Option<f64>,
    pub dns: HashMap<String, DnsResult>,
    pub verdicts: HashMap<String, Verdict>,
    pub tls_ms: Option<f64>,
    pub score: f64,
    /// Which gating services work, as a string of 0 and 1.
    pub mask: String,
    pub gating_ok: usize,
    pub api_ok: usize,
    pub doh_template: Option<String>,
}

impl Candidate {
    pub fn new(address: IpAddr, provider: Provider) -> Self {
        Candidate {
            address,
            provider,
            alive: false,
            dns_ms: None,
            dns: HashMap::new(),
            verdicts: HashMap::new(),
            tls_ms: None,
            score: f64::MIN,
            mask: String::new(),
            gating_ok: 0,
            api_ok: 0,
            doh_template: None,
        }
    }

    pub fn works(&self, id: &str) -> bool {
        self.verdicts.get(id).is_some_and(|v| v.ok)
    }
}

pub fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    Some(values[values.len() / 2])
}

/// Fills in the verdicts and the TLS latency, then scores the candidate.
pub fn measure(candidate: &mut Candidate, context: &Context) {
    let mut tls = Vec::new();
    for service in &context.services {
        let verdict = judge(service, &candidate.dns, context, 0);
        if verdict.ok
            && service.mode != Mode::Off
            && let Some(address) = verdict.address
        {
            tls.extend(
                service
                    .checks
                    .iter()
                    .filter_map(|c| context.result(address, service, c))
                    .filter_map(|r| r.tls_ms),
            );
        }
        candidate.verdicts.insert(service.id.clone(), verdict);
    }
    candidate.tls_ms = median(&mut tls);
    score(candidate, &context.services);
}

/// Recomputes the score from the existing verdicts, so a change of service modes needs no new
/// probes. Working weight comes first; DNS and TLS latency only break ties, an unmeasured one
/// costing 3 s.
pub fn score(candidate: &mut Candidate, services: &[Service]) {
    let gating_ids: Vec<&str> = gating(services).iter().map(|s| s.id.as_str()).collect();
    let mut weight = 0u32;
    candidate.gating_ok = 0;
    candidate.api_ok = 0;
    for s in services.iter().filter(|s| s.mode != Mode::Off) {
        if !candidate.works(&s.id) {
            continue;
        }
        weight += if s.mode == Mode::Required {
            REQUIRED_WEIGHT
        } else {
            s.weight
        };
        if gating_ids.contains(&s.id.as_str()) {
            candidate.gating_ok += 1;
        } else if s.group == Group::Api {
            candidate.api_ok += 1;
        }
    }
    let cost = candidate.dns_ms.unwrap_or(3000.0) + candidate.tls_ms.unwrap_or(3000.0);
    candidate.score = f64::from(weight) * 10000.0 - cost;
    candidate.mask = gating_ids
        .iter()
        .map(|id| if candidate.works(id) { '1' } else { '0' })
        .collect();
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::services::{built_in, custom};

    pub fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    pub fn provider(id: &str) -> Provider {
        Provider {
            id: id.into(),
            name: id.to_uppercase(),
            hosts: vec![],
            ipv4: vec![],
            doh: vec![],
            source: "test".into(),
        }
    }

    pub fn answer(addresses: &[&str]) -> DnsResult {
        DnsResult {
            answered: true,
            rcode: Some(0),
            addresses: addresses.iter().map(|a| ip(a)).collect(),
            rtt_ms: Some(20.0),
            error: ProbeError::None,
        }
    }

    pub fn http(status: u16, body: &str) -> HttpsResult {
        HttpsResult {
            tcp_ok: true,
            tls_ok: true,
            status: Some(status),
            complete: true,
            body: body.into(),
            tls_ms: Some(50.0),
            ..HttpsResult::default()
        }
    }

    pub fn context(services: Vec<Service>) -> Context {
        let mut reference = HashMap::new();
        for s in &services {
            reference.insert(s.domain.clone(), vec![ip("104.18.32.47")]);
        }
        Context {
            services,
            reference,
            https: HashMap::new(),
            google_prefixes: vec![(ip("142.250.0.0"), 15)],
        }
    }

    fn service(id: &str) -> Service {
        built_in().into_iter().find(|s| s.id == id).unwrap()
    }

    fn set(ctx: &mut Context, address: &str, s: &Service, path: &str, r: HttpsResult) {
        ctx.https.insert(check_key(ip(address), &s.domain, path), r);
    }

    fn verdict(s: &Service, ctx: &Context, addresses: &[&str]) -> Verdict {
        let mut dns = HashMap::new();
        dns.insert(s.id.clone(), answer(addresses));
        judge(s, &dns, ctx, 0)
    }

    #[test]
    fn cloudflare_services() {
        let chat = service("chatgpt");
        let mut ctx = context(vec![chat.clone()]);
        set(
            &mut ctx,
            "5.5.5.5",
            &chat,
            "/cdn-cgi/trace",
            http(200, "ip=1\nloc=DE\n"),
        );
        set(&mut ctx, "5.5.5.5", &chat, "/", http(200, "<html>"));
        let v = verdict(&chat, &ctx, &["5.5.5.5"]);
        assert!(
            v.ok && v.reason == Reason::Region
                && v.args == ["DE"]
                && v.address == Some(ip("5.5.5.5"))
        );

        set(
            &mut ctx,
            "6.6.6.6",
            &chat,
            "/cdn-cgi/trace",
            http(200, "loc=RU"),
        );
        set(&mut ctx, "6.6.6.6", &chat, "/", http(200, ""));
        assert_eq!(
            verdict(&chat, &ctx, &["6.6.6.6"]).reason,
            Reason::RegionBlocked
        );
        // The second address works, so the service works.
        let v = verdict(&chat, &ctx, &["6.6.6.6", "5.5.5.5"]);
        assert!(v.ok && v.address == Some(ip("5.5.5.5")));

        set(&mut ctx, "7.7.7.7", &chat, "/cdn-cgi/trace", http(403, ""));
        set(&mut ctx, "7.7.7.7", &chat, "/", http(200, ""));
        assert_eq!(
            verdict(&chat, &ctx, &["7.7.7.7"]).reason,
            Reason::NoCloudflare
        );
        set(
            &mut ctx,
            "8.8.8.8",
            &chat,
            "/cdn-cgi/trace",
            http(200, "loc=NL"),
        );
        set(&mut ctx, "8.8.8.8", &chat, "/", http(502, ""));
        assert_eq!(
            verdict(&chat, &ctx, &["8.8.8.8"]).reason,
            Reason::HttpStatus
        );
        let mut partial = http(200, "<html");
        partial.complete = false;
        set(&mut ctx, "8.8.8.8", &chat, "/", partial);
        assert_eq!(
            verdict(&chat, &ctx, &["8.8.8.8"]).reason,
            Reason::Incomplete
        );
    }

    #[test]
    fn transport_failures() {
        let chat = service("chatgpt");
        let mut ctx = context(vec![chat.clone()]);
        assert_eq!(
            verdict(&chat, &ctx, &["1.0.0.9"]).reason,
            Reason::NotChecked
        );
        let cases = [
            (
                HttpsResult {
                    error: ProbeError::ConnectTimeout,
                    ..HttpsResult::default()
                },
                Reason::Unreachable,
            ),
            (
                HttpsResult {
                    tcp_ok: true,
                    error: ProbeError::CertificateInvalid,
                    detail: "name".into(),
                    ..HttpsResult::default()
                },
                Reason::TlsForged,
            ),
            (
                HttpsResult {
                    tcp_ok: true,
                    error: ProbeError::CertificateRevoked,
                    ..HttpsResult::default()
                },
                Reason::TlsRevoked,
            ),
            (
                HttpsResult {
                    tcp_ok: true,
                    error: ProbeError::TlsReset,
                    detail: "reset".into(),
                    ..HttpsResult::default()
                },
                Reason::TlsBlocked,
            ),
            (
                HttpsResult {
                    tcp_ok: true,
                    tls_ok: true,
                    stalled: true,
                    ..HttpsResult::default()
                },
                Reason::Stalled,
            ),
            (
                HttpsResult {
                    tcp_ok: true,
                    tls_ok: true,
                    error: ProbeError::NoResponse,
                    ..HttpsResult::default()
                },
                Reason::NoHttp,
            ),
        ];
        for (result, reason) in cases {
            set(&mut ctx, "2.2.2.2", &chat, "/cdn-cgi/trace", result.clone());
            set(&mut ctx, "2.2.2.2", &chat, "/", result);
            assert_eq!(verdict(&chat, &ctx, &["2.2.2.2"]).reason, reason);
        }
    }

    #[test]
    fn dns_failures() {
        let chat = service("chatgpt");
        let ctx = context(vec![chat.clone()]);
        assert_eq!(
            judge(&chat, &HashMap::new(), &ctx, 0).reason,
            Reason::NoData
        );
        for (error, reason) in [
            (ProbeError::Blackholed, Reason::Blackholed),
            (ProbeError::PrivateAnswer, Reason::PrivateAnswer),
            (ProbeError::Timeout, Reason::DnsNoAnswer),
        ] {
            let mut dns = HashMap::new();
            dns.insert(
                chat.id.clone(),
                DnsResult {
                    error,
                    ..DnsResult::default()
                },
            );
            assert_eq!(judge(&chat, &dns, &ctx, 0).reason, reason);
        }
    }

    #[test]
    fn google_services() {
        let gemini = service("gemini");
        let api = service("gemini-api");
        let mut ctx = context(vec![gemini.clone(), api.clone()]);
        let mut dns = HashMap::new();
        dns.insert(gemini.id.clone(), answer(&["9.9.9.9"]));
        dns.insert(api.id.clone(), answer(&["9.9.9.9"]));
        set(&mut ctx, "9.9.9.9", &gemini, "/", http(200, ""));
        set(
            &mut ctx,
            "9.9.9.9",
            &api,
            &api.checks[0].path,
            http(400, "API key not valid"),
        );
        let v = judge(&gemini, &dns, &ctx, 0);
        assert!(v.ok && v.uncertain && v.reason == Reason::GoogleRegionApiOnly);
        set(
            &mut ctx,
            "9.9.9.9",
            &api,
            &api.checks[0].path,
            http(400, "User location is not supported"),
        );
        assert_eq!(
            judge(&gemini, &dns, &ctx, 0).reason,
            Reason::GoogleRegionBlocked
        );
        assert_eq!(
            judge(&api, &dns, &ctx, 0).reason,
            Reason::GoogleRegionBlocked
        );
        set(
            &mut ctx,
            "9.9.9.9",
            &api,
            &api.checks[0].path,
            http(500, ""),
        );
        let v = judge(&gemini, &dns, &ctx, 0);
        assert!(v.ok && v.uncertain && v.reason == Reason::Proxied);
        assert_eq!(judge(&api, &dns, &ctx, 0).reason, Reason::HttpStatus);
        dns.insert(gemini.id.clone(), answer(&["142.250.1.1"]));
        set(&mut ctx, "142.250.1.1", &gemini, "/", http(200, ""));
        assert_eq!(judge(&gemini, &dns, &ctx, 0).reason, Reason::DirectGoogle);
        set(&mut ctx, "142.250.1.1", &gemini, "/", http(403, ""));
        assert_eq!(judge(&gemini, &dns, &ctx, 0).reason, Reason::HttpStatus);
    }

    #[test]
    fn api_services() {
        let openai = service("openai-api");
        let anthropic = service("anthropic-api");
        let mut ctx = context(vec![openai.clone(), anthropic.clone()]);
        let path = |s: &Service| s.checks[0].path.clone();
        set(
            &mut ctx,
            "3.3.3.3",
            &openai,
            &path(&openai),
            http(401, "{}"),
        );
        assert_eq!(
            verdict(&openai, &ctx, &["3.3.3.3"]).reason,
            Reason::ApiResponds
        );
        set(
            &mut ctx,
            "3.3.3.3",
            &openai,
            &path(&openai),
            http(403, "unsupported_country"),
        );
        assert_eq!(
            verdict(&openai, &ctx, &["3.3.3.3"]).reason,
            Reason::OpenAiRegion
        );
        set(&mut ctx, "3.3.3.3", &openai, &path(&openai), http(200, ""));
        assert_eq!(
            verdict(&openai, &ctx, &["3.3.3.3"]).reason,
            Reason::HttpStatus
        );
        for (status, reason) in [
            (401, Reason::ApiResponds),
            (403, Reason::AnthropicRegion),
            (500, Reason::HttpStatus),
        ] {
            set(
                &mut ctx,
                "3.3.3.3",
                &anthropic,
                &path(&anthropic),
                http(status, ""),
            );
            assert_eq!(verdict(&anthropic, &ctx, &["3.3.3.3"]).reason, reason);
        }
        set(
            &mut ctx,
            "104.18.1.1",
            &anthropic,
            &path(&anthropic),
            http(401, ""),
        );
        assert_eq!(
            verdict(&anthropic, &ctx, &["104.18.1.1"]).reason,
            Reason::AnthropicDirect
        );
    }

    #[test]
    fn generic_and_strict() {
        let login = service("code-login");
        let site = custom("perplexity.ai", Mode::Required);
        let mut ctx = context(vec![login.clone(), site.clone()]);
        set(
            &mut ctx,
            "4.4.4.4",
            &login,
            "/cdn-cgi/trace",
            http(200, "loc=US"),
        );
        set(&mut ctx, "4.4.4.4", &login, "/", http(200, ""));
        assert_eq!(verdict(&login, &ctx, &["4.4.4.4"]).reason, Reason::Region);
        set(
            &mut ctx,
            "4.4.4.4",
            &login,
            "/cdn-cgi/trace",
            http(200, "loc=CN"),
        );
        assert_eq!(
            verdict(&login, &ctx, &["4.4.4.4"]).reason,
            Reason::RegionBlocked
        );
        set(
            &mut ctx,
            "4.4.4.4",
            &login,
            "/cdn-cgi/trace",
            http(200, "loc=US"),
        );
        set(&mut ctx, "4.4.4.4", &login, "/", http(503, ""));
        assert_eq!(
            verdict(&login, &ctx, &["4.4.4.4"]).reason,
            Reason::HttpStatus
        );
        set(
            &mut ctx,
            "104.18.9.9",
            &login,
            "/cdn-cgi/trace",
            http(404, ""),
        );
        set(&mut ctx, "104.18.9.9", &login, "/", http(451, ""));
        assert_eq!(
            verdict(&login, &ctx, &["104.18.9.9"]).reason,
            Reason::NotProxiedStatus
        );
        set(&mut ctx, "104.18.9.9", &login, "/", http(200, ""));
        assert_eq!(
            verdict(&login, &ctx, &["104.18.9.9"]).reason,
            Reason::Direct
        );
        set(&mut ctx, "4.4.4.5", &login, "/cdn-cgi/trace", http(404, ""));
        set(&mut ctx, "4.4.4.5", &login, "/", http(200, ""));
        assert_eq!(verdict(&login, &ctx, &["4.4.4.5"]).reason, Reason::Proxied);

        let mut page = http(200, "<html>");
        page.headers = vec![("Server".into(), "cloudflare".into())];
        set(&mut ctx, "4.4.4.4", &site, "/", page.clone());
        let mut dns = HashMap::new();
        dns.insert(site.id.clone(), answer(&["4.4.4.4"]));
        assert_eq!(followup_requests(&site, &dns[&site.id], &ctx).len(), 1);
        assert!(followup_requests(&login, &dns[&site.id], &ctx).is_empty());
        assert_eq!(verdict(&site, &ctx, &["4.4.4.4"]).reason, Reason::Proxied);
        set(
            &mut ctx,
            "4.4.4.4",
            &site,
            "/cdn-cgi/trace",
            http(200, "loc=DE"),
        );
        assert_eq!(verdict(&site, &ctx, &["4.4.4.4"]).reason, Reason::Region);
        set(
            &mut ctx,
            "4.4.4.4",
            &site,
            "/cdn-cgi/trace",
            http(200, "loc=RU"),
        );
        assert_eq!(
            verdict(&site, &ctx, &["4.4.4.4"]).reason,
            Reason::RegionBlocked
        );
        ctx.https
            .remove(&check_key(ip("4.4.4.4"), &site.domain, "/cdn-cgi/trace"));
        let mut challenge = http(403, "");
        challenge.headers = vec![("cf-mitigated".into(), "challenge".into())];
        set(&mut ctx, "4.4.4.4", &site, "/", challenge);
        assert_eq!(verdict(&site, &ctx, &["4.4.4.4"]).reason, Reason::Proxied);
        set(&mut ctx, "4.4.4.4", &site, "/", http(451, ""));
        assert_eq!(
            verdict(&site, &ctx, &["4.4.4.4"]).reason,
            Reason::BlockedStatus
        );
        set(&mut ctx, "4.4.4.4", &site, "/", http(500, ""));
        assert_eq!(
            verdict(&site, &ctx, &["4.4.4.4"]).reason,
            Reason::HttpStatus
        );
        let mut cut = http(200, "");
        cut.complete = false;
        set(&mut ctx, "4.4.4.4", &site, "/", cut);
        assert_eq!(
            verdict(&site, &ctx, &["4.4.4.4"]).reason,
            Reason::Incomplete
        );
        set(&mut ctx, "104.18.32.1", &site, "/", http(200, ""));
        assert_eq!(
            verdict(&site, &ctx, &["104.18.32.1"]).reason,
            Reason::Direct
        );
        assert!(is_proxied(ip("2a00::1"), "x", &ctx));
    }

    #[test]
    fn requests_and_scores() {
        let table = built_in();
        let chat = table[0].clone();
        assert_eq!(
            requests_for(
                &chat,
                &answer(&["1.0.0.1", "1.0.0.2", "1.0.0.3", "1.0.0.4"])
            )
            .len(),
            6
        );
        assert!(requests_for(&chat, &DnsResult::default()).is_empty());
        assert!(
            followup_requests(
                &custom("a.example", Mode::Required),
                &DnsResult::default(),
                &context(vec![])
            )
            .is_empty()
        );

        let mut ctx = context(table.clone());
        set(
            &mut ctx,
            "5.5.5.5",
            &chat,
            "/cdn-cgi/trace",
            http(200, "loc=DE"),
        );
        set(&mut ctx, "5.5.5.5", &chat, "/", http(200, ""));
        let mut c = Candidate::new(ip("1.2.3.4"), provider("p"));
        c.dns.insert("chatgpt".into(), answer(&["5.5.5.5"]));
        c.dns_ms = Some(40.0);
        measure(&mut c, &ctx);
        assert!(c.works("chatgpt") && !c.works("claude"));
        assert_eq!(c.mask, "100");
        assert_eq!(c.gating_ok, 1);
        assert_eq!(c.tls_ms, Some(50.0));
        assert_eq!(c.score, 1000.0 * 10000.0 - 90.0);
        assert_eq!(median(&mut []), None);
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(Reason::Region.key(), "Verdict.Region");
        let mut empty = Candidate::new(ip("1.2.3.5"), provider("p"));
        score(&mut empty, &table);
        assert_eq!(empty.score, -6000.0);
    }
}
