use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Sender, channel};

use aidns_core::flow::SettingsState;
use aidns_core::settings::Settings;
use aidns_core::text::{self, Lang};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::settings_view::Store;
use super::worker::{Job, Message};
use super::{Starter, runner::Action};
use crate::autostart::Autostart;

pub struct MemoryStore {
    pub state: RefCell<SettingsState>,
    pub saves: Cell<usize>,
    pub fail: Cell<bool>,
    pub autostart: Cell<Option<Autostart>>,
    pub stamp: RefCell<String>,
    pub vpn: RefCell<Option<String>>,
    pub cached: RefCell<Option<aidns_core::flow::status::Status>>,
    pub run: RefCell<Option<crate::status_cache::Run>>,
}

impl MemoryStore {
    pub fn new() -> Rc<MemoryStore> {
        Rc::new(MemoryStore {
            state: RefCell::new(SettingsState {
                settings: Settings::default(),
                issues: Vec::new(),
                damage: None,
                migrated: false,
            }),
            saves: Cell::new(0),
            fail: Cell::new(false),
            autostart: Cell::new(None),
            stamp: RefCell::new(String::new()),
            vpn: RefCell::new(None),
            cached: RefCell::new(None),
            run: RefCell::new(None),
        })
    }
}

impl Store for MemoryStore {
    fn load(&self) -> SettingsState {
        self.state.borrow().clone()
    }

    fn save(&self, state: &mut SettingsState) -> Result<(), String> {
        if self.fail.get() {
            return Err("disk is full".into());
        }
        *self.state.borrow_mut() = state.clone();
        self.saves.set(self.saves.get() + 1);
        Ok(())
    }

    fn report(&self) -> std::io::Result<PathBuf> {
        if self.fail.get() {
            Err(std::io::Error::other("disk is full"))
        } else {
            Ok(PathBuf::from("report.zip"))
        }
    }

    fn autostart(&self) -> Option<Autostart> {
        self.autostart.get()
    }

    fn set_autostart(&self, on: bool) -> Result<(), String> {
        if self.fail.get() {
            return Err("disk is full".into());
        }
        self.autostart
            .set(self.autostart.get().map(|a| Autostart { on, ..a }));
        Ok(())
    }

    fn stamp(&self) -> String {
        self.stamp.borrow().clone()
    }

    fn vpn(&self) -> Option<String> {
        self.vpn.borrow().clone()
    }

    fn cached_status(&self) -> Option<aidns_core::flow::status::Status> {
        self.cached.borrow().clone()
    }

    fn remember_status(&self, status: &aidns_core::flow::status::Status) {
        *self.cached.borrow_mut() = Some(status.clone());
    }

    fn last_run(&self) -> Option<crate::status_cache::Run> {
        self.run.borrow_mut().take()
    }

    fn remember_run(&self, run: crate::status_cache::Run) {
        *self.run.borrow_mut() = Some(run);
    }
}

pub struct Started {
    pub action: Action,
    pub sender: Sender<Message>,
    pub stop: Arc<AtomicBool>,
}

pub type Jobs = Rc<RefCell<Vec<Started>>>;

/// A starter that hands every job to the test instead of running it.
pub fn starter(jobs: Jobs) -> Starter {
    Box::new(move |action, _options, _lang, repaint| {
        let (sender, receiver) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        jobs.borrow_mut().push(Started {
            action,
            sender,
            stop: stop.clone(),
        });
        repaint();
        Job {
            action,
            receiver,
            stop,
        }
    })
}

pub fn en(key: &str) -> String {
    text::get(Lang::En, key)
}

pub fn click<S>(harness: &mut Harness<'_, S>, key: &str) {
    harness.get_by_label(&en(key)).click();
    settle(harness);
}

/// Whether the text is on screen, as a label or as the explanation of a row.
pub fn has<S>(harness: &Harness<'_, S>, label: &str) -> bool {
    use egui_kittest::kittest::NodeT;
    harness.query_all_by_label_contains(label).next().is_some()
        || harness.root().children_recursive().any(|node| {
            node.accesskit_node()
                .value()
                .is_some_and(|v| v.contains(label))
        })
}

pub fn settle<S>(harness: &mut Harness<'_, S>) {
    harness.run_steps(6);
}
