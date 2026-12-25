//! A diagnostic archive for bug reports: recent logs, settings and the record of changes, with the
//! computer and user names replaced.

use std::io::Write;
use std::path::{Path, PathBuf};

use aidns_core::platform::Platform;
use aidns_core::text::{self, Lang};

/// Where `needle` starts in `text` at or after `from`, in any letter case, and where it ends.
fn find_any_case(text: &str, needle: &str, from: usize) -> Option<(usize, usize)> {
    text[from..].char_indices().find_map(|(offset, _)| {
        let start = from + offset;
        let mut rest = text[start..].chars();
        let mut end = start;
        for wanted in needle.chars() {
            let c = rest.next()?;
            if !c.to_lowercase().eq(wanted.to_lowercase()) {
                return None;
            }
            end += c.len_utf8();
        }
        Some((start, end))
    })
}

/// Replaces personal names in text, in any letter case: Windows does not keep one.
pub fn anonymize(text: &str, names: &[String]) -> String {
    let mut out = text.to_string();
    for name in names.iter().filter(|n| n.chars().count() >= 2) {
        let mut from = 0;
        while let Some((start, end)) = find_any_case(&out, name, from) {
            out.replace_range(start..end, "<redacted>");
            from = start + "<redacted>".len();
        }
    }
    out
}

fn personal_names(platform: &dyn Platform) -> Vec<String> {
    let mut names = vec![platform.computer_name()];
    for var in ["USERNAME", "USER", "USERDOMAIN"] {
        if let Ok(v) = std::env::var(var) {
            names.push(v);
        }
    }
    names.sort_by_key(|n| std::cmp::Reverse(n.len()));
    names.dedup();
    names
}

/// Builds the archive in memory.
pub fn build(
    platform: &dyn Platform,
    logs: &Path,
    extra: &[(String, Vec<u8>)],
) -> std::io::Result<Vec<u8>> {
    let names = personal_names(platform);
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut add = |name: &str, bytes: &[u8]| -> std::io::Result<()> {
            zip.start_file(name, options)
                .map_err(std::io::Error::other)?;
            zip.write_all(anonymize(&String::from_utf8_lossy(bytes), &names).as_bytes())
        };
        add(
            "about.txt",
            format!(
                "AI-DNS {}\n{} {}\n",
                crate::config::VERSION,
                std::env::consts::OS,
                std::env::consts::ARCH
            )
            .as_bytes(),
        )?;
        for file in [
            platform.settings_path(),
            platform
                .data_dir()
                .join("ledger.json")
                .to_string_lossy()
                .into_owned(),
        ] {
            if let Ok(Some(bytes)) = platform.read_file(&file) {
                let name = Path::new(&file)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                add(&name, &bytes)?;
            }
        }
        let mut recent: Vec<PathBuf> = std::fs::read_dir(logs)
            .map(|d| {
                d.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "log"))
                    .collect()
            })
            .unwrap_or_default();
        recent.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
        for path in recent.iter().rev().take(5) {
            if let Ok(bytes) = std::fs::read(path) {
                add(
                    &format!(
                        "logs/{}",
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    ),
                    &bytes,
                )?;
            }
        }
        for (name, bytes) in extra {
            add(name, bytes)?;
        }
        zip.finish().map_err(std::io::Error::other)?;
    }
    Ok(buffer.into_inner())
}

pub fn default_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default();
    let desktop = home.join("Desktop");
    let dir = if desktop.is_dir() { desktop } else { home };
    dir.join(format!(
        "AI-DNS-report-{}.zip",
        aidns_system::iso_time(aidns_system::unix_now())
            .replace([':', 'T'], "-")
            .trim_end_matches('Z')
    ))
}

pub fn write_report(platform: &dyn Platform, output: Option<PathBuf>, lang: Lang) -> i32 {
    let path = output.unwrap_or_else(default_path);
    let logs = platform.data_dir().join("logs");
    match build(platform, &logs, &[]).and_then(|bytes| std::fs::write(&path, bytes)) {
        Ok(()) => {
            println!(
                "{}",
                text::format(
                    lang,
                    "Report.Written",
                    &[path.to_string_lossy().into_owned()]
                )
            );
            0
        }
        Err(e) => {
            eprintln!("{}", text::format(lang, "Report.Failed", &[e.to_string()]));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aidns_core::platform::fake::{FakePlatform, State};

    #[test]
    fn archives_and_anonymizes() {
        assert_eq!(
            anonymize("PC-DEMO said DEMO", &["PC-DEMO".into(), "x".into()]),
            "<redacted> said DEMO"
        );
        assert_eq!(
            anonymize("C:\\Users\\demo\\x, DEMO, Demo", &["Demo".into()]),
            "C:\\Users\\<redacted>\\x, <redacted>, <redacted>"
        );
        assert_eq!(
            anonymize("ПЁТР и пётр", &["Пётр".into()]),
            "<redacted> и <redacted>"
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("enable-1.log"), "TEST-PC ran").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "skip").unwrap();
        let platform = FakePlatform::windows(State::default());
        platform
            .state
            .borrow_mut()
            .files
            .insert(platform.settings_path(), b"{\"x\":\"TEST-PC\"}".to_vec());
        let bytes = build(
            &platform,
            dir.path(),
            &[("status.json".into(), b"{}".to_vec())],
        )
        .unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let names: Vec<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "about.txt",
                "settings.json",
                "logs/enable-1.log",
                "status.json"
            ]
        );
        let mut log = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("logs/enable-1.log").unwrap(), &mut log)
            .unwrap();
        assert_eq!(log, "<redacted> ran");
        assert!(default_path().to_string_lossy().ends_with(".zip"));
        let out = dir.path().join("r.zip");
        assert_eq!(write_report(&platform, Some(out.clone()), Lang::En), 0);
        assert!(out.exists());
        assert_eq!(
            write_report(
                &platform,
                Some(dir.path().join("missing").join("r.zip")),
                Lang::En
            ),
            1
        );
    }
}
