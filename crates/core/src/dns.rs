//! DNS wire format (RFC 1035) for A and AAAA lookups. Parsing is strict: a packet that is malformed
//! anywhere is rejected as a whole.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::net;

pub const TYPE_A: u16 = 1;
pub const TYPE_CNAME: u16 = 5;
pub const TYPE_AAAA: u16 = 28;
const CLASS_IN: u16 = 1;
const MAX_NAME: usize = 253;
const MAX_POINTER_JUMPS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WireError {
    #[error("invalid DNS name")]
    InvalidName,
    #[error("packet is truncated or malformed")]
    Malformed,
    #[error("packet is a query, not a response")]
    NotResponse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub id: u16,
    pub rcode: u8,
    pub truncated: bool,
    pub question: Option<(String, u16)>,
    pub addresses: Vec<IpAddr>,
}

/// Builds a recursive query for one name and type.
pub fn build_query(name: &str, id: u16, qtype: u16) -> Result<Vec<u8>, WireError> {
    let trimmed = name.strip_suffix('.').unwrap_or(name);
    if trimmed.is_empty() || trimmed.len() > MAX_NAME {
        return Err(WireError::InvalidName);
    }
    let mut packet = Vec::with_capacity(18 + trimmed.len());
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&[0x01, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0]);
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 || !label.is_ascii() {
            return Err(WireError::InvalidName);
        }
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&qtype.to_be_bytes());
    packet.extend_from_slice(&CLASS_IN.to_be_bytes());
    Ok(packet)
}

/// Prefixes a message with its length for DNS over TCP.
pub fn tcp_frame(message: &[u8]) -> Vec<u8> {
    let mut framed = Vec::with_capacity(message.len() + 2);
    framed.extend_from_slice(&(message.len() as u16).to_be_bytes());
    framed.extend_from_slice(message);
    framed
}

fn read_u16(b: &[u8], p: usize) -> Result<u16, WireError> {
    match b.get(p..p + 2) {
        Some(s) => Ok(u16::from_be_bytes([s[0], s[1]])),
        None => Err(WireError::Malformed),
    }
}

/// Reads a possibly compressed name starting at `p`; returns it and the position after it.
fn read_name(b: &[u8], mut p: usize) -> Result<(String, usize), WireError> {
    let mut name = String::new();
    let mut resume = None;
    let mut jumps = 0;
    loop {
        let len = *b.get(p).ok_or(WireError::Malformed)? as usize;
        if len == 0 {
            p += 1;
            break;
        }
        if len & 0xC0 == 0xC0 {
            let low = *b.get(p + 1).ok_or(WireError::Malformed)? as usize;
            jumps += 1;
            if jumps > MAX_POINTER_JUMPS {
                return Err(WireError::Malformed);
            }
            resume.get_or_insert(p + 2);
            p = ((len & 0x3F) << 8) | low;
            continue;
        }
        if len & 0xC0 != 0 {
            return Err(WireError::Malformed);
        }
        let label = b.get(p + 1..p + 1 + len).ok_or(WireError::Malformed)?;
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(&String::from_utf8_lossy(label));
        if name.len() > 255 {
            return Err(WireError::Malformed);
        }
        p += 1 + len;
    }
    Ok((name, resume.unwrap_or(p)))
}

/// Decodes a complete response. Every section must parse to the last byte.
pub fn parse_response(b: &[u8]) -> Result<Response, WireError> {
    if b.len() < 12 {
        return Err(WireError::Malformed);
    }
    if b[2] & 0x80 == 0 {
        return Err(WireError::NotResponse);
    }
    let id = read_u16(b, 0)?;
    let truncated = b[2] & 0x02 != 0;
    let rcode = b[3] & 0x0F;
    let questions = read_u16(b, 4)?;
    let answers = read_u16(b, 6)?;
    let authority = read_u16(b, 8)?;
    let additional = read_u16(b, 10)?;

    let mut p = 12;
    let mut question = None;
    for i in 0..questions {
        let (name, next) = read_name(b, p)?;
        let qtype = read_u16(b, next)?;
        let qclass = read_u16(b, next + 2)?;
        if i == 0 && qclass == CLASS_IN {
            question = Some((name, qtype));
        }
        p = next + 4;
    }
    // Owner name, then the address or the CNAME target.
    let mut records: Vec<(String, Result<IpAddr, String>)> = Vec::new();
    for i in 0..(answers as usize + authority as usize + additional as usize) {
        let (owner, next) = read_name(b, p)?;
        let rtype = read_u16(b, next)?;
        let class = read_u16(b, next + 2)?;
        let length = read_u16(b, next + 8)? as usize;
        let data = b
            .get(next + 10..next + 10 + length)
            .ok_or(WireError::Malformed)?;
        if i < answers as usize && class == CLASS_IN {
            match (rtype, length) {
                (TYPE_A, 4) => records.push((
                    owner,
                    Ok(IpAddr::V4(Ipv4Addr::new(
                        data[0], data[1], data[2], data[3],
                    ))),
                )),
                (TYPE_AAAA, 16) => {
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(data);
                    records.push((owner, Ok(IpAddr::V6(Ipv6Addr::from(octets)))));
                }
                (TYPE_A, _) | (TYPE_AAAA, _) => return Err(WireError::Malformed),
                (TYPE_CNAME, _) => {
                    let (target, end) = read_name(b, next + 10)?;
                    if end != next + 10 + length {
                        return Err(WireError::Malformed);
                    }
                    records.push((owner, Err(target)));
                }
                _ => {}
            }
        }
        p = next + 10 + length;
    }
    if p != b.len() {
        return Err(WireError::Malformed);
    }
    let addresses = question
        .as_ref()
        .map(|(name, _)| chain(name, &records))
        .unwrap_or_default();
    Ok(Response {
        id,
        rcode,
        truncated,
        question,
        addresses,
    })
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim_end_matches('.')
        .eq_ignore_ascii_case(b.trim_end_matches('.'))
}

/// The addresses that belong to `name`, following its CNAME chain; records for other names are
/// not trusted.
fn chain(name: &str, records: &[(String, Result<IpAddr, String>)]) -> Vec<IpAddr> {
    let mut current = name.to_string();
    let mut addresses = Vec::new();
    for _ in 0..=records.len() {
        addresses.extend(records.iter().filter_map(|(owner, data)| match data {
            Ok(address) if same_name(owner, &current) => Some(*address),
            _ => None,
        }));
        let next = records.iter().find_map(|(owner, data)| match data {
            Err(target) if same_name(owner, &current) => Some(target.clone()),
            _ => None,
        });
        match next {
            Some(target) if !same_name(&target, name) => current = target,
            _ => break,
        }
    }
    addresses
}

/// What a resolver's answer means for a service lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum AnswerKind {
    /// Public addresses were returned.
    Usable,
    /// Only 0.0.0.0, loopback or :: : the resolver dropped the domain.
    Blackholed,
    /// Only private or special-use addresses: never connected to.
    PrivateOnly,
    /// No address records.
    Empty,
    /// The name does not exist (RCODE 3).
    NxDomain,
    /// The server refused to answer (RCODE 5).
    Refused,
    /// Any other non-zero response code.
    ServerFailure,
    /// The answer did not fit and must be repeated over TCP.
    Truncated,
}

/// Splits an answer into public addresses and its meaning. A non-zero RCODE or the TC flag win over
/// any addresses in the packet.
pub fn classify(response: &Response) -> (AnswerKind, Vec<IpAddr>) {
    if response.truncated {
        return (AnswerKind::Truncated, Vec::new());
    }
    match response.rcode {
        0 => {}
        3 => return (AnswerKind::NxDomain, Vec::new()),
        5 => return (AnswerKind::Refused, Vec::new()),
        _ => return (AnswerKind::ServerFailure, Vec::new()),
    }
    let usable: Vec<IpAddr> = response
        .addresses
        .iter()
        .copied()
        .filter(|a| net::is_public(*a))
        .collect();
    if !usable.is_empty() {
        return (AnswerKind::Usable, usable);
    }
    if response.addresses.is_empty() {
        return (AnswerKind::Empty, usable);
    }
    let blackhole = response
        .addresses
        .iter()
        .all(|a| a.is_unspecified() || a.is_loopback());
    (
        if blackhole {
            AnswerKind::Blackholed
        } else {
            AnswerKind::PrivateOnly
        },
        usable,
    )
}

/// Tests whether a response answers the query that was sent: same id and same question.
pub fn matches_query(response: &Response, id: u16, name: &str, qtype: u16) -> bool {
    let expected = name.strip_suffix('.').unwrap_or(name);
    response.id == id
        && response.question.as_ref().is_some_and(|(q, t)| {
            *t == qtype
                && q.strip_suffix('.')
                    .unwrap_or(q)
                    .eq_ignore_ascii_case(expected)
        })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Builds a response to `name` carrying the given A/AAAA addresses and an optional CNAME first.
    pub fn response(
        id: u16,
        name: &str,
        qtype: u16,
        rcode: u8,
        addresses: &[IpAddr],
        cname: bool,
    ) -> Vec<u8> {
        let mut packet = build_query(name, id, qtype).unwrap();
        packet[2] = 0x81;
        packet[3] = 0x80 | rcode;
        let count = addresses.len() as u16 + u16::from(cname);
        packet[6..8].copy_from_slice(&count.to_be_bytes());
        if cname {
            packet.extend_from_slice(&[0xC0, 12]);
            packet.extend_from_slice(&TYPE_CNAME.to_be_bytes());
            packet.extend_from_slice(&[0, 1, 0, 0, 0, 60, 0, 2, 0xC0, 12]);
        }
        for address in addresses {
            packet.extend_from_slice(&[0xC0, 12]);
            let (t, data): (u16, Vec<u8>) = match address {
                IpAddr::V4(v4) => (TYPE_A, v4.octets().to_vec()),
                IpAddr::V6(v6) => (TYPE_AAAA, v6.octets().to_vec()),
            };
            packet.extend_from_slice(&t.to_be_bytes());
            packet.extend_from_slice(&[0, 1, 0, 0, 0, 60]);
            packet.extend_from_slice(&(data.len() as u16).to_be_bytes());
            packet.extend_from_slice(&data);
        }
        packet
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn builds_queries() {
        let q = build_query("chatgpt.com.", 0x1234, TYPE_A).unwrap();
        assert_eq!(&q[..4], &[0x12, 0x34, 0x01, 0x00]);
        assert_eq!(&q[12..], b"\x07chatgpt\x03com\x00\x00\x01\x00\x01");
        assert_eq!(build_query("", 1, TYPE_A), Err(WireError::InvalidName));
        assert_eq!(build_query("a..b", 1, TYPE_A), Err(WireError::InvalidName));
        assert_eq!(
            build_query(&"a".repeat(64), 1, TYPE_A),
            Err(WireError::InvalidName)
        );
        assert_eq!(
            build_query("пример.рф", 1, TYPE_A),
            Err(WireError::InvalidName)
        );
        assert_eq!(
            build_query(&format!("{}.com", "a.".repeat(130)), 1, TYPE_A),
            Err(WireError::InvalidName)
        );
        assert_eq!(tcp_frame(&[1, 2, 3]), vec![0, 3, 1, 2, 3]);
    }

    #[test]
    fn parses_answers_through_compression() {
        let packet = response(
            7,
            "claude.ai",
            TYPE_A,
            0,
            &[ip("1.2.3.4"), ip("5.6.7.8")],
            true,
        );
        let r = parse_response(&packet).unwrap();
        assert_eq!(r.id, 7);
        assert_eq!(r.question, Some(("claude.ai".into(), TYPE_A)));
        assert_eq!(r.addresses, vec![ip("1.2.3.4"), ip("5.6.7.8")]);
        assert!(matches_query(&r, 7, "Claude.AI.", TYPE_A));
        assert!(!matches_query(&r, 8, "claude.ai", TYPE_A));
        assert!(!matches_query(&r, 7, "claude.ai", TYPE_AAAA));
        let v6 =
            parse_response(&response(1, "x.com", TYPE_AAAA, 0, &[ip("2a00::1")], false)).unwrap();
        assert_eq!(v6.addresses, vec![ip("2a00::1")]);
    }

    #[test]
    fn rejects_malformed_packets() {
        assert_eq!(parse_response(&[0; 5]), Err(WireError::Malformed));
        let query = build_query("a.com", 1, TYPE_A).unwrap();
        assert_eq!(parse_response(&query), Err(WireError::NotResponse));
        let good = response(1, "a.com", TYPE_A, 0, &[ip("1.2.3.4")], false);
        // A truncated last record, trailing garbage and a broken address length are all rejected.
        assert_eq!(
            parse_response(&good[..good.len() - 1]),
            Err(WireError::Malformed)
        );
        let mut trailing = good.clone();
        trailing.push(0);
        assert_eq!(parse_response(&trailing), Err(WireError::Malformed));
        let mut bad_length = good.clone();
        let n = bad_length.len();
        bad_length[n - 5] = 3;
        bad_length.pop();
        assert_eq!(parse_response(&bad_length), Err(WireError::Malformed));
        // A compression pointer loop.
        let mut looped = vec![0, 1, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0];
        looped.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1]);
        assert_eq!(parse_response(&looped), Err(WireError::Malformed));
        // A label with reserved high bits and one running past the end.
        let mut reserved = vec![0, 1, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0, 0x40, 0];
        assert_eq!(parse_response(&reserved), Err(WireError::Malformed));
        reserved[12] = 5;
        assert_eq!(parse_response(&reserved), Err(WireError::Malformed));
        // A pointer missing its second byte, and an overlong name.
        assert_eq!(
            parse_response(&[0, 1, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0, 0xC0]),
            Err(WireError::Malformed)
        );
        let mut long = vec![0, 1, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0];
        for _ in 0..5 {
            long.push(63);
            long.extend_from_slice(&[b'a'; 63]);
        }
        long.extend_from_slice(&[0, 0, 1, 0, 1]);
        assert_eq!(parse_response(&long), Err(WireError::Malformed));
    }

    #[test]
    fn ignores_other_sections_and_classes() {
        let mut packet = response(1, "a.com", TYPE_A, 0, &[ip("1.2.3.4")], false);
        packet[6..8].copy_from_slice(&0u16.to_be_bytes());
        packet[10..12].copy_from_slice(&1u16.to_be_bytes());
        assert!(parse_response(&packet).unwrap().addresses.is_empty());
    }

    #[test]
    fn classifies_answers() {
        let make = |rcode, tc: bool, addresses: &[&str]| {
            let list: Vec<IpAddr> = addresses.iter().map(|a| ip(a)).collect();
            let mut packet = response(1, "a.com", TYPE_A, rcode, &list, false);
            if tc {
                packet[2] |= 0x02;
            }
            classify(&parse_response(&packet).unwrap())
        };
        assert_eq!(
            make(0, false, &["1.2.3.4", "10.0.0.1"]),
            (AnswerKind::Usable, vec![ip("1.2.3.4")])
        );
        assert_eq!(make(0, false, &["0.0.0.0"]).0, AnswerKind::Blackholed);
        assert_eq!(make(0, false, &["127.0.0.1"]).0, AnswerKind::Blackholed);
        assert_eq!(
            make(0, false, &["10.1.1.1", "192.168.1.1"]).0,
            AnswerKind::PrivateOnly
        );
        assert_eq!(make(0, false, &[]).0, AnswerKind::Empty);
        assert_eq!(make(2, false, &["1.2.3.4"]).0, AnswerKind::ServerFailure);
        assert_eq!(make(3, false, &[]).0, AnswerKind::NxDomain);
        assert_eq!(make(5, false, &[]).0, AnswerKind::Refused);
        assert_eq!(make(0, true, &["1.2.3.4"]).0, AnswerKind::Truncated);
    }

    #[test]
    fn only_the_cname_chain_of_the_question_counts() {
        let mut packet = build_query("a.test", 7, TYPE_A).unwrap();
        packet[2] = 0x81;
        packet[3] = 0x80;
        packet[6..8].copy_from_slice(&4u16.to_be_bytes());
        let name = |n: &str| -> Vec<u8> {
            let mut out = Vec::new();
            for label in n.split('.') {
                out.push(label.len() as u8);
                out.extend_from_slice(label.as_bytes());
            }
            out.push(0);
            out
        };
        let record = |packet: &mut Vec<u8>, owner: &[u8], rtype: u16, data: &[u8]| {
            packet.extend_from_slice(owner);
            packet.extend_from_slice(&rtype.to_be_bytes());
            packet.extend_from_slice(&[0, 1, 0, 0, 0, 60]);
            packet.extend_from_slice(&(data.len() as u16).to_be_bytes());
            packet.extend_from_slice(data);
        };
        record(&mut packet, &[0xC0, 12], TYPE_CNAME, &name("b.test"));
        record(&mut packet, &name("B.test"), TYPE_A, &[1, 1, 1, 1]);
        record(&mut packet, &name("evil.test"), TYPE_A, &[6, 6, 6, 6]);
        record(&mut packet, &name("b.test"), TYPE_CNAME, &[0xC0, 12]);
        let response = parse_response(&packet).unwrap();
        assert_eq!(response.addresses, vec![ip("1.1.1.1")]);
        assert!(matches_query(&response, 7, "a.test", TYPE_A));

        let mut chaos = build_query("a.test", 8, TYPE_A).unwrap();
        chaos[2] = 0x81;
        let class = chaos.len() - 1;
        chaos[class] = 3;
        let response = parse_response(&chaos).unwrap();
        assert!(!matches_query(&response, 8, "a.test", TYPE_A));
    }

    #[test]
    fn a_question_cut_short_is_malformed() {
        let mut packet = vec![0x12, 0x34, 0x81, 0x80, 0, 1, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(parse_response(&packet), Err(WireError::Malformed));
        packet.push(0);
        assert_eq!(parse_response(&packet), Err(WireError::Malformed));
    }
}
