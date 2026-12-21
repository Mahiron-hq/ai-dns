//! Settings in two levels: the basics anyone needs, and the rest for experienced users.

use aidns_core::domain::{NormalizedDomain, normalize_user_domain};
use aidns_core::flow::{SettingsState, save_settings};
use aidns_core::services::{self, Mode};
#[cfg(test)]
use aidns_core::settings::Settings;
use aidns_core::settings::{
    ApplyMode, CHECK_INTERVALS, CUSTOM_SERVICE_LIMIT, CustomService, HostsPolicy, LIST_LIMIT,
    Language,
};
use aidns_core::text::{self, Lang};
use eframe::egui::{self, RichText};

use std::sync::mpsc::{Receiver, channel};

use super::motion;
use super::theme::{palette, strong};
use super::toast::{self, Toast};
use super::widgets::{self, Tone};
use crate::autostart::Autostart;

/// The result of a save made in the background, with the state as the save left it.
pub type Saved = (SettingsState, Result<(), String>);
/// The result of turning autostart on or off, with what is set afterwards.
pub type Switched = (Result<(), String>, Option<Autostart>);

/// Where the window keeps its settings and writes reports.
pub trait Store {
    fn load(&self) -> SettingsState;
    /// Saves the settings and registers or removes the scheduled check to match them.
    fn save(&self, state: &mut SettingsState) -> Result<(), String>;
    fn report(&self) -> std::io::Result<std::path::PathBuf>;
    /// None where the program cannot start by itself.
    fn autostart(&self) -> Option<Autostart>;
    fn set_autostart(&self, on: bool) -> Result<(), String>;
    /// Differs after AI-DNS was applied or restored.
    fn stamp(&self) -> String;
    /// A status checked moments ago, so that opening the window does not check again.
    fn cached_status(&self) -> Option<aidns_core::flow::status::Status> {
        None
    }
    fn remember_status(&self, _: &aidns_core::flow::status::Status) {}
    /// The details of the last run, kept until the next one.
    fn last_run(&self) -> Option<crate::status_cache::Run> {
        None
    }
    fn remember_run(&self, _: crate::status_cache::Run) {}
    /// The named VPN tunnel that carries the traffic now, if any.
    fn vpn(&self) -> Option<String> {
        None
    }
    /// Saves without making the window wait; the answer comes on the channel.
    fn save_later(&self, mut state: SettingsState) -> Receiver<Saved> {
        let (sender, receiver) = channel();
        let result = self.save(&mut state);
        let _ = sender.send((state, result));
        receiver
    }
    /// Turns autostart on or off without making the window wait; answers with what is now set.
    fn set_autostart_later(&self, on: bool) -> Receiver<Switched> {
        let (sender, receiver) = channel();
        let result = self.set_autostart(on);
        let _ = sender.send((result, self.autostart()));
        receiver
    }
    fn report_later(&self) -> Receiver<std::io::Result<std::path::PathBuf>> {
        let (sender, receiver) = channel();
        let _ = sender.send(self.report());
        receiver
    }
}

/// The background check refreshes the status every 15 minutes.
const STATUS_MAX_AGE: u64 = 16 * 60;

pub struct SystemStore;

impl Store for SystemStore {
    fn load(&self) -> SettingsState {
        crate::runner::settings(aidns_system::current().as_ref())
    }

    fn save(&self, state: &mut SettingsState) -> Result<(), String> {
        #[cfg(target_os = "linux")]
        if crate::delegate::needed() {
            crate::delegate::save_settings(&state.settings)?;
            state.damage = None;
            return Ok(());
        }
        let platform = aidns_system::current();
        crate::console::prepare(platform.as_ref())?;
        save_settings(platform.as_ref(), state, true).map_err(|e| e.to_string())?;
        let on = crate::schedule::is_on(platform.as_ref());
        crate::schedule::apply(
            crate::schedule::wanted(&state.settings, on),
            crate::lang::resolve(None, state.settings.language),
        )
    }

    fn report(&self) -> std::io::Result<std::path::PathBuf> {
        let platform = aidns_system::current();
        let path = crate::report::default_path();
        let bytes =
            crate::report::build(platform.as_ref(), &platform.data_dir().join("logs"), &[])?;
        std::fs::write(&path, bytes)?;
        Ok(path)
    }

    fn autostart(&self) -> Option<Autostart> {
        crate::autostart::current()
    }

    fn set_autostart(&self, on: bool) -> Result<(), String> {
        let state = self.load();
        let lang = crate::lang::resolve(None, state.settings.language);
        crate::autostart::set(on, lang)?;
        // With the icon starting by itself there is nothing to clean up after a restart.
        let running = crate::schedule::is_on(aidns_system::current().as_ref());
        crate::schedule::apply(crate::schedule::wanted(&state.settings, running), lang)
    }

    fn cached_status(&self) -> Option<aidns_core::flow::status::Status> {
        let dir = crate::config::user_dir()?;
        crate::status_cache::fresh(
            &dir,
            aidns_system::unix_now(),
            &self.stamp(),
            STATUS_MAX_AGE,
        )
    }

    fn remember_status(&self, status: &aidns_core::flow::status::Status) {
        if let Some(dir) = crate::config::user_dir() {
            crate::status_cache::save(&dir, aidns_system::unix_now(), &self.stamp(), status);
        }
    }

    fn last_run(&self) -> Option<crate::status_cache::Run> {
        crate::status_cache::last_run(&crate::config::user_dir()?)
    }

    fn remember_run(&self, run: crate::status_cache::Run) {
        if let Some(dir) = crate::config::user_dir() {
            std::thread::spawn(move || crate::status_cache::save_run(&dir, &run));
        }
    }

    fn stamp(&self) -> String {
        crate::status_cache::stamp(aidns_system::current().as_ref())
    }

    fn vpn(&self) -> Option<String> {
        crate::netwatch::tunnel(aidns_system::current().as_ref())
    }

    // Saving also registers the scheduled check, which starts other programs: it would stop the
    // window for a moment and make every animation jump.
    fn save_later(&self, mut state: SettingsState) -> Receiver<Saved> {
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            let result = SystemStore.save(&mut state);
            let _ = sender.send((state, result));
        });
        receiver
    }

    fn set_autostart_later(&self, on: bool) -> Receiver<Switched> {
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            let result = SystemStore.set_autostart(on);
            let _ = sender.send((result, SystemStore.autostart()));
        });
        receiver
    }

    fn report_later(&self) -> Receiver<std::io::Result<std::path::PathBuf>> {
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            let _ = sender.send(SystemStore.report());
        });
        receiver
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Note {
    Saved,
    Good(String),
    Bad(String),
}

/// Something removed from a list, kept for a few seconds so it can be put back.
#[derive(Debug, Clone, PartialEq)]
enum Removed {
    Domain(usize, CustomService),
    Resolver(usize, std::net::Ipv4Addr),
    Blocked(usize, std::net::Ipv4Addr),
}

const UNDO: &str = "settings-undo";

pub struct SettingsView {
    pub state: SettingsState,
    store: std::rc::Rc<dyn Store>,
    show_advanced: bool,
    autostart: Option<Autostart>,
    message: Option<Note>,
    new_domain: String,
    pending_domain: Option<NormalizedDomain>,
    new_resolver: String,
    new_blocked: String,
    import_path: String,
    saving: Option<Receiver<Saved>>,
    save_again: bool,
    switching: Option<Receiver<Switched>>,
    reporting: Option<Receiver<std::io::Result<std::path::PathBuf>>>,
    browsing: Option<Receiver<Option<std::path::PathBuf>>>,
    removed: Option<Removed>,
    lang: Lang,
}

const MODE_WIDTH: f32 = 204.0;

/// The line under the "Start with Windows" switch.
pub(super) fn autostart_hint(autostart: Autostart) -> &'static str {
    if autostart.allowed {
        "Gui.Autostart.Hint"
    } else {
        "Gui.Autostart.NeedsInstall"
    }
}

fn mode_label(lang: Lang, mode: Mode) -> String {
    text::get(lang, &format!("Gui.Mode.{}", mode.name()))
}

impl SettingsView {
    pub fn load(store: std::rc::Rc<dyn Store>) -> Self {
        SettingsView {
            state: store.load(),
            autostart: store.autostart(),
            store,
            show_advanced: false,
            message: None,
            new_domain: String::new(),
            pending_domain: None,
            new_resolver: String::new(),
            new_blocked: String::new(),
            import_path: String::new(),
            saving: None,
            save_again: false,
            switching: None,
            reporting: None,
            browsing: None,
            removed: None,
            lang: Lang::En,
        }
    }

    /// Reads the settings again unless something is still being written.
    pub fn reload(&mut self) {
        if self.saving.is_none() && self.switching.is_none() {
            self.state = self.store.load();
            self.autostart = self.store.autostart();
        }
    }

    /// Whether AI-DNS can start with Windows here, and whether it does, as last chosen.
    pub fn autostart(&self) -> Option<Autostart> {
        self.autostart
    }

    /// Saves at once, in the background; settings are changed only on purpose, so a damaged
    /// file is replaced (a copy is kept) only now.
    pub fn save(&mut self) {
        if self.saving.is_some() {
            self.save_again = true;
            return;
        }
        self.saving = Some(self.store.save_later(self.state.clone()));
    }

    /// Saves and waits, for a run that reads the settings right after.
    pub fn save_now(&mut self) {
        self.finish();
        self.message = Some(match self.store.save(&mut self.state) {
            Ok(()) => Note::Saved,
            Err(e) => Note::Bad(e),
        });
    }

    /// Waits for a save still being written.
    pub fn finish(&mut self) {
        while let Some(saving) = self.saving.take() {
            if let Ok((state, result)) = saving.recv() {
                self.saved(state, result);
            }
            if std::mem::take(&mut self.save_again) {
                self.saving = Some(self.store.save_later(self.state.clone()));
            }
        }
    }

    fn saved(&mut self, state: SettingsState, result: Result<(), String>) {
        self.state.damage = state.damage;
        self.message = Some(match result {
            Ok(()) => Note::Saved,
            Err(e) => Note::Bad(e),
        });
    }

    pub fn change_autostart(&mut self, on: bool) {
        if self.switching.is_some() {
            return;
        }
        // The switch moves at once; it moves back if Windows refuses.
        if let Some(autostart) = &mut self.autostart {
            autostart.on = on;
        }
        self.switching = Some(self.store.set_autostart_later(on));
    }

    /// Picks up what finished in the background and tells about it.
    pub fn poll(&mut self, ctx: &egui::Context) {
        let lang = self.lang;
        if let Some(Ok((state, result))) = self.saving.as_ref().map(Receiver::try_recv) {
            self.saving = None;
            self.saved(state, result);
            if std::mem::take(&mut self.save_again) {
                self.save();
            }
        }
        if let Some(Ok((result, now))) = self.switching.as_ref().map(Receiver::try_recv) {
            self.switching = None;
            self.autostart = now;
            if let Err(e) = result {
                let failed = text::format(lang, "Gui.Autostart.Failed", &[e]);
                self.message = Some(Note::Bad(failed));
            }
        }
        if let Some(Ok(result)) = self.reporting.as_ref().map(Receiver::try_recv) {
            self.reporting = None;
            self.message = Some(match result {
                Ok(path) => Note::Good(text::format(
                    lang,
                    "Report.Written",
                    &[path.to_string_lossy().into_owned()],
                )),
                Err(e) => Note::Bad(text::format(lang, "Report.Failed", &[e.to_string()])),
            });
        }
        if let Some(Ok(chosen)) = self.browsing.as_ref().map(Receiver::try_recv) {
            self.browsing = None;
            if let Some(folder) = chosen {
                self.import_path = folder.to_string_lossy().into_owned();
            }
        }
        if self.saving.is_some()
            || self.switching.is_some()
            || self.reporting.is_some()
            || self.browsing.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
        }
        if toast::chosen(ctx, UNDO)
            && let Some(removed) = self.removed.take()
        {
            let s = &mut self.state.settings;
            match removed {
                Removed::Domain(i, c) => {
                    s.custom_services.insert(i.min(s.custom_services.len()), c)
                }
                Removed::Resolver(i, a) => {
                    s.custom_resolvers
                        .insert(i.min(s.custom_resolvers.len()), a);
                }
                Removed::Blocked(i, a) => {
                    s.blocked_addresses
                        .insert(i.min(s.blocked_addresses.len()), a);
                }
            }
            self.save();
        }
        match self.message.take() {
            Some(Note::Saved) => toast::show(
                ctx,
                Toast::new("saved", Tone::Ok, text::get(lang, "Gui.Settings.Saved")).brief(),
            ),
            Some(Note::Good(line)) => toast::show(ctx, Toast::new("good", Tone::Ok, line)),
            Some(Note::Bad(line)) => toast::show(ctx, Toast::new("bad", Tone::Bad, line)),
            None => {}
        }
    }

    /// Offers to put back what was just removed from a list.
    fn offer_undo(&mut self, ctx: &egui::Context, removed: Removed) {
        let lang = self.lang;
        let name = match &removed {
            Removed::Domain(_, c) => c.domain.clone(),
            Removed::Resolver(_, a) | Removed::Blocked(_, a) => a.to_string(),
        };
        self.removed = Some(removed);
        toast::show(
            ctx,
            Toast::new(
                "removed",
                Tone::Off,
                text::format(lang, "Gui.Settings.Removed", &[name]),
            )
            .action(text::get(lang, "Gui.Settings.Undo"), UNDO),
        );
    }

    pub fn service_modes(&mut self, ui: &mut egui::Ui, lang: Lang, web_only: bool) -> bool {
        let mut changed = false;
        let table: Vec<_> = self
            .state
            .settings
            .service_table()
            .into_iter()
            .filter(|s| !web_only || s.group == services::Group::Web)
            .collect();
        let is_code = |s: &services::Service| s.id.starts_with("code-");
        let code_ids: Vec<String> = table
            .iter()
            .filter(|s| is_code(s))
            .map(|s| s.id.clone())
            .collect();
        let mut code_shown = false;
        for service in table.iter().filter(|s| s.group != services::Group::Custom) {
            let (title, ids) = if is_code(service) {
                if code_shown {
                    continue;
                }
                code_shown = true;
                (text::get(lang, "Service.code"), code_ids.clone())
            } else {
                (text::get(lang, &service.name), vec![service.id.clone()])
            };
            let mut mode = service.mode;
            widgets::control_row(ui, &title, None, MODE_WIDTH, |ui| {
                mode_choice(ui, lang, &ids[0], &title, &mut mode);
            });
            if mode != service.mode {
                for id in &ids {
                    self.state.settings.set_mode(id, mode);
                }
                changed = true;
            }
        }
        changed
    }

    /// Draws the settings; returns true when the user goes back.
    pub fn show(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        self.lang = lang;
        let t = |key: &str| text::get(lang, key);
        let mut back = false;
        widgets::column(ui, |ui| {
            ui.horizontal(|ui| {
                if widgets::plain(ui, &t("Gui.Settings.Back")).clicked() {
                    back = true;
                }
                let font = strong(ui.ctx(), 18.0);
                ui.label(RichText::new(t("Gui.Button.Settings")).font(font));
            });
            // Above the settings, where it is seen however long they are.
            let damage = self
                .state
                .damage
                .as_ref()
                .map(|d| text::format(lang, "Gui.Settings.Damaged", std::slice::from_ref(d)));
            widgets::callout(ui, "damaged", Tone::Bad, damage);
        });
        // Escape goes back, unless it closes a list or leaves a text field first.
        let typing = ui.ctx().memory(|m| m.focused().is_some());
        if !typing
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input(|i| i.key_pressed(egui::Key::Escape))
        {
            back = true;
        }
        ui.add_space(4.0);
        let mut changed = false;
        widgets::scrolled(ui, |ui| {
            changed |= self.basic(ui, lang);
            ui.add_space(12.0);
            let title = t("Gui.Settings.Advanced");
            let hint = t("Gui.Settings.AdvancedShow");
            widgets::card(ui, |ui| {
                if widgets::disclosure_row(ui, &title, Some(&hint), self.show_advanced).clicked() {
                    self.show_advanced = !self.show_advanced;
                }
            });
            let id = ui.scope_id().with("advanced");
            if let Some(more) =
                motion::collapsible(ui, id, self.show_advanced, |ui| self.advanced(ui, lang))
            {
                changed |= more;
            }
        });
        if changed {
            self.save();
            ui.ctx().request_repaint();
        }
        self.poll(ui.ctx());
        back
    }

    fn basic(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let t = |key: &str| text::get(lang, key);
        let mut changed = false;
        widgets::section(ui, &t("Gui.Settings.Services"));
        widgets::muted(ui, &t("Gui.Settings.ServicesHint"));
        widgets::card(ui, |ui| {
            changed |= self.service_modes(ui, lang, false);
        });

        widgets::section(ui, &t("Gui.Settings.Window"));
        widgets::card(ui, |ui| changed |= self.window_settings(ui, lang));

        widgets::section(ui, &t("Gui.Settings.AutoCheck"));
        widgets::card(ui, |ui| changed |= self.look_over_settings(ui, lang));

        widgets::section(ui, &t("Gui.Settings.General"));
        widgets::card(ui, |ui| {
            let s = &mut self.state.settings;
            ui.label(t("Gui.Settings.Language"));
            changed |= widgets::segmented(
                ui,
                &mut s.language,
                &[
                    (Language::Auto, t("Gui.Language.Auto")),
                    (Language::Ru, "Русский".into()),
                    (Language::En, "English".into()),
                ],
            );
            widgets::divider(ui);
            let title = t("Gui.Settings.CheckUpdates");
            changed |= widgets::switch_row(ui, &mut s.check_updates, &title, None).changed();
        });

        widgets::section(ui, &t("Gui.Settings.Help"));
        widgets::card(ui, |ui| {
            let title = t("Gui.Settings.Report");
            let busy = self.reporting.is_some();
            let hint = t(if busy {
                "Gui.Settings.ReportBusy"
            } else {
                "Gui.Settings.ReportHint"
            });
            let help = t("Gui.Settings.ReportHelp");
            let clicked = ui
                .add_enabled_ui(!busy, |ui| {
                    widgets::action_row_help(ui, &title, Some(&hint), &help).clicked()
                })
                .inner;
            if clicked {
                self.reporting = Some(self.store.report_later());
            }
            widgets::divider(ui);
            let title = t("Gui.Settings.Project");
            if widgets::action_row(ui, &title, Some(crate::config::REPOSITORY)).clicked() {
                crate::config::open_link(crate::config::REPOSITORY);
            }
            widgets::divider(ui);
            let title = t("Gui.Settings.Licenses");
            let hint = t("Gui.Settings.LicensesHint");
            if widgets::action_row(ui, &title, Some(&hint)).clicked()
                && !crate::config::open_notices()
            {
                self.message = Some(Note::Bad(t("Gui.Settings.LicensesMissing")));
            }
        });
        changed
    }

    /// Starting, minimizing and quitting.
    fn window_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let t = |key: &str| text::get(lang, key);
        let mut changed = false;
        if let Some(autostart) = self.autostart {
            let mut on = autostart.on;
            let title = t("Gui.Autostart");
            let hint = t(autostart_hint(autostart));
            ui.add_enabled_ui(autostart.allowed || autostart.on, |ui| {
                if widgets::switch_row(ui, &mut on, &title, Some(&hint)).changed() {
                    self.change_autostart(on);
                }
            });
            widgets::divider(ui);
            ui.label(t("Gui.Settings.Minimize"));
            changed |= widgets::segmented(
                ui,
                &mut self.state.settings.minimize_to_tray,
                &[
                    (false, t("Gui.Settings.MinimizeTaskbar")),
                    (true, t("Gui.Settings.MinimizeTray")),
                ],
            );
            widgets::divider(ui);
        }
        let s = &mut self.state.settings;
        let title = t("Gui.Settings.QuitOff");
        let hint = t("Gui.Settings.QuitOffHint");
        changed |= widgets::switch_row(ui, &mut s.quit_turns_off, &title, Some(&hint)).changed();
        if s.quit_turns_off && self.autostart.is_some_and(|a| !a.allowed) {
            let color = palette(ui).warn;
            ui.label(
                RichText::new(t("Gui.Settings.QuitOffPortable"))
                    .small()
                    .color(color),
            );
        }
        changed
    }

    fn look_over_settings(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let t = |key: &str| text::get(lang, key);
        let hint = t(if self.autostart.is_some() {
            "Gui.Settings.AutoCheckHint"
        } else {
            "Gui.Settings.AutoCheckHintTimer"
        });
        let s = &mut self.state.settings;
        let before = s.auto_check.clone();
        let title = t("Gui.Settings.AutoCheckOn");
        widgets::switch_row(ui, &mut s.auto_check.enabled, &title, Some(&hint));
        ui.add_enabled_ui(s.auto_check.enabled, |ui| {
            widgets::divider(ui);
            ui.label(t("Gui.Settings.Every"));
            let hours: Vec<(u32, String)> = CHECK_INTERVALS
                .iter()
                .map(|h| {
                    (
                        *h,
                        text::format(lang, "Gui.Settings.Hours", &[h.to_string()]),
                    )
                })
                .collect();
            widgets::segmented(ui, &mut s.auto_check.interval_hours, &hours);
            widgets::divider(ui);
            let title = t("Gui.Settings.Repair");
            let hint = t("Gui.Settings.RepairHint");
            widgets::switch_row(ui, &mut s.auto_check.repair, &title, Some(&hint));
        });
        before != s.auto_check
    }

    fn advanced(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let t = |key: &str| text::get(lang, key);
        let mut changed = false;
        let mut removed = None;
        let s = &mut self.state.settings;
        let before = (
            s.mode,
            s.hosts,
            s.system.clone(),
            s.confirm_changes,
            s.trace,
            s.use_dns_switch,
        );
        widgets::section(ui, &t("Gui.Settings.Mode"));
        widgets::card(ui, |ui| {
            widgets::segmented(
                ui,
                &mut s.mode,
                &[
                    (ApplyMode::Split, t("Gui.Settings.ModeSplit")),
                    (ApplyMode::Full, t("Gui.Settings.ModeFull")),
                ],
            );
        });
        widgets::section(ui, &t("Gui.Settings.System"));
        widgets::card(ui, |ui| {
            let rows = [
                (&mut s.system.browser_policies, "Gui.Settings.Browsers"),
                (&mut s.system.ipv6, "Gui.Settings.Ipv6"),
                (&mut s.system.nrpt, "Gui.Settings.Nrpt"),
                (&mut s.system.doh, "Gui.Settings.Doh"),
            ];
            for (i, (value, key)) in rows.into_iter().enumerate() {
                if i > 0 {
                    widgets::divider(ui);
                }
                widgets::switch_row(ui, value, &t(key), None);
            }
            widgets::divider(ui);
            ui.label(t("Gui.Settings.Hosts"));
            widgets::segmented(
                ui,
                &mut s.hosts,
                &[
                    (HostsPolicy::Ask, t("Gui.Settings.HostsAsk")),
                    (HostsPolicy::Disable, t("Gui.Settings.HostsDisable")),
                    (HostsPolicy::Keep, t("Gui.Settings.HostsKeep")),
                ],
            );
        });
        widgets::card(ui, |ui| {
            widgets::switch_row(ui, &mut s.confirm_changes, &t("Gui.Settings.Confirm"), None);
            widgets::divider(ui);
            widgets::switch_row(ui, &mut s.trace, &t("Gui.Settings.Trace"), None);
            widgets::divider(ui);
            widgets::switch_row(
                ui,
                &mut s.use_dns_switch,
                &t("Gui.Settings.DnsSwitch"),
                None,
            );
        });
        changed |= before
            != (
                s.mode,
                s.hosts,
                s.system.clone(),
                s.confirm_changes,
                s.trace,
                s.use_dns_switch,
            );

        widgets::section(ui, &t("Gui.Settings.Domains"));
        widgets::card(ui, |ui| {
            let mut remove = None;
            for (i, c) in s.custom_services.iter_mut().enumerate() {
                // The name gets its own line: it can be longer than the window is wide.
                ui.add(egui::Label::new(&c.domain).selectable(true).wrap());
                ui.horizontal(|ui| {
                    let mut mode = c.mode;
                    mode_choice(ui, lang, &format!("custom-{i}"), &c.domain, &mut mode);
                    if mode != c.mode {
                        c.mode = mode;
                        changed = true;
                    }
                    if widgets::close_mark(ui).clicked() {
                        remove = Some(i);
                    }
                });
                widgets::divider(ui);
            }
            if let Some(i) = remove {
                removed = Some(Removed::Domain(i, s.custom_services.remove(i)));
                changed = true;
            }
            match self.pending_domain.clone() {
                Some(pending) => {
                    ui.add(
                        egui::Label::new(text::format(
                            lang,
                            "Gui.Settings.DomainScope",
                            std::slice::from_ref(&pending.domain),
                        ))
                        .wrap(),
                    );
                    ui.horizontal(|ui| {
                        if widgets::plain(ui, &t("Gui.Ask.Apply")).clicked() {
                            s.custom_services.push(CustomService {
                                domain: pending.domain.clone(),
                                mode: Mode::Required,
                            });
                            self.pending_domain = None;
                            self.new_domain.clear();
                            changed = true;
                        }
                        if widgets::plain(ui, &t("Gui.Ask.Cancel")).clicked() {
                            self.pending_domain = None;
                        }
                    });
                }
                None => {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.new_domain)
                                .hint_text("example.com"),
                        )
                        .widget_info(|| {
                            egui::WidgetInfo::labeled(
                                egui::Role::TextInput,
                                true,
                                t("Gui.Settings.Domains"),
                            )
                        });
                        if widgets::plain(ui, &t("Gui.Settings.Add")).clicked() {
                            let table = s.service_table();
                            match normalize_user_domain(&self.new_domain) {
                                None => {
                                    self.message = Some(Note::Bad(text::format(
                                        lang,
                                        "Gui.Settings.DomainInvalid",
                                        std::slice::from_ref(&self.new_domain),
                                    )));
                                }
                                Some(_) if s.custom_services.len() >= CUSTOM_SERVICE_LIMIT => {
                                    self.message = Some(Note::Bad(t("Gui.Settings.Limit")));
                                }
                                Some(d) if services::find_overlap(&d.domain, &table).is_some() => {
                                    self.message = Some(Note::Bad(text::format(
                                        lang,
                                        "Gui.Settings.DomainOverlap",
                                        &[d.domain],
                                    )));
                                }
                                Some(d) => self.pending_domain = Some(d),
                            }
                        }
                    });
                }
            }
        });

        let lists = (s.custom_resolvers.clone(), s.blocked_addresses.clone());
        widgets::section(ui, &t("Gui.Settings.Resolvers"));
        widgets::muted(ui, &t("Gui.Settings.ResolversHint"));
        widgets::card(ui, |ui| {
            if let Some((i, a)) = address_list(
                ui,
                lang,
                &mut s.custom_resolvers,
                &mut self.new_resolver,
                &mut self.message,
                "own",
                &t("Gui.Settings.Resolvers"),
            ) {
                removed = Some(Removed::Resolver(i, a));
            }
        });
        widgets::section(ui, &t("Gui.Settings.Blocked"));
        widgets::card(ui, |ui| {
            if let Some((i, a)) = address_list(
                ui,
                lang,
                &mut s.blocked_addresses,
                &mut self.new_blocked,
                &mut self.message,
                "blocked",
                &t("Gui.Settings.Blocked"),
            ) {
                removed = Some(Removed::Blocked(i, a));
            }
        });

        widgets::section(ui, &t("Gui.Settings.Other"));
        widgets::card(ui, |ui| {
            let label = ui.label(t("Gui.Settings.Pinned"));
            let edit = ui
                .add(
                    egui::TextEdit::singleline(&mut s.pinned_provider)
                        .hint_text(t("Gui.Settings.PinnedHint")),
                )
                .labelled_by(label.id);
            let valid = s.pinned_provider.is_empty()
                || aidns_core::catalog::is_provider_id(&s.pinned_provider);
            if edit.changed() && valid {
                changed = true;
            }
            if !valid {
                widgets::problem(ui, &t("Gui.Settings.PinnedInvalid"));
            }
            widgets::divider(ui);
            let label = ui.label(t("Gui.Settings.LogDir"));
            let edit = ui
                .add(
                    egui::TextEdit::singleline(&mut s.log_directory)
                        .hint_text(t("Gui.Settings.LogDirHint")),
                )
                .labelled_by(label.id);
            let valid = s.log_directory.trim().is_empty()
                || std::path::Path::new(s.log_directory.trim()).is_absolute();
            if edit.lost_focus() && valid {
                changed = true;
            }
            if !valid {
                widgets::problem(ui, &t("Gui.Settings.LogDirInvalid"));
            }
        });

        widgets::section(ui, &t("Gui.Settings.Import"));
        widgets::muted(ui, &t("Gui.Settings.ImportHint"));
        widgets::card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.import_path)
                        .hint_text(t("Gui.Settings.ImportPlaceholder")),
                )
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::TextInput, true, t("Gui.Settings.Import"))
                });
                let picking = self.browsing.is_some();
                let browse = ui
                    .add_enabled_ui(!picking, |ui| widgets::plain(ui, &t("Gui.Settings.Browse")))
                    .inner;
                if browse.clicked() {
                    self.browsing = Some(pick_folder());
                }
                if widgets::plain(ui, &t("Gui.Settings.ImportButton")).clicked() {
                    let file = std::path::Path::new(self.import_path.trim()).join("settings.json");
                    match std::fs::read(&file)
                        .ok()
                        .and_then(|b| aidns_core::settings::parse(&b).ok())
                    {
                        Some(loaded) => {
                            self.state.settings = loaded.settings;
                            changed = true;
                        }
                        None => {
                            self.message = Some(Note::Bad(text::format(
                                lang,
                                "Gui.Settings.ImportFailed",
                                &[file.to_string_lossy().into_owned()],
                            )));
                        }
                    }
                }
            });
        });
        if lists
            != (
                self.state.settings.custom_resolvers.clone(),
                self.state.settings.blocked_addresses.clone(),
            )
        {
            changed = true;
        }
        if let Some(removed) = removed {
            changed = true;
            self.offer_undo(ui.ctx(), removed);
        }
        changed
    }
}

/// Asks for a folder with the system dialog, without making the window wait.
fn pick_folder() -> Receiver<Option<std::path::PathBuf>> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let _ = sender.send(rfd::FileDialog::new().pick_folder());
    });
    receiver
}

fn mode_choice(ui: &mut egui::Ui, lang: Lang, id: &str, name: &str, mode: &mut Mode) {
    let shown = mode_label(lang, *mode);
    let response = egui::ComboBox::from_id_salt(id)
        .width(MODE_WIDTH - 8.0)
        .selected_text(shown.clone())
        .show_ui(ui, |ui| {
            for m in [Mode::Required, Mode::Preferred, Mode::Off] {
                ui.selectable_value(mode, m, mode_label(lang, m));
            }
        })
        .response;
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ComboBox, true, name);
        info.current_text_value = Some(shown.clone());
        info
    });
}

/// A list of addresses with a field to add one; returns what was removed, if anything.
fn address_list(
    ui: &mut egui::Ui,
    lang: Lang,
    list: &mut Vec<std::net::Ipv4Addr>,
    input: &mut String,
    message: &mut Option<Note>,
    id: &str,
    name: &str,
) -> Option<(usize, std::net::Ipv4Addr)> {
    let mut remove = None;
    for (i, a) in list.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(a.to_string()).selectable(true));
            if widgets::close_mark(ui).clicked() {
                remove = Some(i);
            }
        });
    }
    let removed = remove.map(|i| (i, list.remove(i)));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(input)
                .id_salt(id)
                .hint_text("1.2.3.4")
                .desired_width(140.0),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, name));
        if widgets::plain(ui, &text::get(lang, "Gui.Settings.Add")).clicked() {
            match aidns_core::net::parse_public_v4(input) {
                Some(ip) if list.len() < LIST_LIMIT && !list.contains(&ip) => {
                    list.push(ip);
                    input.clear();
                }
                Some(_) => *message = Some(Note::Bad(text::get(lang, "Gui.Settings.Limit"))),
                None => {
                    *message = Some(Note::Bad(text::format(
                        lang,
                        "Gui.Settings.AddressInvalid",
                        std::slice::from_ref(input),
                    )));
                }
            }
        }
    });
    removed
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::gui::testing::{MemoryStore, click, en, has, settle};

    fn view(store: Rc<MemoryStore>, advanced: bool) -> Harness<'static, SettingsView> {
        let mut view = SettingsView::load(store);
        view.show_advanced = advanced;
        let mut harness = Harness::builder()
            .with_size([620.0, 4000.0])
            .build_ui_state(
                |ui, view: &mut SettingsView| {
                    view.show(ui, Lang::En);
                    crate::gui::toast::paint(ui.ctx());
                },
                view,
            );
        settle(&mut harness);
        harness
    }

    fn add(
        h: &mut Harness<'_, SettingsView>,
        field: impl Fn(&mut SettingsView) -> &mut String,
        value: &str,
        nth: usize,
    ) {
        *field(h.state_mut()) = value.into();
        settle(h);
        h.get_all_by_label(&en("Gui.Settings.Add"))
            .nth(nth)
            .unwrap()
            .click();
        settle(h);
    }

    #[test]
    fn basic_changes_are_saved_at_once() {
        let store = MemoryStore::new();
        let mut h = view(store.clone(), false);
        click(&mut h, "Gui.Settings.AutoCheckOn");
        assert!(store.state.borrow().settings.auto_check.enabled);
        h.get_by_label("12 h").click();
        settle(&mut h);
        click(&mut h, "Gui.Settings.Repair");
        assert_eq!(store.state.borrow().settings.auto_check.interval_hours, 12);
        assert!(has(&h, &en("Gui.Settings.Saved")));

        h.get_all_by_value(&en("Gui.Mode.Required"))
            .next()
            .unwrap()
            .click();
        settle(&mut h);
        h.get_all_by_label(&en("Gui.Mode.Off"))
            .last()
            .unwrap()
            .click();
        settle(&mut h);
        assert_eq!(
            store.state.borrow().settings.service_table()[0].mode,
            Mode::Off
        );

        click(&mut h, "Gui.Settings.Report");
        assert!(has(&h, "report.zip"));
        store.fail.set(true);
        click(&mut h, "Gui.Settings.Report");
        assert!(has(&h, "disk is full"));
        click(&mut h, "Gui.Settings.AutoCheckOn");
        assert!(has(&h, "disk is full"));
        click(&mut h, "Gui.Settings.Advanced");
        assert!(has(&h, &en("Gui.Settings.ModeFull")));
    }

    #[test]
    fn the_autostart_switch_shows_what_the_system_says() {
        let store = MemoryStore::new();
        store.autostart.set(Some(Autostart {
            on: false,
            allowed: true,
        }));
        let mut h = view(store.clone(), false);
        assert!(has(&h, &en("Gui.Settings.AutoCheckHint")));
        click(&mut h, "Gui.Autostart");
        assert!(store.autostart.get().unwrap().on);
        assert!(!has(&h, &en("Gui.Settings.QuitOffPortable")));
        store.fail.set(true);
        click(&mut h, "Gui.Autostart");
        assert!(store.autostart.get().unwrap().on, "nothing changed");
        assert!(has(&h, "disk is full"));
        assert_eq!(store.saves.get(), 0, "not a setting of AI-DNS");
        store.fail.set(false);
        click(&mut h, "Gui.Settings.MinimizeTray");
        assert!(store.state.borrow().settings.minimize_to_tray);
        click(&mut h, "Gui.Settings.QuitOff");
        assert!(!store.state.borrow().settings.quit_turns_off);

        // A copy outside Program Files cannot start with Windows.
        let portable = MemoryStore::new();
        portable.autostart.set(Some(Autostart {
            on: false,
            allowed: false,
        }));
        let mut h = view(portable.clone(), false);
        click(&mut h, "Gui.Autostart");
        assert!(!portable.autostart.get().unwrap().on);
        assert!(has(&h, &en("Gui.Settings.QuitOffPortable")));

        let h = view(MemoryStore::new(), false);
        assert!(!has(&h, &en("Gui.Autostart")), "Linux has no icon");
        assert!(has(&h, &en("Gui.Settings.AutoCheckHintTimer")));
    }

    #[test]
    fn advanced_options_lists_and_import() {
        let store = MemoryStore::new();
        store.state.borrow_mut().damage = Some("bad json".into());
        let mut h = view(store.clone(), true);
        assert!(has(&h, "bad json"));
        for key in [
            "Gui.Settings.ModeFull",
            "Gui.Settings.Ipv6",
            "Gui.Settings.Nrpt",
            "Gui.Settings.Doh",
            "Gui.Settings.Browsers",
            "Gui.Settings.HostsKeep",
            "Gui.Settings.Confirm",
            "Gui.Settings.Trace",
            "Gui.Settings.DnsSwitch",
        ] {
            let saves = store.saves.get();
            click(&mut h, key);
            assert_eq!(store.saves.get(), saves + 1, "{key}");
        }
        let saved = store.state.borrow().settings.clone();
        assert_eq!(saved.mode, ApplyMode::Full);
        assert_eq!(saved.hosts, HostsPolicy::Keep);

        add(&mut h, |v| &mut v.new_domain, "not a domain", 0);
        assert!(has(&h, "not a domain"));
        add(&mut h, |v| &mut v.new_domain, "chatgpt.com", 0);
        assert!(h.state().pending_domain.is_none());
        add(&mut h, |v| &mut v.new_domain, "https://Example.org/path", 0);
        assert!(has(&h, "example.org and all its subdomains"));
        click(&mut h, "Gui.Ask.Cancel");
        add(&mut h, |v| &mut v.new_domain, "example.org", 0);
        click(&mut h, "Gui.Ask.Apply");
        assert_eq!(store.state.borrow().settings.custom_services.len(), 1);
        h.get_all_by_value(&en("Gui.Mode.Required"))
            .last()
            .unwrap()
            .click();
        settle(&mut h);
        h.get_all_by_label(&en("Gui.Mode.Preferred"))
            .last()
            .unwrap()
            .click();
        settle(&mut h);
        assert_eq!(
            store.state.borrow().settings.custom_services[0].mode,
            Mode::Preferred
        );
        h.get_all_by_label("×").next().unwrap().click();
        settle(&mut h);
        assert!(store.state.borrow().settings.custom_services.is_empty());
        h.state_mut().state.settings.custom_services = (0..CUSTOM_SERVICE_LIMIT)
            .map(|i| CustomService {
                domain: format!("d{i}.example"),
                mode: Mode::Off,
            })
            .collect();
        add(&mut h, |v| &mut v.new_domain, "more.example", 0);
        assert!(has(&h, &en("Gui.Settings.Limit")));
        h.state_mut().state.settings.custom_services.clear();

        add(&mut h, |v| &mut v.new_resolver, "10.0.0.1", 1);
        assert!(has(&h, "10.0.0.1"));
        add(&mut h, |v| &mut v.new_resolver, "9.9.9.9", 1);
        add(&mut h, |v| &mut v.new_resolver, "9.9.9.9", 1);
        assert!(has(&h, &en("Gui.Settings.Limit")));
        add(&mut h, |v| &mut v.new_blocked, "8.8.8.8", 2);
        let saved = store.state.borrow().settings.clone();
        assert_eq!(
            saved.custom_resolvers,
            vec!["9.9.9.9".parse::<std::net::Ipv4Addr>().unwrap()]
        );
        assert_eq!(saved.blocked_addresses.len(), 1);
        h.get_all_by_label("×").next().unwrap().click();
        settle(&mut h);
        assert!(store.state.borrow().settings.custom_resolvers.is_empty());
        assert!(has(&h, "Removed: 9.9.9.9."));
        click(&mut h, "Gui.Settings.Undo");
        assert_eq!(store.state.borrow().settings.custom_resolvers.len(), 1);
        h.state_mut().state.settings.pinned_provider = "Bad Id".into();
        settle(&mut h);
        assert!(has(&h, &en("Gui.Settings.PinnedInvalid")));

        let dir = tempfile::tempdir().unwrap();
        h.state_mut().import_path = dir.path().to_string_lossy().into_owned();
        click(&mut h, "Gui.Settings.ImportButton");
        assert!(has(&h, "settings.json"));
        let mut old = Settings::default();
        old.trace = true;
        std::fs::write(
            dir.path().join("settings.json"),
            aidns_core::settings::to_document(&old),
        )
        .unwrap();
        store.state.borrow_mut().settings.trace = false;
        click(&mut h, "Gui.Settings.ImportButton");
        assert!(store.state.borrow().settings.trace);
    }
}
