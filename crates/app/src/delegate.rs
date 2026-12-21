//! Linux: the window runs as the user, and every change runs `pkexec ai-dns` as root. The two talk
//! in JSON lines: events, questions and the result from the child, answers and a stop from the window.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use aidns_core::flow::actions::Options;
use aidns_core::flow::status::Status;
use aidns_core::flow::{Event, HostsChoice, Interaction, Outcome, Reporter, RequiredChoice};
use aidns_core::hosts::Entry;
use serde::{Deserialize, Serialize};

use crate::gui::worker::{Answer, Message, Question};
use crate::runner::Action;

/// What the root side writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Line {
    Event(Event),
    Ask(Question),
    Done {
        outcome: Outcome,
        status: Option<Box<Status>>,
        log: Option<String>,
    },
}

/// What the window writes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Answer(Answer),
    Stop,
}

/// The command line of a delegated run.
pub fn arguments(action: Action, options: &Options, lang: &str) -> Vec<String> {
    let options = serde_json::to_string(options).unwrap_or_default();
    [
        "--language",
        lang,
        "--non-interactive",
        "delegated",
        action.name(),
        &options,
    ]
    .map(String::from)
    .to_vec()
}

pub fn parse_action(name: &str) -> Option<Action> {
    [
        Action::Enable,
        Action::Update,
        Action::Disable,
        Action::Status,
    ]
    .into_iter()
    .find(|a| a.name() == name)
}

pub fn write_line(out: &mut dyn Write, line: &impl Serialize) {
    if let Ok(text) = serde_json::to_string(line) {
        let _ = writeln!(out, "{text}");
        let _ = out.flush();
    }
}

pub struct JsonReporter;

impl Reporter for JsonReporter {
    fn event(&mut self, event: Event) {
        write_line(&mut std::io::stdout().lock(), &Line::Event(event));
    }
}

/// The root side of the questions: they go out on stdout, answers come in on stdin.
pub struct JsonInteraction {
    answers: Receiver<Answer>,
    stop: Arc<AtomicBool>,
}

impl JsonInteraction {
    pub fn new(input: impl BufRead + Send + 'static) -> JsonInteraction {
        let (sender, answers) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_from_input = stop.clone();
        std::thread::spawn(move || {
            for line in input.lines() {
                let Ok(line) = line else { break };
                match serde_json::from_str(&line) {
                    Ok(Reply::Answer(answer)) => {
                        let _ = sender.send(answer);
                    }
                    Ok(Reply::Stop) => stop_from_input.store(true, Ordering::Relaxed),
                    Err(_) => {}
                }
            }
            // A window that went away cannot answer.
            stop_from_input.store(true, Ordering::Relaxed);
        });
        JsonInteraction { answers, stop }
    }

    fn ask(&self, question: Question) -> Option<Answer> {
        write_line(&mut std::io::stdout().lock(), &Line::Ask(question));
        self.answers.recv().ok()
    }
}

impl Interaction for JsonInteraction {
    fn required_failure(&mut self, missing: &[String]) -> RequiredChoice {
        crate::gui::worker::required_choice(self.ask(Question::Required(missing.to_vec())))
    }

    fn hosts_entries(&mut self, entries: &[Entry]) -> HostsChoice {
        let lines = entries.iter().map(|e| e.text.trim().to_string()).collect();
        crate::gui::worker::hosts_choice(self.ask(Question::Hosts(lines)))
    }

    fn confirm_changes(&mut self, summary: &[String]) -> bool {
        self.ask(Question::Confirm(summary.to_vec())) == Some(Answer::First)
    }

    fn damaged_ledger(&mut self, problem: &str) -> bool {
        self.ask(Question::DamagedLedger(problem.to_string())) == Some(Answer::First)
    }

    fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

#[cfg(target_os = "linux")]
fn fail(sender: &Sender<Message>, key: &str, args: Vec<String>) {
    let _ = sender.send(Message::Event(Event {
        level: aidns_core::flow::Level::Fail,
        key: key.into(),
        args,
    }));
}

/// The window side: reads the child's lines into messages and sends the answers back. Returns
/// when the child is done.
pub fn relay(
    output: impl BufRead,
    mut input: impl Write + Send + 'static,
    sender: &Sender<Message>,
    stop: Arc<AtomicBool>,
) -> bool {
    let (replies, outgoing) = channel::<Reply>();
    let stop_replies = replies.clone();
    let finished = Arc::new(AtomicBool::new(false));
    let finished_watch = finished.clone();
    std::thread::spawn(move || {
        while !finished_watch.load(Ordering::Relaxed) {
            if stop.load(Ordering::Relaxed) {
                let _ = stop_replies.send(Reply::Stop);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
    std::thread::spawn(move || {
        for reply in outgoing {
            write_line(&mut input, &reply);
        }
    });
    let mut done = false;
    for line in output.lines() {
        let Ok(line) = line else { break };
        match serde_json::from_str::<Line>(&line) {
            Ok(Line::Event(event)) => {
                let _ = sender.send(Message::Event(event));
            }
            Ok(Line::Ask(question)) => {
                let (reply, answer) = channel();
                if sender.send(Message::Ask(question, reply)).is_err() {
                    break;
                }
                let answer = answer.recv().unwrap_or(Answer::Third);
                let _ = replies.send(Reply::Answer(answer));
            }
            Ok(Line::Done {
                outcome,
                status,
                log,
            }) => {
                done = true;
                let _ = sender.send(Message::Done {
                    outcome,
                    status,
                    log,
                });
            }
            Err(_) => {}
        }
    }
    finished.store(true, Ordering::Relaxed);
    done
}

/// Runs a change as root through pkexec and relays it to the window.
#[cfg(target_os = "linux")]
pub fn run(
    action: Action,
    options: &Options,
    lang: &str,
    sender: &Sender<Message>,
    stop: Arc<AtomicBool>,
) {
    use std::process::{Command, Stdio};
    let exe = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(gui) => gui.with_file_name("ai-dns"),
        Err(e) => {
            fail(sender, "Run.Elevate", vec![e.to_string()]);
            return finish(sender, Outcome::Failure);
        }
    };
    let child = Command::new("pkexec")
        .arg(&exe)
        .args(arguments(action, options, lang))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            fail(sender, "Run.Elevate", vec![format!("pkexec: {e}")]);
            return finish(sender, Outcome::Failure);
        }
    };
    let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
        return finish(sender, Outcome::Failure);
    };
    let errors = child.stderr.take().map(|e| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::BufReader::new(e), &mut text);
            text
        })
    });
    let done = relay(std::io::BufReader::new(output), input, sender, stop);
    let code = child.wait().ok().and_then(|s| s.code());
    let errors = errors.and_then(|t| t.join().ok()).unwrap_or_default();
    if !done {
        match code {
            // pkexec: the password dialog was closed, or the user may not run it.
            Some(126) | Some(127) => {
                fail(sender, "Run.ElevateDeclined", vec![]);
                finish(sender, Outcome::Cancelled);
            }
            _ => {
                // The child reports its own early failures; anything else came from pkexec.
                if !errors.trim().is_empty() {
                    fail(sender, "Run.Elevate", vec![errors.trim().to_string()]);
                }
                finish(sender, Outcome::Failure);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn finish(sender: &Sender<Message>, outcome: Outcome) {
    let _ = sender.send(Message::Done {
        outcome,
        status: None,
        log: None,
    });
}

/// Saves the settings as root: the window sends them on stdin.
#[cfg(target_os = "linux")]
pub fn save_settings(settings: &aidns_core::settings::Settings) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| e.to_string())?
        .with_file_name("ai-dns");
    let mut child = Command::new("pkexec")
        .arg(&exe)
        .args(["--non-interactive", "save-settings"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("pkexec: {e}"))?;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(&aidns_core::settings::to_document(settings));
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(126) | Some(127) => Err(aidns_core::text::get(
            crate::lang::resolve(None, settings.language),
            "Run.ElevateDeclined",
        )),
        _ => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
    }
}

/// Whether this process must hand changes to a root child.
pub fn needed() -> bool {
    cfg!(target_os = "linux") && !crate::elevate::is_elevated()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_travels_both_ways() {
        let lines = [
            Line::Event(Event {
                level: aidns_core::flow::Level::Ok,
                key: "K".into(),
                args: vec!["a".into()],
            }),
            Line::Ask(Question::Confirm(vec!["x".into()])),
            Line::Done {
                outcome: Outcome::WithProblems,
                status: None,
                log: Some("/var/log/x".into()),
            },
        ];
        let mut output = Vec::new();
        for line in &lines {
            write_line(&mut output, line);
        }
        output.extend_from_slice(b"not json\n");
        let (sender, receiver) = channel();
        let answers = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for message in receiver {
                match message {
                    Message::Event(e) => seen.push(e.key),
                    Message::Ask(_, reply) => {
                        seen.push("ask".into());
                        let _ = reply.send(Answer::First);
                    }
                    Message::Done { outcome, log, .. } => {
                        seen.push(format!("{outcome:?} {log:?}"));
                    }
                }
            }
            seen
        });
        let written = Arc::new(std::sync::Mutex::new(Vec::new()));
        struct Shared(Arc<std::sync::Mutex<Vec<u8>>>);
        impl Write for Shared {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let done = relay(
            &output[..],
            Shared(written.clone()),
            &sender,
            Arc::new(AtomicBool::new(false)),
        );
        drop(sender);
        assert!(done);
        assert_eq!(
            answers.join().unwrap(),
            ["K", "ask", "WithProblems Some(\"/var/log/x\")"]
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
        let replies = String::from_utf8(written.lock().unwrap().clone()).unwrap();
        assert_eq!(replies.trim(), r#"{"answer":"first"}"#);
    }

    #[test]
    fn the_root_side_reads_answers_and_stops() {
        let input = b"{\"answer\":\"second\"}\n\"stop\"\n".to_vec();
        let mut interaction = JsonInteraction::new(std::io::Cursor::new(input));
        assert_eq!(interaction.answers.recv().ok(), Some(Answer::Second));
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(interaction.cancelled());
        let _ = &mut interaction;
    }

    #[test]
    fn arguments_round_trip() {
        let options = Options {
            dry_run: true,
            full: true,
            ..Options::default()
        };
        let args = arguments(Action::Disable, &options, "ru");
        assert_eq!(
            &args[..5],
            [
                "--language",
                "ru",
                "--non-interactive",
                "delegated",
                "disable"
            ]
        );
        assert_eq!(serde_json::from_str::<Options>(&args[5]).unwrap(), options);
        assert_eq!(parse_action("disable"), Some(Action::Disable));
        assert_eq!(parse_action("x"), None);
    }
}
