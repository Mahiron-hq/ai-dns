//! Settings in two levels: the basics anyone needs, and the rest for experienced users.

use aidns_core::domain::{NormalizedDomain, normalize_user_domain};
use aidns_core::flow::{SettingsState, save_settings};
use aidns_core::services::{self, Mode};
use aidns_core::settings::{
    ApplyMode, CHECK_INTERVALS, CUSTOM_SERVICE_LIMIT, CustomService, HostsPolicy, LIST_LIMIT,
    Language,
};
use aidns_core::text::{self, Lang};
use eframe::egui::{self, RichText};

use super::{GREEN, GREY, RED};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Basic,
    Advanced,
}

pub struct SettingsView {
    pub state: SettingsState,
    tab: Tab,
    message: Option<(String, bool)>,
    new_domain: String,
    pending_domain: Option<NormalizedDomain>,
    new_resolver: String,
    new_blocked: String,
    import_path: String,
}

fn mode_label(lang: Lang, mode: Mode) -> String {
    text::get(lang, &format!("Gui.Mode.{}", mode.name()))
}

impl SettingsView {
    pub fn load() -> Self {
        let platform = aidns_system::current();
        SettingsView {
            state: crate::runner::settings(platform.as_ref()),
            tab: Tab::Basic,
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
        let platform = aidns_system::current();
        let result = crate::console::prepare(platform.as_ref()).and_then(|_| {
            save_settings(platform.as_ref(), &mut self.state, true).map_err(|e| e.to_string())
        });
        let schedule = if self.state.settings.auto_check.enabled {
            crate::schedule::register(
                self.state.settings.auto_check.interval_hours,
                crate::lang::resolve(None, self.state.settings.language),
            )
        } else {
            crate::schedule::unregister()
        };
        self.message = Some(match (result, schedule) {
            (Ok(_), Ok(())) => ("Gui.Settings.Saved".into(), true),
            (Err(e), _) | (_, Err(e)) => (e, false),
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
            ui.selectable_value(&mut self.tab, Tab::Basic, t("Gui.Settings.Basic"));
            ui.selectable_value(&mut self.tab, Tab::Advanced, t("Gui.Settings.Advanced"));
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
        ui.separator();
        let mut changed = false;
        egui::ScrollArea::vertical().show(ui, |ui| {
            changed |= match self.tab {
                Tab::Basic => self.basic(ui, lang),
                Tab::Advanced => self.advanced(ui, lang),
            };
        });
        if changed {
            self.save();
        }
        if let Some((message, ok)) = &self.message {
            let text = if *ok { t(message) } else { message.clone() };
            ui.label(RichText::new(text).color(if *ok { GREEN } else { RED }));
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
        let s = &mut self.state.settings;
        ui.add_space(12.0);
        ui.heading(t("Gui.Settings.Language"));
        let before = s.language;
        ui.horizontal(|ui| {
            ui.selectable_value(&mut s.language, Language::Auto, t("Gui.Language.Auto"));
            ui.selectable_value(&mut s.language, Language::Ru, "Русский");
            ui.selectable_value(&mut s.language, Language::En, "English");
        });
        changed |= before != s.language;
        ui.add_space(12.0);
        ui.heading(t("Gui.Settings.AutoCheck"));
        ui.label(
            RichText::new(t("Gui.Settings.AutoCheckHint"))
                .small()
                .color(GREY),
        );
        let auto_before = s.auto_check.clone();
        ui.checkbox(&mut s.auto_check.enabled, t("Gui.Settings.AutoCheckOn"));
        ui.add_enabled_ui(s.auto_check.enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label(t("Gui.Settings.Every"));
                for hours in CHECK_INTERVALS {
                    ui.selectable_value(
                        &mut s.auto_check.interval_hours,
                        hours,
                        text::format(lang, "Gui.Settings.Hours", &[hours.to_string()]),
                    );
                }
            });
            ui.checkbox(&mut s.auto_check.repair, t("Gui.Settings.Repair"));
        });
        changed |= auto_before != s.auto_check;
        ui.add_space(12.0);
        ui.heading(t("Gui.Settings.Help"));
        if ui.button(t("Gui.Settings.Report")).clicked() {
            let platform = aidns_system::current();
            let path = crate::report::default_path();
            self.message = Some(
                match crate::report::build(
                    platform.as_ref(),
                    &platform.data_dir().join("logs"),
                    &[],
                )
                .and_then(|b| std::fs::write(&path, b))
                {
                    Ok(()) => (
                        text::format(
                            lang,
                            "Report.Written",
                            &[path.to_string_lossy().into_owned()],
                        ),
                        false,
                    ),
                    Err(e) => (text::format(lang, "Report.Failed", &[e.to_string()]), false),
                },
            );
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
        ui.checkbox(&mut s.system.browser_policies, t("Gui.Settings.Browsers"));
        ui.checkbox(&mut s.system.ipv6, t("Gui.Settings.Ipv6"));
        ui.checkbox(&mut s.system.nrpt, t("Gui.Settings.Nrpt"));
        ui.checkbox(&mut s.system.doh, t("Gui.Settings.Doh"));
        ui.horizontal(|ui| {
            ui.label(t("Gui.Settings.Hosts"));
            ui.selectable_value(&mut s.hosts, HostsPolicy::Ask, t("Gui.Settings.HostsAsk"));
            ui.selectable_value(
                &mut s.hosts,
                HostsPolicy::Disable,
                t("Gui.Settings.HostsDisable"),
            );
            ui.selectable_value(&mut s.hosts, HostsPolicy::Keep, t("Gui.Settings.HostsKeep"));
        });
        ui.checkbox(&mut s.confirm_changes, t("Gui.Settings.Confirm"));
        ui.checkbox(&mut s.trace, t("Gui.Settings.Trace"));
        ui.checkbox(&mut s.use_dns_switch, t("Gui.Settings.DnsSwitch"));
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
            ui.horizontal(|ui| {
                ui.label(&c.domain);
                let mut mode = c.mode;
                egui::ComboBox::from_id_salt(format!("custom-{i}"))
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
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.new_domain);
                    if ui.button(t("Gui.Settings.Add")).clicked() {
                        let table = s.service_table();
                        match normalize_user_domain(&self.new_domain) {
                            None => {
                                self.message = Some((
                                    text::format(
                                        lang,
                                        "Gui.Settings.DomainInvalid",
                                        std::slice::from_ref(&self.new_domain),
                                    ),
                                    false,
                                ))
                            }
                            Some(_) if s.custom_services.len() >= CUSTOM_SERVICE_LIMIT => {
                                self.message = Some((t("Gui.Settings.Limit"), false))
                            }
                            Some(d) if services::find_overlap(&d.domain, &table).is_some() => {
                                self.message = Some((
                                    text::format(lang, "Gui.Settings.DomainOverlap", &[d.domain]),
                                    false,
                                ));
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
        ui.horizontal(|ui| {
            ui.label(t("Gui.Settings.Pinned"));
            let before = s.pinned_provider.clone();
            ui.text_edit_singleline(&mut s.pinned_provider);
            if s.pinned_provider != before
                && (s.pinned_provider.is_empty()
                    || aidns_core::catalog::is_provider_id(&s.pinned_provider))
            {
                changed = true;
            }
        });
        ui.horizontal(|ui| {
            ui.label(t("Gui.Settings.LogDir"));
            if ui.text_edit_singleline(&mut s.log_directory).lost_focus() {
                changed = true;
            }
        });
        ui.add_space(8.0);
        ui.heading(t("Gui.Settings.Import"));
        ui.label(
            RichText::new(t("Gui.Settings.ImportHint"))
                .small()
                .color(GREY),
        );
        ui.horizontal(|ui| {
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
                        self.message = Some((
                            text::format(
                                lang,
                                "Gui.Settings.ImportFailed",
                                &[file.to_string_lossy().into_owned()],
                            ),
                            false,
                        ))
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
    message: &mut Option<(String, bool)>,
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
                Some(_) => *message = Some((text::get(lang, "Gui.Settings.Limit"), false)),
                None => {
                    *message = Some((
                        text::format(
                            lang,
                            "Gui.Settings.AddressInvalid",
                            std::slice::from_ref(input),
                        ),
                        false,
                    ))
                }
            }
        }
    });
    changed
}
