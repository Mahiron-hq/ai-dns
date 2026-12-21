//! Running system programs with fixed arguments, no shell, a time limit and checked exit codes.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// The error text of a failed run, for messages.
    pub fn describe(&self, program: &str) -> String {
        let text = if self.stderr.trim().is_empty() {
            self.stdout.trim()
        } else {
            self.stderr.trim()
        };
        let code = self
            .code
            .map_or_else(|| "timed out".to_string(), |c| format!("exit code {c}"));
        if text.is_empty() {
            format!("{program}: {code}")
        } else {
            format!("{program}: {code}: {}", text.lines().last().unwrap_or(text))
        }
    }
}

/// Runs `program` with `args`, feeding `input` to its standard input.
pub fn run(
    program: &str,
    args: &[&str],
    input: Option<&[u8]>,
    limit: Duration,
) -> std::io::Result<Output> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    // Written from a thread: a child that fills its output before reading would block both sides.
    let writer = match (input, child.stdin.take()) {
        (Some(data), Some(mut stdin)) => {
            let data = data.to_vec();
            Some(thread::spawn(move || stdin.write_all(&data)))
        }
        _ => None,
    };
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_reader = thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.read_to_end(&mut buffer);
        }
        buffer
    });
    let err_reader = thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(s) = stderr.as_mut() {
            let _ = s.read_to_end(&mut buffer);
        }
        buffer
    });
    let started = Instant::now();
    let code = loop {
        if let Some(status) = child.try_wait()? {
            break status.code();
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(20));
    };
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(Output {
        code,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const SHELL: (&str, &str) = ("cmd", "/C");
    #[cfg(not(windows))]
    const SHELL: (&str, &str) = ("sh", "-c");

    #[test]
    fn runs_programs_and_reports_failures() {
        let ok = run(
            SHELL.0,
            &[SHELL.1, "echo hello"],
            None,
            Duration::from_secs(10),
        )
        .unwrap();
        assert!(ok.success() && ok.stdout.contains("hello"));
        let failed = run(
            SHELL.0,
            &[SHELL.1, "echo broken 1>&2 && exit 3"],
            None,
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(failed.code, Some(3));
        assert!(
            failed.describe("x").contains("exit code 3") && failed.describe("x").contains("broken")
        );
        let quiet = Output {
            code: Some(1),
            stdout: String::new(),
            stderr: String::new(),
        };
        assert_eq!(quiet.describe("x"), "x: exit code 1");
        assert!(
            run(
                "definitely-not-a-program-aidns",
                &[],
                None,
                Duration::from_secs(1)
            )
            .is_err()
        );
    }

    #[test]
    fn feeds_input_and_enforces_the_time_limit() {
        #[cfg(windows)]
        let echo = run(
            "findstr",
            &["x"],
            Some(b"x marks\r\n"),
            Duration::from_secs(10),
        )
        .unwrap();
        #[cfg(not(windows))]
        let echo = run("cat", &[], Some(b"x marks\n"), Duration::from_secs(10)).unwrap();
        assert!(echo.stdout.contains("x marks"));
        #[cfg(not(windows))]
        {
            let big = vec![b'x'; 4 << 20];
            let copied = run("cat", &[], Some(&big), Duration::from_secs(20)).unwrap();
            assert_eq!(copied.stdout.len(), big.len());
        }
        #[cfg(windows)]
        let slow = run(
            "ping",
            &["-n", "5", "127.0.0.1"],
            None,
            Duration::from_millis(300),
        )
        .unwrap();
        #[cfg(not(windows))]
        let slow = run("sleep", &["5"], None, Duration::from_millis(300)).unwrap();
        assert_eq!(slow.code, None);
        assert!(slow.describe("slow").contains("timed out"));
    }
}
