//! Requests and results exchanged with the network layer. The layer itself lives in aidns-probe;
//! here are only the data and the trait, so every decision can be tested without a network.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::dns::AnswerKind;

/// Why a probe failed. `None` means it succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum ProbeError {
    #[default]
    None,
    Timeout,
    Blackholed,
    PrivateAnswer,
    EmptyAnswer,
    NxDomain,
    Refused,
    ServerFailure,
    Malformed,
    ConnectTimeout,
    ConnectRefused,
    ConnectFailed,
    TlsTimeout,
    TlsReset,
    TlsFailed,
    CertificateInvalid,
    CertificateRevoked,
    NoResponse,
    Stalled,
    BadResponse,
    Incomplete,
}

impl ProbeError {
    pub fn from_answer(kind: AnswerKind) -> Self {
        match kind {
            AnswerKind::Usable => ProbeError::None,
            AnswerKind::Blackholed => ProbeError::Blackholed,
            AnswerKind::PrivateOnly => ProbeError::PrivateAnswer,
            AnswerKind::Empty => ProbeError::EmptyAnswer,
            AnswerKind::NxDomain => ProbeError::NxDomain,
            AnswerKind::Refused => ProbeError::Refused,
            AnswerKind::ServerFailure => ProbeError::ServerFailure,
            AnswerKind::Truncated => ProbeError::Malformed,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ProbeError::None => "None",
            ProbeError::Timeout => "Timeout",
            ProbeError::Blackholed => "Blackholed",
            ProbeError::PrivateAnswer => "PrivateAnswer",
            ProbeError::EmptyAnswer => "EmptyAnswer",
            ProbeError::NxDomain => "NxDomain",
            ProbeError::Refused => "Refused",
            ProbeError::ServerFailure => "ServerFailure",
            ProbeError::Malformed => "Malformed",
            ProbeError::ConnectTimeout => "ConnectTimeout",
            ProbeError::ConnectRefused => "ConnectRefused",
            ProbeError::ConnectFailed => "ConnectFailed",
            ProbeError::TlsTimeout => "TlsTimeout",
            ProbeError::TlsReset => "TlsReset",
            ProbeError::TlsFailed => "TlsFailed",
            ProbeError::CertificateInvalid => "CertificateInvalid",
            ProbeError::CertificateRevoked => "CertificateRevoked",
            ProbeError::NoResponse => "NoResponse",
            ProbeError::Stalled => "Stalled",
            ProbeError::BadResponse => "BadResponse",
            ProbeError::Incomplete => "Incomplete",
        }
    }
}

/// Which record type a lookup asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Family {
    V4,
    V6,
}

/// One lookup of `name` at `server` over UDP (with TCP for truncated answers) or, when `doh` is
/// set, through that DNS-over-HTTPS template served at `server`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DnsQuery {
    pub server: IpAddr,
    pub name: String,
    pub family: Family,
    pub doh: Option<String>,
}

impl DnsQuery {
    pub fn udp(server: IpAddr, name: &str) -> Self {
        DnsQuery {
            server,
            name: name.to_string(),
            family: Family::V4,
            doh: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DnsResult {
    /// The server replied at all, even with an error.
    pub answered: bool,
    pub rcode: Option<u8>,
    /// Public addresses only; private and special-use answers never reach the HTTPS probes.
    pub addresses: Vec<IpAddr>,
    pub rtt_ms: Option<f64>,
    pub error: ProbeError,
}

impl DnsResult {
    pub fn ok(&self) -> bool {
        self.error == ProbeError::None && !self.addresses.is_empty()
    }
}

/// An HTTPS GET sent to `address` with `host` as SNI and Host header.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HttpsRequest {
    pub address: IpAddr,
    pub host: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    /// The response body is read up to this size; a longer one counts as fully loaded.
    pub max_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HttpsResult {
    pub tcp_ok: bool,
    pub tls_ok: bool,
    pub status: Option<u16>,
    /// The whole body arrived, or `max_bytes` of it.
    pub complete: bool,
    pub stalled: bool,
    pub headers: Vec<(String, String)>,
    /// The start of the body, as text.
    pub body: String,
    pub connect_ms: Option<f64>,
    pub tls_ms: Option<f64>,
    pub error: ProbeError,
    pub detail: String,
}

impl HttpsResult {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// A download of a small text document (a provider list) over HTTPS from an allowed host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchRequest {
    pub url: String,
    pub max_bytes: usize,
    pub timeout_ms: u64,
    /// Hosts a redirect may lead to.
    pub allowed_hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FetchResult {
    pub ok: bool,
    pub status: Option<u16>,
    pub content: Vec<u8>,
    pub error: String,
}

/// The network as AI-DNS sees it. Every method returns one result per request, in order, and never
/// fails as a whole: individual failures are recorded in the results.
pub trait Network {
    fn dns(&self, queries: &[DnsQuery]) -> Vec<DnsResult>;
    fn https(&self, requests: &[HttpsRequest]) -> Vec<HttpsResult>;
    fn fetch(&self, requests: &[FetchRequest]) -> Vec<FetchResult>;
    /// Resolves names through the operating system, the way applications do.
    fn system_resolve(&self, names: &[String]) -> Vec<Result<Vec<IpAddr>, String>>;
    /// True when a DNS query to an address that cannot answer still gets a reply, which means
    /// port 53 is intercepted on the way (by a DPI tool or the provider).
    fn dns_intercepted(&self) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_queries() {
        let q = DnsQuery::udp("1.1.1.1".parse().unwrap(), "a.com");
        assert_eq!((q.family, q.doh), (Family::V4, None));
    }
}
