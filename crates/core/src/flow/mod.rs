//! The actions: enable, disable, update and status. They talk to the user through `Reporter` and
//! `Interaction`, to the system through `Platform` and to the network through `Network`, so the
//! same code drives the window, the command line and the tests.

pub mod actions;
pub mod apply;
pub mod catalog;
mod refresh;
pub mod rollback;
pub mod search;
pub mod status;
#[cfg(test)]
pub(crate) mod tests_support;

use std::cell::Cell;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::hosts::Entry;
use crate::ledger::{self, Ledger};
use crate::platform::{Platform, SysError};
use crate::probe::Network;
use crate::settings::{self, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    /// A new stage of the action.
    Step,
    Ok,
    Warn,
    Fail,
    /// An explanation shown in grey.
    Note,
    /// Written to the log only.
    Detail,
    /// Written to the log only when tracing.
    Trace,
}

/// One line of output. `key` selects a localized template; `args` fill it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub level: Level,
    pub key: String,
    pub args: Vec<String>,
}

pub trait Reporter {
    fn event(&mut self, event: Event);
}

/// Collects events; used by tests and by the window, which draws them itself.
#[derive(Debug, Default)]
pub struct Collector {
    pub events: Vec<Event>,
}

impl Reporter for Collector {
    fn event(&mut self, event: Event) {
        self.events.push(event);
    }
}

impl Collector {
    pub fn has(&self, key: &str) -> bool {
        self.events.iter().any(|e| e.key == key)
    }

    pub fn count(&self, level: Level) -> usize {
        self.events.iter().filter(|e| e.level == level).count()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RequiredChoice {
    /// Remove user domains and switch built-in services off.
    Remove,
    /// Make the services preferred and continue.
    Optional,
    Exit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostsChoice {
    Disable,
    Keep,
}

/// Questions an action may ask. Answers without a person behind them are the safe defaults.
pub trait Interaction {
    fn required_failure(&mut self, missing: &[String]) -> RequiredChoice;
    fn hosts_entries(&mut self, entries: &[Entry]) -> HostsChoice;
    /// Shows what will be changed; false cancels without changes.
    fn confirm_changes(&mut self, summary: &[String]) -> bool;
    /// The ledger cannot be read: true sets it aside and starts a new one.
    fn damaged_ledger(&mut self, problem: &str) -> bool;
    /// The user pressed "stop".
    fn cancelled(&self) -> bool;
}

/// The answers of an unattended run: exit, keep, cancel, stop.
#[derive(Debug, Default)]
pub struct Unattended {
    pub stop: Cell<bool>,
}

impl Interaction for Unattended {
    fn required_failure(&mut self, _: &[String]) -> RequiredChoice {
        RequiredChoice::Exit
    }
    fn hosts_entries(&mut self, _: &[Entry]) -> HostsChoice {
        HostsChoice::Keep
    }
    fn confirm_changes(&mut self, _: &[String]) -> bool {
        false
    }
    fn damaged_ledger(&mut self, _: &str) -> bool {
        false
    }
    fn cancelled(&self) -> bool {
        self.stop.get()
    }
}

/// Exit codes shared by the command line and the scheduled check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Success = 0,
    Failure = 1,
    NoResolver = 2,
    WithProblems = 3,
    /// Another run is in progress.
    Busy = 4,
    /// A previous run was interrupted; roll it back first.
    Interrupted = 5,
    Cancelled = 6,
}

pub struct Deps<'a> {
    pub platform: &'a dyn Platform,
    pub network: &'a dyn Network,
    pub reporter: &'a mut dyn Reporter,
    pub interaction: &'a mut dyn Interaction,
    /// The bundled providers.json.
    pub bundled_catalog: &'a [u8],
    /// The keys the remote catalog may be signed with.
    pub catalog_keys: Vec<[u8; 32]>,
}

impl Deps<'_> {
    pub fn say(&mut self, level: Level, key: &str, args: &[String]) {
        self.reporter.event(Event {
            level,
            key: key.to_string(),
            args: args.to_vec(),
        });
    }

    pub fn step(&mut self, key: &str) {
        self.say(Level::Step, key, &[]);
    }
    pub fn ok(&mut self, key: &str, args: &[String]) {
        self.say(Level::Ok, key, args);
    }
    pub fn warn(&mut self, key: &str, args: &[String]) {
        self.say(Level::Warn, key, args);
    }
    pub fn fail(&mut self, key: &str, args: &[String]) {
        self.say(Level::Fail, key, args);
    }
    pub fn note(&mut self, key: &str, args: &[String]) {
        self.say(Level::Note, key, args);
    }
    pub fn detail(&mut self, key: &str, args: &[String]) {
        self.say(Level::Detail, key, args);
    }
    pub fn trace(&mut self, text: String) {
        self.say(Level::Trace, "Trace", &[text]);
    }
}

pub fn data_file(platform: &dyn Platform, name: &str) -> String {
    platform
        .data_dir()
        .join(name)
        .to_string_lossy()
        .into_owned()
}

pub const LEDGER: &str = "ledger.json";
pub const SETTINGS: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    #[error("{0}")]
    System(#[from] SysError),
    #[error("{0} is damaged: {1}")]
    Damaged(String, String),
}

/// Reads the ledger. A missing file is an empty ledger; a damaged one is an error that must not be
/// answered by overwriting it.
pub fn load_ledger(platform: &dyn Platform) -> Result<Ledger, StoreError> {
    let path = data_file(platform, LEDGER);
    match platform.read_file(&path)? {
        None => Ok(Ledger::new(&platform.computer_name(), &platform.now())),
        Some(bytes) => serde_json::from_slice::<Ledger>(&bytes)
            .map_err(|e| StoreError::Damaged(path.clone(), e.to_string()))
            .and_then(|l| {
                if l.schema_version > ledger::SCHEMA_VERSION {
                    Err(StoreError::Damaged(
                        path,
                        format!("schemaVersion {}", l.schema_version),
                    ))
                } else {
                    Ok(l)
                }
            }),
    }
}

pub fn save_ledger(platform: &dyn Platform, ledger: &Ledger) -> Result<(), SysError> {
    let path = data_file(platform, LEDGER);
    if ledger.is_empty() {
        return match platform.read_file(&path)? {
            Some(_) => platform.remove_file(&path),
            None => Ok(()),
        };
    }
    let mut text =
        serde_json::to_vec_pretty(ledger).map_err(|e| SysError::Failed(e.to_string()))?;
    text.push(b'\n');
    platform.write_file(&path, &text)
}

/// Moves a damaged file aside so it is kept for inspection and never overwritten.
pub fn set_aside(platform: &dyn Platform, name: &str) -> Result<String, SysError> {
    set_aside_path(platform, &data_file(platform, name))
}

/// Moves any damaged file aside next to itself.
pub fn set_aside_path(platform: &dyn Platform, path: &str) -> Result<String, SysError> {
    let stamp: String = platform
        .now()
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    let file = Path::new(path);
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let aside = file
        .with_file_name(format!("{stem}.broken-{stamp}.json"))
        .to_string_lossy()
        .into_owned();
    if let Some(bytes) = platform.read_file(path)? {
        platform.write_file(&aside, &bytes)?;
        platform.remove_file(path)?;
    }
    Ok(aside)
}

/// Settings as loaded, with what went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsState {
    pub settings: Settings,
    pub issues: Vec<settings::Issue>,
    /// The file could not be read; it must not be saved over without an explicit action.
    pub damage: Option<String>,
    pub migrated: bool,
}

pub fn load_settings(platform: &dyn Platform) -> SettingsState {
    let path = platform.settings_path();
    match platform.read_file(&path) {
        Ok(None) => SettingsState {
            settings: Settings::default(),
            issues: Vec::new(),
            damage: None,
            migrated: false,
        },
        Ok(Some(bytes)) => match settings::parse(&bytes) {
            Ok(loaded) => SettingsState {
                settings: loaded.settings,
                issues: loaded.issues,
                damage: None,
                migrated: loaded.migrated,
            },
            Err(damage) => SettingsState {
                settings: Settings::default(),
                issues: Vec::new(),
                damage: Some(damage.to_string()),
                migrated: false,
            },
        },
        Err(e) => SettingsState {
            settings: Settings::default(),
            issues: Vec::new(),
            damage: Some(e.to_string()),
            migrated: false,
        },
    }
}

/// Saves settings. A damaged file is replaced only when `explicit`, and a copy of it is kept first.
pub fn save_settings(
    platform: &dyn Platform,
    state: &mut SettingsState,
    explicit: bool,
) -> Result<bool, SysError> {
    if state.damage.is_some() {
        if !explicit {
            return Ok(false);
        }
        set_aside_path(platform, &platform.settings_path())?;
    }
    platform.write_file(
        &platform.settings_path(),
        &settings::to_document(&state.settings),
    )?;
    state.damage = None;
    state.migrated = false;
    Ok(true)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ledger::Change;
    use crate::platform::fake::{FakePlatform, State};

    #[test]
    fn ledger_storage() {
        let p = FakePlatform::windows(State::default());
        let mut ledger = load_ledger(&p).unwrap();
        assert!(ledger.is_empty());
        save_ledger(&p, &ledger).unwrap();
        assert!(p.state.borrow().files.is_empty());
        ledger.begin(Change::HostsMarked);
        save_ledger(&p, &ledger).unwrap();
        assert_eq!(load_ledger(&p).unwrap(), ledger);
        ledger.forget("hosts");
        save_ledger(&p, &ledger).unwrap();
        assert!(p.state.borrow().files.is_empty());

        let path = data_file(&p, LEDGER);
        p.state
            .borrow_mut()
            .files
            .insert(path.clone(), b"{".to_vec());
        assert!(matches!(load_ledger(&p), Err(StoreError::Damaged(..))));
        p.state.borrow_mut().files.insert(path.clone(), br#"{"schemaVersion":9,"computer":"","created":"","records":[],"knownAddresses":[],"applied":null}"#.to_vec());
        assert!(matches!(load_ledger(&p), Err(StoreError::Damaged(_, m)) if m.contains('9')));
        let aside = set_aside(&p, LEDGER).unwrap();
        assert!(aside.ends_with("ledger.broken-20261127100000.json"));
        assert!(p.state.borrow().files.contains_key(&aside));
        assert!(!p.state.borrow().files.contains_key(&path));
        p.state.borrow_mut().failing.push("read_file".into());
        assert!(matches!(load_ledger(&p), Err(StoreError::System(_))));
        assert!(load_settings(&p).damage.is_some());
    }

    #[test]
    fn settings_storage() {
        let p = FakePlatform::windows(State::default());
        let mut state = load_settings(&p);
        assert_eq!(state.settings, Settings::default());
        state.settings.trace = true;
        assert!(save_settings(&p, &mut state, false).unwrap());
        assert!(load_settings(&p).settings.trace);

        let path = p.settings_path();
        p.state
            .borrow_mut()
            .files
            .insert(path.clone(), b"[".to_vec());
        let mut damaged = load_settings(&p);
        assert!(damaged.damage.is_some());
        assert!(!save_settings(&p, &mut damaged, false).unwrap());
        assert_eq!(p.state.borrow().files[&path], b"[".to_vec());
        assert!(save_settings(&p, &mut damaged, true).unwrap());
        assert!(damaged.damage.is_none());
        assert_eq!(p.state.borrow().files.len(), 2);

        p.state
            .borrow_mut()
            .files
            .insert(path, br#"{"language":"ru","x":1}"#.to_vec());
        let migrated = load_settings(&p);
        assert!(migrated.migrated && migrated.issues.len() == 1);
    }

    #[test]
    fn reporters_and_unattended_answers() {
        let mut c = Collector::default();
        c.event(Event {
            level: Level::Warn,
            key: "K".into(),
            args: vec![],
        });
        assert!(c.has("K") && !c.has("X"));
        assert_eq!(c.count(Level::Warn), 1);
        let mut u = Unattended::default();
        assert_eq!(u.required_failure(&[]), RequiredChoice::Exit);
        assert_eq!(u.hosts_entries(&[]), HostsChoice::Keep);
        assert!(!u.confirm_changes(&[]) && !u.damaged_ledger("x") && !u.cancelled());
        u.stop.set(true);
        assert!(u.cancelled());
    }

    #[test]
    fn setting_aside_a_missing_file_does_nothing() {
        let p = FakePlatform::windows(State::default());
        let aside = set_aside(&p, LEDGER).unwrap();
        assert!(aside.contains(".broken-") && p.state.borrow().files.is_empty());
    }
}
