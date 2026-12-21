//! Runs actions on a background thread and connects their questions and events to the window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use aidns_core::flow::actions::Options;
use aidns_core::flow::status::Status;
use aidns_core::flow::{Event, HostsChoice, Interaction, Outcome, Reporter, RequiredChoice};
use aidns_core::hosts::Entry;
use aidns_core::text::Lang;

use crate::runner::{self, Action, Context};

/// A question the window must answer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Question {
    Required(Vec<String>),
    Hosts(Vec<String>),
    Confirm(Vec<String>),
    DamagedLedger(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Answer {
    First,
    Second,
    Third,
}

pub enum Message {
    Event(Event),
    Ask(Question, Sender<Answer>),
    Done {
        outcome: Outcome,
        status: Option<Box<Status>>,
        log: Option<String>,
    },
}

struct ChannelReporter(Sender<Message>);

impl Reporter for ChannelReporter {
    fn event(&mut self, event: Event) {
        let _ = self.0.send(Message::Event(event));
    }
}

pub struct ChannelInteraction {
    pub sender: Sender<Message>,
    pub stop: Arc<AtomicBool>,
}

impl ChannelInteraction {
    fn ask(&self, question: Question) -> Option<Answer> {
        let (reply, answer) = channel();
        self.sender.send(Message::Ask(question, reply)).ok()?;
        answer.recv().ok()
    }
}

pub fn required_choice(answer: Option<Answer>) -> RequiredChoice {
    match answer {
        Some(Answer::First) => RequiredChoice::Remove,
        Some(Answer::Second) => RequiredChoice::Optional,
        _ => RequiredChoice::Exit,
    }
}

pub fn hosts_choice(answer: Option<Answer>) -> HostsChoice {
    match answer {
        Some(Answer::First) => HostsChoice::Disable,
        _ => HostsChoice::Keep,
    }
}

impl Interaction for ChannelInteraction {
    fn required_failure(&mut self, missing: &[String]) -> RequiredChoice {
        required_choice(self.ask(Question::Required(missing.to_vec())))
    }

    fn hosts_entries(&mut self, entries: &[Entry]) -> HostsChoice {
        hosts_choice(self.ask(Question::Hosts(
            entries.iter().map(|e| e.text.trim().to_string()).collect(),
        )))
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

pub struct Job {
    pub action: Action,
    pub receiver: Receiver<Message>,
    pub stop: Arc<AtomicBool>,
}

/// Starts an action; the window polls `receiver` every frame.
pub fn start(action: Action, options: Options, lang: Lang, repaint: Box<dyn Fn() + Send>) -> Job {
    let (sender, receiver) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_run = stop.clone();
    let stop_for_network = stop.clone();
    thread::spawn(move || {
        #[cfg(target_os = "linux")]
        if crate::delegate::needed() && action.changes_system(&options) {
            let code = match lang {
                Lang::En => "en",
                Lang::Ru => "ru",
            };
            crate::delegate::run(action, &options, code, &sender, stop_for_run);
            repaint();
            return;
        }
        let platform = aidns_system::current();
        let mut reporter = ChannelReporter(sender.clone());
        let mut interaction = ChannelInteraction {
            sender: sender.clone(),
            stop: stop_for_run,
        };
        if action.changes_system(&options)
            && !options.dry_run
            && let Err(e) = crate::console::prepare(platform.as_ref())
        {
            reporter.event(Event {
                level: aidns_core::flow::Level::Fail,
                key: "Run.DataDir".into(),
                args: vec![e],
            });
            let _ = sender.send(Message::Done {
                outcome: Outcome::Failure,
                status: None,
                log: None,
            });
            repaint();
            return;
        }
        let network = match crate::console::network(action, &mut reporter) {
            Some(n) => n.with_cancel(stop_for_network),
            None => {
                let _ = sender.send(Message::Done {
                    outcome: Outcome::Failure,
                    status: None,
                    log: None,
                });
                repaint();
                return;
            }
        };
        let mut state = runner::settings(platform.as_ref());
        let context = Context {
            platform: platform.as_ref(),
            network: &network,
            lang,
            schedule: &crate::schedule::apply,
        };
        let result = runner::run(
            action,
            options,
            &context,
            &mut reporter,
            &mut interaction,
            &mut state,
        );
        let _ = sender.send(Message::Done {
            outcome: result.outcome,
            status: result.status.map(Box::new),
            log: result.log.map(|p| p.to_string_lossy().into_owned()),
        });
        repaint();
    });
    Job {
        action,
        receiver,
        stop,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_run_reports_and_finishes() {
        let _turn = crate::runner::TEST_TURN
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let options = Options {
            now: aidns_system::unix_now(),
            ..Options::default()
        };
        let job = start(Action::Status, options, Lang::En, Box::new(|| {}));
        assert_eq!(job.action, Action::Status);
        let mut events = 0;
        loop {
            match job
                .receiver
                .recv_timeout(std::time::Duration::from_secs(120))
                .unwrap()
            {
                Message::Event(_) => events += 1,
                Message::Ask(..) => panic!("status asks nothing"),
                Message::Done { .. } => break,
            }
        }
        assert!(events > 0);
    }

    #[test]
    fn questions_travel_both_ways() {
        let (sender, receiver) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut interaction = ChannelInteraction {
            sender,
            stop: stop.clone(),
        };
        let answerer = thread::spawn(move || {
            let answers = [Answer::First, Answer::Second, Answer::First, Answer::Second];
            for answer in answers {
                if let Ok(Message::Ask(_, reply)) = receiver.recv() {
                    let _ = reply.send(answer);
                }
            }
        });
        assert_eq!(
            interaction.required_failure(&["claude".into()]),
            RequiredChoice::Remove
        );
        assert_eq!(interaction.hosts_entries(&[]), HostsChoice::Keep);
        assert!(interaction.confirm_changes(&[]));
        assert!(!interaction.damaged_ledger("x"));
        answerer.join().unwrap();
        assert_eq!(interaction.required_failure(&[]), RequiredChoice::Exit);
        assert!(!interaction.cancelled());
        stop.store(true, Ordering::Relaxed);
        assert!(interaction.cancelled());
        let (s, r) = channel();
        ChannelReporter(s).event(Event {
            level: aidns_core::flow::Level::Ok,
            key: "K".into(),
            args: vec![],
        });
        assert!(matches!(r.recv(), Ok(Message::Event(_))));
    }
}
