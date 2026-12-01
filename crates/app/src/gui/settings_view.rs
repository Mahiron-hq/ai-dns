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

use super::switch::switch;
use super::{AMBER, GREEN, GREY, RED};
use crate::autostart::Autostart;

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
}

pub struct SystemStore;

impl Store for SystemStore {
    fn load(&self) -> SettingsState {
        crate::runner::settings(aidns_system::current().as_ref())
    }

    fn save(&self, state: &mut SettingsState) -> Result<(), String> {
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
        let language = self.load().settings.language;
        crate::autostart::set(on, crate::lang::resolve(None, language))
    }

    fn stamp(&self) -> String {
        aidns_core::flow::load_ledger(aidns_system::current().as_ref())
            .map(|l| {
                let applied = l.applied.map(|a| a.time).unwrap_or_default();
                format!("{applied}|{}", l.records.len())
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Note {
    Saved,
    Good(String),
    Bad(String),
}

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
}

const MODE_WIDTH: f32 = 170.0;

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(14.0);
    ui.heading(title);
}

fn small(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    ui.label(RichText::new(text).small().color(color));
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
        }
    }

    /// Saves at once; settings are changed only on purpose, so a damaged file is replaced (a copy
    /// is kept) only now.
    pub fn save(&mut self) {
        self.message = Some(match self.store.save(&mut self.state) {
            Ok(()) => Note::Saved,
            Err(e) => Note::Bad(e),
        });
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
        egui::Grid::new("services")
            .num_columns(2)
            .spacing([16.0, 6.0])
            .show(ui, |ui| {
                for service in table.iter().filter(|s| s.group != services::Group::Custom) {
                    ui.label(text::get(lang, &service.name));
                    let mut mode = service.mode;
                    egui::ComboBox::from_id_salt(&service.id)
                        .width(MODE_WIDTH)
                        .selected_text(mode_label(lang, mode))
                        .show_ui(ui, |ui| {
                            for m in [Mode::Required, Mode::Preferred, Mode::Off] {
                                ui.selectable_value(&mut mode, m, mode_label(lang, m));
                            }
                        });
                    if mode != service.mode {
                        self.state.settings.set_mode(&service.id, mode);
                        changed = true;
                    }
                    ui.end_row();
                }
            });
        changed
    }

    /// Draws the settings; returns true when the user goes back.
    pub fn show(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let t = |key: &str| text::get(lang, key);
        let mut back = false;
        ui.horizontal(|ui| {
            if ui.button(t("Gui.Settings.Back")).clicked() {
                back = true;
            }
            ui.heading(t("Gui.Button.Settings"));
        });
        if let Some(damage) = &self.state.damage {
            ui.label(
                RichText::new(text::format(
                    lang,
                    "Gui.Settings.Damaged",
                    std::slice::from_ref(damage),
                ))
                .color(RED),
            );
        }
        // Above the settings, where it is seen however long they are.
        match &self.message {
            Some(Note::Saved) => {
                ui.label(RichText::new(t("Gui.Settings.Saved")).color(GREEN));
            }
            Some(Note::Good(text)) => {
                ui.label(RichText::new(text).color(GREEN));
            }
            Some(Note::Bad(text)) => {
                ui.label(RichText::new(text).color(RED));
            }
            None => {}
        }
        ui.separator();
        let mut changed = false;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                changed |= self.basic(ui, lang);
                ui.add_space(16.0);
                ui.separator();
                let header = egui::CollapsingHeader::new(
                    RichText::new(t("Gui.Settings.Advanced")).heading(),
                )
                .id_salt("advanced")
                .open(Some(self.show_advanced))
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    changed |= self.advanced(ui, lang);
                });
                if header.header_response.clicked() {
                    self.show_advanced = !self.show_advanced;
                }
            });
        if changed {
            self.save();
            ui.ctx().request_repaint();
        }
        back
    }

    fn basic(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let t = |key: &str| text::get(lang, key);
        let s = &mut self.state.settings;
        let mut changed = false;
        ui.heading(t("Gui.Settings.Services"));
        ui.label(
            RichText::new(t("Gui.Settings.ServicesHint"))
                .small()
                .color(GREY),
        );
        let _ = s;
        changed |= self.service_modes(ui, lang, false);

        section(ui, &t("Gui.Settings.Run"));
        if let Some(autostart) = self.autostart {
            let mut on = autostart.on;
            if switch(ui, &mut on, &t("Gui.Autostart")).changed() {
                if let Err(e) = self.store.set_autostart(on) {
                    let failed = text::format(lang, "Gui.Autostart.Failed", &[e]);
                    self.message = Some(Note::Bad(failed));
                }
                self.autostart = self.store.autostart();
            }
            if autostart.unprotected && autostart.on {
                small(ui, &t("Gui.Autostart.Unprotected"), AMBER);
            }
        }
        let hint = if self.autostart.is_some() {
            "Gui.Settings.AutoCheckHint"
        } else {
            "Gui.Settings.AutoCheckHintTimer"
        };
        let s = &mut self.state.settings;
        let auto_before = s.auto_check.clone();
        switch(
            ui,
            &mut s.auto_check.enabled,
            &t("Gui.Settings.AutoCheckOn"),
        );
        small(ui, &t(hint), GREY);
        ui.add_enabled_ui(s.auto_check.enabled, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(t("Gui.Settings.Every"));
                for hours in CHECK_INTERVALS {
                    ui.selectable_value(
                        &mut s.auto_check.interval_hours,
                        hours,
                        text::format(lang, "Gui.Settings.Hours", &[hours.to_string()]),
                    );
                }
            });
            switch(ui, &mut s.auto_check.repair, &t("Gui.Settings.Repair"));
        });
        changed |= auto_before != s.auto_check;
        changed |= switch(ui, &mut s.check_updates, &t("Gui.Settings.CheckUpdates")).changed();

        section(ui, &t("Gui.Settings.Language"));
        let before = s.language;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut s.language, Language::Auto, t("Gui.Language.Auto"));
            ui.selectable_value(&mut s.language, Language::Ru, "Русский");
            ui.selectable_value(&mut s.language, Language::En, "English");
        });
        changed |= before != s.language;

        section(ui, &t("Gui.Settings.Help"));
        if ui.button(t("Gui.Settings.Report")).clicked() {
            self.message = Some(match self.store.report() {
                Ok(path) => Note::Good(text::format(
                    lang,
                    "Report.Written",
                    &[path.to_string_lossy().into_owned()],
                )),
                Err(e) => Note::Bad(text::format(lang, "Report.Failed", &[e.to_string()])),
            });
        }
        ui.hyperlink_to(t("Gui.Settings.Project"), crate::config::REPOSITORY);
        changed
    }

    fn advanced(&mut self, ui: &mut egui::Ui, lang: Lang) -> bool {
        let t = |key: &str| text::get(lang, key);
        let mut changed = false;
        let s = &mut self.state.settings;
        ui.heading(t("Gui.Settings.Mode"));
        let before = (
            s.mode,
            s.hosts,
            s.system.clone(),
            s.confirm_changes,
            s.trace,
            s.use_dns_switch,
        );
        ui.radio_value(&mut s.mode, ApplyMode::Split, t("Gui.Settings.ModeSplit"));
        ui.radio_value(&mut s.mode, ApplyMode::Full, t("Gui.Settings.ModeFull"));
        ui.add_space(8.0);
        ui.heading(t("Gui.Settings.System"));
        switch(
            ui,
            &mut s.system.browser_policies,
            &t("Gui.Settings.Browsers"),
        );
        switch(ui, &mut s.system.ipv6, &t("Gui.Settings.Ipv6"));
        switch(ui, &mut s.system.nrpt, &t("Gui.Settings.Nrpt"));
        switch(ui, &mut s.system.doh, &t("Gui.Settings.Doh"));
        ui.label(t("Gui.Settings.Hosts"));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut s.hosts, HostsPolicy::Ask, t("Gui.Settings.HostsAsk"));
            ui.selectable_value(
                &mut s.hosts,
                HostsPolicy::Disable,
                t("Gui.Settings.HostsDisable"),
            );
            ui.selectable_value(&mut s.hosts, HostsPolicy::Keep, t("Gui.Settings.HostsKeep"));
        });
        switch(ui, &mut s.confirm_changes, &t("Gui.Settings.Confirm"));
        switch(ui, &mut s.trace, &t("Gui.Settings.Trace"));
        switch(ui, &mut s.use_dns_switch, &t("Gui.Settings.DnsSwitch"));
        changed |= before
            != (
                s.mode,
                s.hosts,
                s.system.clone(),
                s.confirm_changes,
                s.trace,
                s.use_dns_switch,
            );

        ui.add_space(8.0);
        ui.heading(t("Gui.Settings.Domains"));
        let mut remove = None;
        for (i, c) in s.custom_services.iter_mut().enumerate() {
            // The name gets its own line: it can be longer than the window is wide.
            ui.label(&c.domain);
            ui.horizontal(|ui| {
                let mut mode = c.mode;
                egui::ComboBox::from_id_salt(format!("custom-{i}"))
                    .width(MODE_WIDTH)
                    .selected_text(mode_label(lang, mode))
                    .show_ui(ui, |ui| {
                        for m in [Mode::Required, Mode::Preferred, Mode::Off] {
                            ui.selectable_value(&mut mode, m, mode_label(lang, m));
                        }
                    });
                if mode != c.mode {
                    c.mode = mode;
                    changed = true;
                }
                if ui.small_button("✖").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            s.custom_services.remove(i);
            changed = true;
        }
        match self.pending_domain.clone() {
            Some(pending) => {
                ui.label(text::format(
                    lang,
                    "Gui.Settings.DomainScope",
                    std::slice::from_ref(&pending.domain),
                ));
                ui.horizontal(|ui| {
                    if ui.button(t("Gui.Ask.Apply")).clicked() {
                        s.custom_services.push(CustomService {
                            domain: pending.domain.clone(),
                            mode: Mode::Required,
                        });
                        self.pending_domain = None;
                        self.new_domain.clear();
                        changed = true;
                    }
                    if ui.button(t("Gui.Ask.Cancel")).clicked() {
                        self.pending_domain = None;
                    }
                });
            }
            None => {
                ui.horizontal_wrapped(|ui| {
                    ui.text_edit_singleline(&mut self.new_domain);
                    if ui.button(t("Gui.Settings.Add")).clicked() {
                        let table = s.service_table();
                        match normalize_user_domain(&self.new_domain) {
                            None => {
                                self.message = Some(Note::Bad(text::format(
                                    lang,
                                    "Gui.Settings.DomainInvalid",
                                    std::slice::from_ref(&self.new_domain),
                                )))
                            }
                            Some(_) if s.custom_services.len() >= CUSTOM_SERVICE_LIMIT => {
                                self.message = Some(Note::Bad(t("Gui.Settings.Limit")))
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

        ui.add_space(8.0);
        ui.heading(t("Gui.Settings.Resolvers"));
        ui.label(
            RichText::new(t("Gui.Settings.ResolversHint"))
                .small()
                .color(GREY),
        );
        changed |= address_list(
            ui,
            lang,
            &mut s.custom_resolvers,
            &mut self.new_resolver,
            &mut self.message,
            "own",
        );
        ui.heading(t("Gui.Settings.Blocked"));
        changed |= address_list(
            ui,
            lang,
            &mut s.blocked_addresses,
            &mut self.new_blocked,
            &mut self.message,
            "blocked",
        );
        ui.label(t("Gui.Settings.Pinned"));
        let before = s.pinned_provider.clone();
        ui.text_edit_singleline(&mut s.pinned_provider);
        if s.pinned_provider != before
            && (s.pinned_provider.is_empty()
                || aidns_core::catalog::is_provider_id(&s.pinned_provider))
        {
            changed = true;
        }
        ui.label(t("Gui.Settings.LogDir"));
        if ui.text_edit_singleline(&mut s.log_directory).lost_focus() {
            changed = true;
        }
        ui.add_space(8.0);
        ui.heading(t("Gui.Settings.Import"));
        ui.label(
            RichText::new(t("Gui.Settings.ImportHint"))
                .small()
                .color(GREY),
        );
        ui.horizontal_wrapped(|ui| {
            ui.text_edit_singleline(&mut self.import_path);
            if ui.button(t("Gui.Settings.ImportButton")).clicked() {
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
                        )))
                    }
                }
            }
        });
        changed
    }
}

fn address_list(
    ui: &mut egui::Ui,
    lang: Lang,
    list: &mut Vec<std::net::Ipv4Addr>,
    input: &mut String,
    message: &mut Option<Note>,
    id: &str,
) -> bool {
    let mut changed = false;
    let mut remove = None;
    for (i, a) in list.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(a.to_string());
            if ui.small_button("✖").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        list.remove(i);
        changed = true;
    }
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(input)
                .id_salt(id)
                .desired_width(140.0),
        );
        if ui.button(text::get(lang, "Gui.Settings.Add")).clicked() {
            match aidns_core::net::parse_public_v4(input) {
                Some(ip) if list.len() < LIST_LIMIT && !list.contains(&ip) => {
                    list.push(ip);
                    input.clear();
                    changed = true;
                }
                Some(_) => *message = Some(Note::Bad(text::get(lang, "Gui.Settings.Limit"))),
                None => {
                    *message = Some(Note::Bad(text::format(
                        lang,
                        "Gui.Settings.AddressInvalid",
                        std::slice::from_ref(input),
                    )))
                }
            }
        }
    });
    changed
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
            unprotected: true,
        }));
        let mut h = view(store.clone(), false);
        assert!(has(&h, &en("Gui.Settings.AutoCheckHint")));
        click(&mut h, "Gui.Autostart");
        assert!(store.autostart.get().unwrap().on);
        assert!(has(&h, &en("Gui.Autostart.Unprotected")));
        store.fail.set(true);
        click(&mut h, "Gui.Autostart");
        assert!(store.autostart.get().unwrap().on, "nothing changed");
        assert!(has(&h, "disk is full"));
        assert_eq!(store.saves.get(), 0, "not a setting of AI-DNS");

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
        h.get_all_by_label("✖").next().unwrap().click();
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
        h.get_all_by_label("✖").next().unwrap().click();
        settle(&mut h);
        assert!(store.state.borrow().settings.custom_resolvers.is_empty());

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
