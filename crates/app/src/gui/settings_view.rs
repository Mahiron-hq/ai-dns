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

use super::motion;
use super::theme::{palette, strong};
use super::widgets::{self, Tone};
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
    /// A status checked moments ago, so that opening the window does not check again.
    fn cached_status(&self) -> Option<aidns_core::flow::status::Status> {
        None
    }
    fn remember_status(&self, _: &aidns_core::flow::status::Status) {}
    /// The named VPN tunnel that carries the traffic now, if any.
    fn vpn(&self) -> Option<String> {
        None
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

    fn stamp(&self) -> String {
        crate::status_cache::stamp(aidns_system::current().as_ref())
    }

    fn vpn(&self) -> Option<String> {
        crate::netwatch::tunnel(aidns_system::current().as_ref())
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
        let t = |key: &str| text::get(lang, key);
        let mut back = false;
        widgets::column(ui, |ui| {
            ui.horizontal(|ui| {
                if widgets::plain(ui, &t("Gui.Settings.Back")).clicked() {
                    back = true;
                }
                let font = strong(ui.ctx(), 18.0);
                ui.label(RichText::new(t("Gui.Button.Settings")).font(font));
                if self.message == Some(Note::Saved) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let color = palette(ui).ok;
                        ui.label(RichText::new(t("Gui.Settings.Saved")).small().color(color));
                    });
                }
            });
            // Above the settings, where it is seen however long they are.
            if let Some(damage) = &self.state.damage {
                let text = text::format(lang, "Gui.Settings.Damaged", std::slice::from_ref(damage));
                widgets::callout(ui, "damaged", Tone::Bad, |ui| {
                    ui.label(text);
                });
            }
            match &self.message {
                Some(Note::Good(text)) => widgets::callout(ui, "good", Tone::Ok, |ui| {
                    ui.label(text);
                }),
                Some(Note::Bad(text)) => widgets::callout(ui, "bad", Tone::Bad, |ui| {
                    ui.label(text);
                }),
                Some(Note::Saved) | None => {}
            }
        });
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
            let hint = t("Gui.Settings.ReportHint");
            let help = t("Gui.Settings.ReportHelp");
            if widgets::action_row_help(ui, &title, Some(&hint), &help).clicked() {
                self.message = Some(match self.store.report() {
                    Ok(path) => Note::Good(text::format(
                        lang,
                        "Report.Written",
                        &[path.to_string_lossy().into_owned()],
                    )),
                    Err(e) => Note::Bad(text::format(lang, "Report.Failed", &[e.to_string()])),
                });
            }
            widgets::divider(ui);
            ui.hyperlink_to(t("Gui.Settings.Project"), crate::config::REPOSITORY);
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
                    if let Err(e) = self.store.set_autostart(on) {
                        let failed = text::format(lang, "Gui.Autostart.Failed", &[e]);
                        self.message = Some(Note::Bad(failed));
                    }
                    self.autostart = self.store.autostart();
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
        let s = &mut self.state.settings;
        widgets::section(ui, &t("Gui.Settings.Mode"));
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
        widgets::section(ui, &t("Gui.Settings.System"));
        widgets::switch_row(
            ui,
            &mut s.system.browser_policies,
            &t("Gui.Settings.Browsers"),
            None,
        );
        widgets::switch_row(ui, &mut s.system.ipv6, &t("Gui.Settings.Ipv6"), None);
        widgets::switch_row(ui, &mut s.system.nrpt, &t("Gui.Settings.Nrpt"), None);
        widgets::switch_row(ui, &mut s.system.doh, &t("Gui.Settings.Doh"), None);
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
        widgets::switch_row(ui, &mut s.confirm_changes, &t("Gui.Settings.Confirm"), None);
        widgets::switch_row(ui, &mut s.trace, &t("Gui.Settings.Trace"), None);
        widgets::switch_row(
            ui,
            &mut s.use_dns_switch,
            &t("Gui.Settings.DnsSwitch"),
            None,
        );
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
        widgets::section(ui, &t("Gui.Settings.Domains"));
        let mut remove = None;
        for (i, c) in s.custom_services.iter_mut().enumerate() {
            // The name gets its own line: it can be longer than the window is wide.
            ui.label(&c.domain);
            ui.horizontal(|ui| {
                let mut mode = c.mode;
                mode_choice(ui, lang, &format!("custom-{i}"), &c.domain, &mut mode);
                if mode != c.mode {
                    c.mode = mode;
                    changed = true;
                }
                if ui.small_button("×").clicked() {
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
                    ui.text_edit_singleline(&mut self.new_domain)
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
        widgets::section(ui, &t("Gui.Settings.Resolvers"));
        ui.label(
            RichText::new(t("Gui.Settings.ResolversHint"))
                .small()
                .color(palette(ui).muted),
        );
        changed |= address_list(
            ui,
            lang,
            &mut s.custom_resolvers,
            &mut self.new_resolver,
            &mut self.message,
            "own",
            &t("Gui.Settings.Resolvers"),
        );
        widgets::section(ui, &t("Gui.Settings.Blocked"));
        changed |= address_list(
            ui,
            lang,
            &mut s.blocked_addresses,
            &mut self.new_blocked,
            &mut self.message,
            "blocked",
            &t("Gui.Settings.Blocked"),
        );
        let label = ui.label(t("Gui.Settings.Pinned"));
        let before = s.pinned_provider.clone();
        ui.text_edit_singleline(&mut s.pinned_provider)
            .labelled_by(label.id);
        if s.pinned_provider != before
            && (s.pinned_provider.is_empty()
                || aidns_core::catalog::is_provider_id(&s.pinned_provider))
        {
            changed = true;
        }
        let label = ui.label(t("Gui.Settings.LogDir"));
        if ui
            .text_edit_singleline(&mut s.log_directory)
            .labelled_by(label.id)
            .lost_focus()
        {
            changed = true;
        }
        ui.add_space(8.0);
        widgets::section(ui, &t("Gui.Settings.Import"));
        ui.label(
            RichText::new(t("Gui.Settings.ImportHint"))
                .small()
                .color(palette(ui).muted),
        );
        ui.horizontal_wrapped(|ui| {
            ui.text_edit_singleline(&mut self.import_path)
                .widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::TextInput, true, t("Gui.Settings.Import"))
                });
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
                        )))
                    }
                }
            }
        });
        changed
    }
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

fn address_list(
    ui: &mut egui::Ui,
    lang: Lang,
    list: &mut Vec<std::net::Ipv4Addr>,
    input: &mut String,
    message: &mut Option<Note>,
    id: &str,
    name: &str,
) -> bool {
    let mut changed = false;
    let mut remove = None;
    for (i, a) in list.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(a.to_string());
            if ui.small_button("×").clicked() {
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
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, name));
        if widgets::plain(ui, &text::get(lang, "Gui.Settings.Add")).clicked() {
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
