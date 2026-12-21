//! The run log: every event of a run, localized, with its time. Only logs this program created are
//! ever deleted, and an existing file is never written over.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use aidns_core::flow::{Event, Level, Reporter};
use aidns_core::text::{self, Lang};

pub const KEEP: usize = 20;
const HEADER: &str = "AI-DNS log";

pub struct LogFile {
    file: File,
    pub path: PathBuf,
    lang: Lang,
    started: Instant,
    trace: bool,
}

fn bears_our_mark(path: &Path, action: &str) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some(rest) = name
        .strip_prefix(&format!("{action}-"))
        .and_then(|r| r.strip_suffix(".log"))
    else {
        return false;
    };
    let parts: Vec<&str> = rest.split('-').collect();
    let shape = parts.len() == 3
        && parts[0].len() == 8
        && parts[1].len() == 6
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    shape && fs::read(path).is_ok_and(|b| b.starts_with(HEADER.as_bytes()))
}

/// Deletes the oldest logs of an action beyond `keep`, touching only files it recognises.
pub fn prune(dir: &Path, action: &str, keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut ours: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| bears_our_mark(p, action))
        .collect();
    ours.sort();
    let excess = ours.len().saturating_sub(keep);
    for path in ours.into_iter().take(excess) {
        if !aidns_system::files::is_link(&path) {
            let _ = fs::remove_file(path);
        }
    }
}

impl LogFile {
    /// Creates `<dir>/<action>-<yyyymmdd>-<hhmmss>-<pid>.log`.
    pub fn create(
        dir: &Path,
        action: &str,
        stamp: &str,
        lang: Lang,
        trace: bool,
    ) -> std::io::Result<LogFile> {
        aidns_system::files::check_path(dir).map_err(|e| std::io::Error::other(e.to_string()))?;
        fs::create_dir_all(dir)?;
        let digits: String = stamp.chars().filter(char::is_ascii_digit).collect();
        let (date, time) = digits.split_at(digits.len().min(8));
        let path = dir.join(format!(
            "{action}-{date}-{:0<6}-{}.log",
            &time[..time.len().min(6)],
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&path)?;
        writeln!(file, "{HEADER} {} {action} {stamp}", crate::config::VERSION)?;
        prune(dir, action, KEEP);
        Ok(LogFile {
            file,
            path,
            lang,
            started: Instant::now(),
            trace,
        })
    }

    pub fn line(&mut self, level: &str, text: &str) {
        let _ = writeln!(
            self.file,
            "{:>8.2} {level:<5} {text}",
            self.started.elapsed().as_secs_f64()
        );
    }
}

impl Reporter for LogFile {
    fn event(&mut self, event: Event) {
        if event.level == Level::Trace && !self.trace {
            return;
        }
        let level = match event.level {
            Level::Step => "STEP",
            Level::Ok => "OK",
            Level::Warn => "WARN",
            Level::Fail => "FAIL",
            Level::Note => "NOTE",
            Level::Detail => "INFO",
            Level::Trace => "TRACE",
        };
        let text = text::format(self.lang, &event.key, &event.args);
        self.line(level, &text);
    }
}

/// Sends every event to two reporters.
pub struct Tee<'a> {
    pub first: &'a mut dyn Reporter,
    pub second: Option<&'a mut dyn Reporter>,
}

impl Reporter for Tee<'_> {
    fn event(&mut self, event: Event) {
        if let Some(second) = self.second.as_mut() {
            second.event(event.clone());
        }
        self.first.event(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aidns_core::flow::Collector;

    fn event(level: Level, key: &str) -> Event {
        Event {
            level,
            key: key.into(),
            args: vec!["x".into()],
        }
    }

    #[test]
    fn writes_and_prunes_only_its_own_logs() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("enable-20260101-000000-1.log"), "not ours").unwrap();
        fs::write(dir.path().join("enable-notes.log"), "user file").unwrap();
        for i in 0..KEEP + 2 {
            fs::write(
                dir.path().join(format!("enable-20260101-0000{i:02}-9.log")),
                format!("{HEADER} old"),
            )
            .unwrap();
        }
        let mut log = LogFile::create(
            dir.path(),
            "enable",
            "2026-11-27T10:00:00Z",
            Lang::En,
            false,
        )
        .unwrap();
        log.event(event(Level::Ok, "Rollback.Done"));
        log.event(event(Level::Trace, "Trace"));
        let mut traced = LogFile::create(
            &dir.path().join("t"),
            "status",
            "2026-11-27T10:00:01Z",
            Lang::Ru,
            true,
        )
        .unwrap();
        traced.event(event(Level::Trace, "Trace"));
        for level in [
            Level::Step,
            Level::Warn,
            Level::Fail,
            Level::Note,
            Level::Detail,
        ] {
            traced.event(event(level, "Trace"));
        }
        let text = fs::read_to_string(&log.path).unwrap();
        assert!(
            text.starts_with("AI-DNS log")
                && text.contains("OK    Rolled back: x.")
                && !text.contains("TRACE")
        );
        assert!(
            fs::read_to_string(&traced.path)
                .unwrap()
                .contains("TRACE x")
        );
        let remaining: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            remaining.contains(&"enable-20260101-000000-1.log".to_string())
                && remaining.contains(&"enable-notes.log".to_string())
        );
        assert_eq!(
            remaining
                .iter()
                .filter(|n| n.starts_with("enable-2026"))
                .count(),
            KEEP + 1
        );
        assert!(
            LogFile::create(
                dir.path(),
                "enable",
                "2026-11-27T10:00:00Z",
                Lang::En,
                false
            )
            .is_err(),
            "never overwrites"
        );
        prune(&dir.path().join("missing"), "enable", 1);
    }

    #[test]
    fn tee_sends_to_both() {
        let mut a = Collector::default();
        let mut b = Collector::default();
        {
            let mut tee = Tee {
                first: &mut a,
                second: Some(&mut b),
            };
            tee.event(event(Level::Ok, "K"));
        }
        let mut tee = Tee {
            first: &mut a,
            second: None,
        };
        tee.event(event(Level::Ok, "K"));
        assert_eq!((a.events.len(), b.events.len()), (2, 1));
    }
}
