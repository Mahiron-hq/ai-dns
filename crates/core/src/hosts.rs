//! Editing the hosts file without touching any byte outside the edited lines.

use std::net::IpAddr;

use crate::domain;

pub const MARKER: &str = "# AIDNS-disabled: ";

/// An active hosts entry for one of the checked domains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub line: usize,
    pub text: String,
    pub address: Option<IpAddr>,
    pub names: Vec<String>,
}

impl Entry {
    /// An entry that maps a name to a public address is almost always someone's way to reach a
    /// blocked service, not a leftover; it is worth asking about before disabling it.
    pub fn looks_deliberate(&self) -> bool {
        self.address.is_some_and(crate::net::is_public)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    /// UTF-8 with or without BOM, or a single-byte code page: both are ASCII-compatible.
    Bytes,
    Utf16Le,
}

/// A hosts file split into lines that keep their own line endings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostsFile {
    encoding: Encoding,
    prefix: Vec<u8>,
    lines: Vec<(Vec<u8>, Vec<u8>)>,
}

fn split(text: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    text.split_inclusive(|b| *b == b'\n')
        .map(|chunk| {
            let ending = if chunk.ends_with(b"\r\n") {
                2
            } else if chunk.ends_with(b"\n") {
                1
            } else {
                0
            };
            (
                chunk[..chunk.len() - ending].to_vec(),
                chunk[chunk.len() - ending..].to_vec(),
            )
        })
        .collect()
}

impl HostsFile {
    pub fn parse(bytes: &[u8]) -> HostsFile {
        if bytes.starts_with(&[0xFF, 0xFE]) {
            let units: Vec<u16> = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect();
            let text = String::from_utf16_lossy(&units);
            return HostsFile {
                encoding: Encoding::Utf16Le,
                prefix: vec![0xFF, 0xFE],
                lines: split(text.as_bytes()),
            };
        }
        let bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
        let start = if bom { 3 } else { 0 };
        HostsFile {
            encoding: Encoding::Bytes,
            prefix: bytes[..start].to_vec(),
            lines: split(&bytes[start..]),
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut body = Vec::new();
        for (content, ending) in &self.lines {
            body.extend_from_slice(content);
            body.extend_from_slice(ending);
        }
        let mut out = self.prefix.clone();
        match self.encoding {
            Encoding::Bytes => out.extend_from_slice(&body),
            Encoding::Utf16Le => {
                for unit in String::from_utf8_lossy(&body).encode_utf16() {
                    out.extend_from_slice(&unit.to_le_bytes());
                }
            }
        }
        out
    }

    /// Active entries mapping a name inside any of `domains`.
    pub fn managed_entries(&self, domains: &[String]) -> Vec<Entry> {
        let mut found = Vec::new();
        for (index, (content, _)) in self.lines.iter().enumerate() {
            let text = String::from_utf8_lossy(content);
            let data = text.split('#').next().unwrap_or("").trim();
            let tokens: Vec<&str> = data.split_whitespace().collect();
            if tokens.len() < 2 || text.trim_start().starts_with('#') {
                continue;
            }
            let names: Vec<String> = tokens[1..]
                .iter()
                .map(|t| t.trim_end_matches('.').to_ascii_lowercase())
                .filter(|n| domains.iter().any(|d| domain::is_within(n, d)))
                .collect();
            if !names.is_empty() {
                found.push(Entry {
                    line: index,
                    text: text.to_string(),
                    address: tokens[0].parse().ok(),
                    names,
                });
            }
        }
        found
    }

    /// Comments out the given lines with the marker. Returns how many changed.
    pub fn disable(&mut self, lines: &[usize]) -> usize {
        let mut count = 0;
        for &index in lines {
            if let Some((content, _)) = self.lines.get_mut(index)
                && !content.starts_with(MARKER.as_bytes())
            {
                let mut marked = MARKER.as_bytes().to_vec();
                marked.extend_from_slice(content);
                *content = marked;
                count += 1;
            }
        }
        count
    }

    /// Removes the marker from lines that carry it. With `delete`, drops those lines instead.
    pub fn restore(&mut self, delete: bool) -> usize {
        let marker = MARKER.as_bytes();
        let before = self.lines.len();
        let mut restored = 0;
        if delete {
            self.lines
                .retain(|(content, _)| !content.starts_with(marker));
            return before - self.lines.len();
        }
        for (content, _) in &mut self.lines {
            if content.starts_with(marker) {
                content.drain(..marker.len());
                restored += 1;
            }
        }
        restored
    }

    pub fn marked_count(&self) -> usize {
        self.lines
            .iter()
            .filter(|(c, _)| c.starts_with(MARKER.as_bytes()))
            .count()
    }
}

/// The registrable names whose hosts entries would override the smart DNS.
pub fn managed_domains(namespaces: &[String]) -> Vec<String> {
    let mut domains: Vec<String> = Vec::new();
    for n in namespaces {
        let d = n.trim_start_matches('.').to_ascii_lowercase();
        if !domains.contains(&d) {
            domains.push(d);
        }
    }
    domains
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domains() -> Vec<String> {
        managed_domains(&[
            "chatgpt.com".into(),
            ".chatgpt.com".into(),
            "claude.ai".into(),
        ])
    }

    #[test]
    fn finds_and_disables_only_active_managed_entries() {
        let text = b"# comment chatgpt.com\r\n127.0.0.1 localhost\r\n0.0.0.0 chatgpt.com # block\r\n104.18.1.1 claude.ai www.claude.ai\n  # 1.2.3.4 claude.ai\r\n1.1.1.1 notchatgpt.com\r\nbad\n10.0.0.1 x.claude.ai.";
        let mut file = HostsFile::parse(text);
        let entries = file.managed_entries(&domains());
        assert_eq!(
            entries.iter().map(|e| e.line).collect::<Vec<_>>(),
            vec![2, 3, 7]
        );
        assert!(!entries[0].looks_deliberate());
        assert!(entries[1].looks_deliberate());
        assert_eq!(entries[1].names, vec!["claude.ai", "www.claude.ai"]);
        assert!(!entries[2].looks_deliberate());
        assert_eq!(file.disable(&[2, 3, 2, 99]), 2);
        assert_eq!(file.marked_count(), 2);
        let out = file.to_bytes();
        assert!(out.starts_with(
            b"# comment chatgpt.com\r\n127.0.0.1 localhost\r\n# AIDNS-disabled: 0.0.0.0"
        ));
        assert!(out.ends_with(b"10.0.0.1 x.claude.ai."));
        let mut again = HostsFile::parse(&out);
        assert_eq!(again.restore(false), 2);
        assert_eq!(again.to_bytes(), text.to_vec());
        assert_eq!(again.restore(false), 0);
        let mut deleting = HostsFile::parse(&out);
        assert_eq!(deleting.restore(true), 2);
        assert_eq!(deleting.lines.len(), 6);
    }

    #[test]
    fn keeps_every_encoding_byte_for_byte() {
        let samples: Vec<Vec<u8>> = vec![
            b"127.0.0.1 a\n".to_vec(),
            b"\xEF\xBB\xBF127.0.0.1 a\r\n# \xD1\x82\r\n".to_vec(),
            b"# \xE2\xF1\xE5 cp1251\r\n1.1.1.1 b".to_vec(),
            {
                let mut v = vec![0xFF, 0xFE];
                for u in "1.1.1.1 claude.ai\r\n# тест\r\n".encode_utf16() {
                    v.extend_from_slice(&u.to_le_bytes());
                }
                v
            },
            Vec::new(),
        ];
        for sample in samples {
            assert_eq!(HostsFile::parse(&sample).to_bytes(), sample);
        }
        let mut utf16 = HostsFile::parse(&{
            let mut v = vec![0xFF, 0xFE];
            for u in "1.1.1.1 claude.ai\r\n".encode_utf16() {
                v.extend_from_slice(&u.to_le_bytes());
            }
            v
        });
        assert_eq!(utf16.disable(&[0]), 1);
        let decoded: Vec<u16> = utf16.to_bytes()[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        assert_eq!(
            String::from_utf16_lossy(&decoded),
            "# AIDNS-disabled: 1.1.1.1 claude.ai\r\n"
        );
    }
}
