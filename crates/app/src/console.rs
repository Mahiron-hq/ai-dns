//! The command line: arguments, coloured output and questions on the terminal.

use std::io::{BufRead, IsTerminal, Write};

use aidns_core::flow::actions::Options;
use aidns_core::flow::{Event, HostsChoice, Interaction, Level, Outcome, Reporter, RequiredChoice};
use aidns_core::hosts::Entry;
use aidns_core::text::{self, Lang};
use anstyle::{AnsiColor, Style};
use clap::{Parser, Subcommand};

use crate::runner::{self, Action};
use crate::timeline::Shared;

#[derive(Parser, Debug)]
#[command(
    name = "ai-dns",
    version,
    about = "Smart DNS for ChatGPT, Claude, Gemini and other AI services, with exact rollback."
)]
pub struct Cli {
    /// Language of the messages: auto, en or ru.
    #[arg(long, global = true)]
    pub language: Option<String>,
    /// Never wait for an answer; questions get their safe default.
    #[arg(long, global = true)]
    pub non_interactive: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Find the best smart DNS and apply it.
    Enable {
        /// Check and rank the resolvers without changing or writing anything.
        #[arg(long)]
        test_only: bool,
        /// Do every check and log the changes instead of making them.
        #[arg(long)]
        dry_run: bool,
        /// Use the bundled provider list and the cache only.
        #[arg(long)]
        offline: bool,
    },
    /// Download the provider lists again and switch only if a working resolver is found.
    Update {
        #[arg(long)]
        dry_run: bool,
    },
    /// Roll back everything AI-DNS changed.
    Disable {
        /// Also delete commented hosts entries and reset adapters that use a smart DNS without a record, after confirmation.
        #[arg(long)]
        full: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Show what is configured and check every service. Changes nothing.
    Status {
        /// Print the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The scheduled check: status, then a notification, or Enable when repair is switched on.
    Check,
    #[command(hide = true)]
    Meow,
    /// Write a diagnostic archive with personal details removed.
    Report {
        #[arg(long)]
        output: Option<std::path::PathBuf>,
    },
    /// An action for the window, with JSON lines on stdin and stdout.
    #[command(hide = true)]
    Delegated { action: String, options: String },
    /// Settings from the window, as a settings.json document on stdin.
    #[command(hide = true)]
    SaveSettings,
}

pub struct ConsoleReporter {
    pub lang: Lang,
    pub screen: Shared,
    pub quiet: bool,
}

impl Reporter for ConsoleReporter {
    fn event(&mut self, event: Event) {
        if self.quiet || matches!(event.level, Level::Detail | Level::Trace) {
            return;
        }
        let text = text::format(self.lang, &event.key, &event.args);
        let (prefix, color) = match event.level {
            Level::Step => {
                self.screen.step(&text);
                return;
            }
            Level::Ok => ("[+]", AnsiColor::Green),
            Level::Warn => ("[!]", AnsiColor::Yellow),
            Level::Fail => ("[x]", AnsiColor::Red),
            _ => ("   ", AnsiColor::BrightBlack),
        };
        let style = Style::new().fg_color(Some(color.into()));
        self.screen
            .line(&format!("  {style}{prefix} {text}{style:#}"));
    }
}

/// Questions on the terminal; without one, the safe defaults of an unattended run.
pub struct ConsoleInteraction {
    pub lang: Lang,
    pub interactive: bool,
    pub screen: Shared,
    pub input: Box<dyn BufRead>,
}

impl ConsoleInteraction {
    fn ask(&mut self, key: &str, args: &[String], choices: &[char]) -> Option<char> {
        if !self.interactive {
            return None;
        }
        // The clock must not write over the question.
        self.screen.freeze();
        let mut out = anstream::stdout();
        let _ = writeln!(out, "\n  {}", text::format(self.lang, key, args));
        loop {
            let _ = write!(out, "  > ");
            let _ = out.flush();
            let mut line = String::new();
            if self.input.read_line(&mut line).ok()? == 0 {
                return None;
            }
            if let Some(c) = line.trim().chars().next().map(|c| c.to_ascii_lowercase())
                && choices.contains(&c)
            {
                return Some(c);
            }
        }
    }
}

impl Interaction for ConsoleInteraction {
    fn required_failure(&mut self, missing: &[String]) -> RequiredChoice {
        match self.ask(
            "Ask.Required",
            &[aidns_core::text::services(self.lang, missing)],
            &['1', '2', '3'],
        ) {
            Some('1') => RequiredChoice::Remove,
            Some('2') => RequiredChoice::Optional,
            _ => RequiredChoice::Exit,
        }
    }

    fn hosts_entries(&mut self, entries: &[Entry]) -> HostsChoice {
        let lines = entries
            .iter()
            .map(|e| format!("    {}", e.text.trim()))
            .collect::<Vec<_>>()
            .join("\n");
        match self.ask("Ask.Hosts", &[lines], &['1', '2']) {
            Some('1') => HostsChoice::Disable,
            _ => HostsChoice::Keep,
        }
    }

    fn confirm_changes(&mut self, summary: &[String]) -> bool {
        let lines = summary
            .iter()
            .map(|l| format!("    {}", crate::gui::summary_line(self.lang, l)))
            .collect::<Vec<_>>()
            .join("\n");
        self.ask("Ask.Confirm", &[lines], &['1', '2']) == Some('1')
    }

    fn damaged_ledger(&mut self, problem: &str) -> bool {
        self.ask("Ask.DamagedLedger", &[problem.to_string()], &['1', '2']) == Some('1')
    }

    fn cancelled(&self) -> bool {
        false
    }
}

const CAT: &str = r"
   /\_/\     ______________________
  ( o.o )   / DNS is fine, meow~   \
   > ^ <    \______________________/
  /|   |\  /
 (_|   |_)";

/// What a command line asks for.
#[derive(Debug)]
enum Plan {
    Run {
        action: Action,
        options: Options,
        delegated: bool,
    },
    Meow,
    Check,
    Report(Option<std::path::PathBuf>),
    SaveSettings,
    Invalid(String),
}

fn plan(command: Command, now: u64) -> Plan {
    let (action, options) = match command {
        Command::Enable {
            test_only,
            dry_run,
            offline,
        } => (
            Action::Enable,
            Options {
                test_only,
                dry_run,
                offline,
                now,
                ..Options::default()
            },
        ),
        Command::Update { dry_run } => (
            Action::Update,
            Options {
                dry_run,
                now,
                ..Options::default()
            },
        ),
        Command::Disable { full, dry_run } => (
            Action::Disable,
            Options {
                full,
                dry_run,
                now,
                ..Options::default()
            },
        ),
        Command::Status { .. } => (
            Action::Status,
            Options {
                now,
                ..Options::default()
            },
        ),
        Command::Meow => return Plan::Meow,
        Command::Check => return Plan::Check,
        Command::Report { output } => return Plan::Report(output),
        Command::Delegated { action, options } => {
            let parsed = crate::delegate::parse_action(&action)
                .zip(serde_json::from_str::<Options>(&options).ok());
            return match parsed {
                Some((action, options)) => Plan::Run {
                    action,
                    options,
                    delegated: true,
                },
                None => Plan::Invalid(format!("unknown action {action} {options}")),
            };
        }
        Command::SaveSettings => return Plan::SaveSettings,
    };
    Plan::Run {
        action,
        options,
        delegated: false,
    }
}

/// Runs the command line and returns the exit code.
pub fn main(cli: Cli) -> i32 {
    let platform = aidns_system::current();
    let mut state = runner::settings(platform.as_ref());
    let explicit = cli.language.as_deref().and_then(crate::lang::parse);
    let lang = crate::lang::resolve(explicit, state.settings.language);
    let interactive = !cli.non_interactive && std::io::stdin().is_terminal();
    let screen = Shared::stdout(lang);
    let mut reporter = ConsoleReporter {
        lang,
        screen: screen.clone(),
        quiet: false,
    };
    let mut interaction = ConsoleInteraction {
        lang,
        interactive,
        screen: screen.clone(),
        input: Box::new(std::io::BufReader::new(std::io::stdin())),
    };
    let now = aidns_system::unix_now();
    let status_json = matches!(cli.command, Command::Status { json: true });
    reporter.quiet = status_json;
    let (action, options, delegated) = match plan(cli.command, now) {
        Plan::Run {
            action,
            options,
            delegated,
        } => (action, options, delegated),
        Plan::Meow => {
            println!("{CAT}");
            return 0;
        }
        Plan::Check => return crate::schedule::check(platform.as_ref(), lang),
        Plan::Report(output) => {
            return crate::report::write_report(platform.as_ref(), output, lang);
        }
        Plan::SaveSettings => return save_settings(platform.as_ref(), &mut state, lang),
        Plan::Invalid(problem) => {
            eprintln!("{problem}");
            return Outcome::Failure as i32;
        }
    };
    let mut json_reporter = crate::delegate::JsonReporter;
    let mut json_interaction;
    let (reporter, interaction): (&mut dyn Reporter, &mut dyn Interaction) = if delegated {
        json_interaction =
            crate::delegate::JsonInteraction::new(std::io::BufReader::new(std::io::stdin()));
        (&mut json_reporter, &mut json_interaction)
    } else {
        (&mut reporter, &mut interaction)
    };
    if action.changes_system(&options) && !crate::elevate::is_elevated() {
        reporter.event(Event {
            level: Level::Fail,
            key: "Run.NotElevated".into(),
            args: vec![],
        });
        return Outcome::Failure as i32;
    }
    if action.changes_system(&options)
        && !options.dry_run
        && let Err(e) = prepare(platform.as_ref())
    {
        reporter.event(Event {
            level: Level::Fail,
            key: "Run.DataDir".into(),
            args: vec![e],
        });
        return Outcome::Failure as i32;
    }
    let Some(network) = network(action, reporter) else {
        return Outcome::Failure as i32;
    };
    let context = runner::Context {
        platform: platform.as_ref(),
        network: &network,
        lang,
        schedule: &crate::schedule::apply,
    };
    let result = runner::run(action, options, &context, reporter, interaction, &mut state);
    screen.freeze();
    if delegated {
        crate::delegate::write_line(
            &mut std::io::stdout().lock(),
            &crate::delegate::Line::Done {
                outcome: result.outcome,
                status: result.status.clone().map(Box::new),
                log: result
                    .log
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
            },
        );
    }
    if let (true, Some(status)) = (status_json, &result.status) {
        let _ = writeln!(
            anstream::stdout(),
            "{}",
            serde_json::to_string_pretty(status).unwrap_or_default()
        );
    }
    result.outcome as i32
}

/// Starts the network part. A rollback needs no trusted certificates, so it goes on without them.
pub fn network(action: Action, reporter: &mut dyn Reporter) -> Option<aidns_probe::LiveNetwork> {
    let mut fail = |key: &str, level, e: String| {
        reporter.event(Event {
            level,
            key: key.into(),
            args: vec![e],
        })
    };
    match aidns_probe::LiveNetwork::system() {
        Ok(n) => Some(n),
        Err(e) if action == Action::Disable => {
            fail("Run.NetworkLimited", Level::Warn, e.to_string());
            aidns_probe::Config::without_tls()
                .and_then(aidns_probe::LiveNetwork::new)
                .map_err(|e| fail("Run.Network", Level::Fail, e.to_string()))
                .ok()
        }
        Err(e) => {
            fail("Run.Network", Level::Fail, e.to_string());
            None
        }
    }
}

/// Saves settings the window sent; the scheduled check follows them.
fn save_settings(
    platform: &dyn aidns_core::platform::Platform,
    state: &mut aidns_core::flow::SettingsState,
    lang: Lang,
) -> i32 {
    let mut document = Vec::new();
    let result = std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut document)
        .map_err(|e| e.to_string())
        .and_then(|_| aidns_core::settings::parse(&document).map_err(|e| e.to_string()))
        .and_then(|loaded| {
            if !crate::elevate::is_elevated() {
                return Err(text::get(lang, "Run.NotElevated"));
            }
            prepare(platform)?;
            state.settings = loaded.settings;
            aidns_core::flow::save_settings(platform, state, true).map_err(|e| e.to_string())?;
            let on = crate::schedule::is_on(platform);
            crate::schedule::apply(crate::schedule::wanted(&state.settings, on), lang)
        });
    match result {
        Ok(()) => Outcome::Success as i32,
        Err(e) => {
            eprintln!("{e}");
            Outcome::Failure as i32
        }
    }
}

/// Creates the data directory with its permissions before a run that writes to it.
pub fn prepare(platform: &dyn aidns_core::platform::Platform) -> Result<(), String> {
    let _ = platform;
    #[cfg(windows)]
    {
        aidns_system::windows::WindowsPlatform::new()
            .prepare_data_dir()
            .map_err(|e| e.to_string())
    }
    #[cfg(target_os = "linux")]
    {
        aidns_system::linux::LinuxPlatform::new()
            .prepare_data_dir()
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn arguments() {
        Cli::command().debug_assert();
        let cli =
            Cli::try_parse_from(["ai-dns", "--language", "ru", "enable", "--test-only"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Enable {
                test_only: true,
                ..
            }
        ));
        assert!(Cli::try_parse_from(["ai-dns", "status", "--json"]).is_ok());
        assert!(Cli::try_parse_from(["ai-dns", "frobnicate"]).is_err());
    }

    #[test]
    fn unattended_console_answers_safely() {
        let screen = crate::timeline::tests::Screen::default();
        let shared = Shared::new(crate::timeline::Timeline::new(
            Box::new(screen.clone()),
            Lang::En,
            false,
        ));
        let mut i = ConsoleInteraction {
            lang: Lang::En,
            interactive: false,
            screen: shared.clone(),
            input: Box::new(std::io::empty()),
        };
        assert_eq!(i.required_failure(&["claude".into()]), RequiredChoice::Exit);
        assert_eq!(i.hosts_entries(&[]), HostsChoice::Keep);
        assert!(!i.confirm_changes(&["policies".into()]));
        assert!(!i.damaged_ledger("x"));
        assert!(!i.cancelled());
        let mut r = ConsoleReporter {
            lang: Lang::En,
            screen: shared,
            quiet: false,
        };
        for level in [
            Level::Step,
            Level::Ok,
            Level::Warn,
            Level::Fail,
            Level::Note,
            Level::Detail,
        ] {
            r.event(Event {
                level,
                key: "Rollback.Done".into(),
                args: vec!["1".into()],
            });
        }
        r.quiet = true;
        r.event(Event {
            level: Level::Ok,
            key: "x".into(),
            args: vec![],
        });
        let shown = screen.shown().join("\n");
        assert!(shown.contains("==> ") && shown.contains("[x] "), "{shown}");
        assert!(!shown.contains(" x\n"), "{shown}");
    }

    #[test]
    fn questions_wait_for_a_known_answer() {
        let shared = Shared::new(crate::timeline::Timeline::new(
            Box::new(crate::timeline::tests::Screen::default()),
            Lang::En,
            false,
        ));
        let ask = |answers: &str| ConsoleInteraction {
            lang: Lang::En,
            interactive: true,
            screen: shared.clone(),
            input: Box::new(std::io::Cursor::new(answers.as_bytes().to_vec())),
        };
        let missing = ["claude".to_string()];
        assert_eq!(
            ask("x\n\n1\n").required_failure(&missing),
            RequiredChoice::Remove
        );
        assert_eq!(
            ask("2\n").required_failure(&missing),
            RequiredChoice::Optional
        );
        assert_eq!(ask("3\n").required_failure(&missing), RequiredChoice::Exit);
        assert_eq!(ask("").required_failure(&missing), RequiredChoice::Exit);
        let entry = Entry {
            line: 1,
            text: "1.2.3.4 chatgpt.com".into(),
            address: None,
            names: vec!["chatgpt.com".into()],
        };
        assert_eq!(ask("1\n").hosts_entries(&[entry]), HostsChoice::Disable);
        assert_eq!(ask("2\n").hosts_entries(&[]), HostsChoice::Keep);
        assert!(ask("1\n").confirm_changes(&["policies".into()]));
        assert!(!ask("2\n").confirm_changes(&[]));
        assert!(ask("1\n").damaged_ledger("broken"));
        assert!(!ask("").damaged_ledger("broken"));
    }

    fn planned(args: &[&str]) -> Plan {
        let cli =
            Cli::try_parse_from(std::iter::once("ai-dns").chain(args.iter().copied())).unwrap();
        plan(cli.command, 42)
    }

    #[test]
    fn every_command_becomes_its_action() {
        let run = |args: &[&str]| match planned(args) {
            Plan::Run {
                action,
                options,
                delegated,
            } => (action, options, delegated),
            other => panic!("{other:?}"),
        };
        let (action, options, delegated) = run(&["enable", "--test-only", "--offline"]);
        assert_eq!(action, Action::Enable);
        assert!(options.test_only && options.offline && !options.dry_run && !delegated);
        assert_eq!(options.now, 42);
        let (action, options, _) = run(&["update", "--dry-run"]);
        assert_eq!(action, Action::Update);
        assert!(options.dry_run);
        let (action, options, _) = run(&["disable", "--full"]);
        assert_eq!(action, Action::Disable);
        assert!(options.full && !options.dry_run);
        assert_eq!(run(&["status", "--json"]).0, Action::Status);
        let (action, options, delegated) =
            run(&["delegated", "disable", r#"{"dry_run":true,"full":true}"#]);
        assert_eq!(action, Action::Disable);
        assert!(delegated && options.full);
        assert!(matches!(planned(&["meow"]), Plan::Meow));
        assert!(matches!(planned(&["check"]), Plan::Check));
        assert!(matches!(planned(&["save-settings"]), Plan::SaveSettings));
        assert!(matches!(
            planned(&["report", "--output", "x.zip"]),
            Plan::Report(Some(_))
        ));
        assert!(matches!(
            planned(&["delegated", "frobnicate", "{}"]),
            Plan::Invalid(_)
        ));
        assert!(matches!(
            planned(&["delegated", "enable", "not json"]),
            Plan::Invalid(_)
        ));
    }

    #[test]
    fn the_network_starts_for_every_action() {
        let mut reporter = aidns_core::flow::Collector::default();
        for action in [Action::Status, Action::Disable] {
            assert!(network(action, &mut reporter).is_some());
        }
    }
}
