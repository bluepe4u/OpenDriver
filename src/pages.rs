//! App-wide state and the pages that are not about one device: macros and
//! the background helper.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Event, Layout};

use crate::background;
use crate::config::{Action, Config, MAX_MACROS, Macro, Step, clean_name};
use crate::keys;
use crate::ui::{self, Palette, regular};

/// State every page can see.
pub struct Shared {
    pub config: Config,
    /// Demo mode: nothing is saved, started or sent anywhere.
    pub demo: bool,
    pub helper_running: bool,
    /// The "run a background helper?" dialog is open.
    pub asking: bool,
    /// Slot of the macro currently recording key presses.
    recording: Option<u8>,
    checked: Instant,
}

impl Shared {
    pub fn new(demo: bool) -> Self {
        let config = if demo { demo_config() } else { Config::load() };
        if !demo && config.background {
            background::start();
        }
        Shared {
            config,
            demo,
            helper_running: false,
            asking: false,
            recording: None,
            checked: Instant::now() - Duration::from_secs(5),
        }
    }

    /// Refresh the helper's running state about once a second.
    pub fn tick(&mut self) {
        if self.checked.elapsed() >= Duration::from_secs(1) {
            self.checked = Instant::now();
            self.helper_running = if self.demo { self.config.background } else { background::running() };
        }
    }

    /// Save the configuration and bring the helper in line with it.
    pub fn commit(&mut self) {
        if self.demo {
            self.helper_running = self.config.background;
            return;
        }
        self.config.save();
        if !self.config.background {
            background::stop();
        } else if background::running() {
            background::reload();
        } else {
            background::start();
        }
        self.checked = Instant::now() - Duration::from_secs(5);
    }

    fn set_autostart(&mut self, on: bool) {
        self.config.autostart = on;
        if !self.demo {
            background::set_autostart(on);
        }
    }

    /// Switch the helper off together with everything that depends on it.
    fn turn_off(&mut self) {
        self.config.background = false;
        if self.config.autostart {
            self.set_autostart(false);
        }
        self.commit();
    }
}

/// The confirmation every background feature goes through first.
pub fn background_dialog(ctx: &egui::Context, p: &Palette, shared: &mut Shared) {
    if !shared.asking {
        return;
    }
    let modal = egui::Modal::new(egui::Id::unique("background-dialog")).frame(ui::dialog_frame(p)).show(ctx, |ui| {
        ui.set_width(420.0);
        ui::text(ui, "Run a background helper?", ui::title(19.0), p.text);
        ui.add_space(4.0);
        let body = "Macros and per-app profiles only work if a small helper keeps running after you close this window.\n\n\
            •  It sleeps until you press a macro button or switch apps: no polling, no input hooks, no network.\n\
            •  It shows an icon in the notification area, where you can quit it at any time.\n\
            •  Nothing starts with Windows unless you also switch that on.\n\n\
            DPI, polling rate, lighting, button binds and profiles never need it.";
        ui.label(egui::RichText::new(body).font(regular(14.0)).color(p.muted));
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui::button(ui, p, "Turn on") {
                shared.config.background = true;
                shared.asking = false;
                shared.commit();
            }
            ui.add_space(6.0);
            if ui::link(ui, p, "Not now") {
                shared.asking = false;
            }
        });
    });
    if modal.should_close() {
        shared.asking = false;
    }
}

/// A line of introduction under the window header.
fn intro(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add_space(16.0);
    ui::text(ui, text, regular(14.0), p.muted);
    ui.add_space(6.0);
}

/// "Ctrl + C  ›  Ctrl + V" for a recorded key sequence.
fn describe(steps: &[Step]) -> String {
    const MODS: [(u16, &str); 4] =
        [(keys::VK_CONTROL, "Ctrl"), (keys::VK_SHIFT, "Shift"), (keys::VK_ALT, "Alt"), (keys::VK_WIN, "Win")];
    let mut held: Vec<u16> = Vec::new();
    let mut combos = Vec::new();
    for step in steps {
        match *step {
            Step::Down(vk) if MODS.iter().any(|(m, _)| *m == vk) => held.push(vk),
            Step::Up(vk) => held.retain(|h| *h != vk),
            Step::Down(vk) => {
                let mut parts: Vec<String> =
                    MODS.iter().filter(|(m, _)| held.contains(m)).map(|(_, name)| (*name).to_owned()).collect();
                parts.push(keys::vk_name(vk));
                combos.push(parts.join(" + "));
            }
        }
    }
    combos.join("  ›  ")
}

pub fn macros_page(ui: &mut egui::Ui, p: &Palette, shared: &mut Shared) {
    intro(ui, p, "Key sequences, text snippets and shortcuts you can put on a button.");
    let mut changed = false;

    if !shared.config.background {
        ui::card(ui, p, "Background helper is off", |ui| {
            ui::caption(
                ui,
                p,
                "Macros are played by a small helper that has to keep running. You can prepare them here; they start working once it is on.",
            );
            if ui::button(ui, p, "Turn on…") {
                shared.asking = true;
            }
            ui.add_space(4.0);
        });
    }

    // While recording, key presses become steps of that macro.
    if let Some(slot) = shared.recording {
        let events = ui.input(|i| i.events.clone());
        if let Some(Macro { action: Action::Keys { steps, .. }, .. }) =
            shared.config.macros.iter_mut().find(|m| m.slot == slot)
        {
            for event in events {
                let Event::Key { key, pressed: true, repeat: false, modifiers, .. } = event else { continue };
                let Some((_, vk)) = keys::from_egui(key) else { continue };
                if steps.len() >= 60 {
                    break;
                }
                let mods = keys::mods_from_egui(modifiers);
                let held: Vec<u16> = [
                    (keys::CTRL, keys::VK_CONTROL),
                    (keys::SHIFT, keys::VK_SHIFT),
                    (keys::ALT, keys::VK_ALT),
                    (keys::WIN, keys::VK_WIN),
                ]
                .iter()
                .filter(|(bit, _)| mods & bit != 0)
                .map(|(_, vk)| *vk)
                .collect();
                steps.extend(held.iter().map(|m| Step::Down(*m)));
                steps.push(Step::Down(vk));
                steps.push(Step::Up(vk));
                steps.extend(held.iter().rev().map(|m| Step::Up(*m)));
                changed = true;
            }
        } else {
            shared.recording = None;
        }
    }

    let mut delete = None;
    let recording = shared.recording;
    let mut set_recording = None;
    let wide = ui.available_width() >= 640.0;
    let count = shared.config.macros.len();
    let mut draw = |ui: &mut egui::Ui, m: &mut Macro| {
        let title = format!("Slot {} · sent by the device as F{}", m.slot, 12 + m.slot as u16);
        ui::card(ui, p, &title, |ui| {
            ui.horizontal(|ui| {
                let mut name = m.name.clone();
                if ui::text_field(ui, p, &mut name, "Name", 180.0).changed() {
                    m.name = name.chars().filter(|c| !c.is_control()).take(crate::config::NAME_LIMIT).collect();
                    changed = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui::link(ui, p, "Delete") {
                        delete = Some(m.slot);
                    }
                });
            });

            let mut kind = match m.action {
                Action::Keys { .. } => 0,
                Action::Text(_) => 1,
                Action::Launch(_) => 2,
            };
            let id = format!("macro-kind-{}", m.slot);
            if ui::segmented(ui, p, &id, &["Keys", "Text", "Open"], &mut kind, None) {
                m.action = match kind {
                    0 => Action::Keys { steps: Vec::new(), delay: 20 },
                    1 => Action::Text(String::new()),
                    _ => Action::Launch(String::new()),
                };
                set_recording = Some(None);
                changed = true;
            }

            match &mut m.action {
                Action::Keys { steps, delay } => {
                    let on_air = recording == Some(m.slot);
                    let summary = match (steps.is_empty(), on_air) {
                        (true, true) => "Press the keys now…".to_owned(),
                        (true, false) => "Nothing recorded yet.".to_owned(),
                        _ => describe(steps),
                    };
                    ui.label(egui::RichText::new(summary).font(regular(14.0)).color(if steps.is_empty() {
                        p.muted
                    } else {
                        p.text
                    }));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        if ui::pill(ui, p, if on_air { "Stop recording" } else { "Record" }, on_air) {
                            set_recording = Some(if on_air { None } else { Some(m.slot) });
                        }
                        if !steps.is_empty() && ui::link(ui, p, "Clear") {
                            steps.clear();
                            changed = true;
                        }
                    });
                    let mut d = *delay as f32;
                    ui::row(ui, p, "Pause between keys", &format!("{delay} ms"));
                    if ui::slider(ui, p, &format!("macro-delay-{}", m.slot), &mut d, 0.0, 200.0, false) {
                        let d = (d / 5.0).round() as u16 * 5;
                        if d != *delay {
                            *delay = d;
                            changed = true;
                        }
                    }
                }
                Action::Text(text) => {
                    let resp = egui::Frame::new()
                        .fill(p.well)
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(text)
                                    .frame(egui::Frame::new())
                                    .hint_text("Text to type")
                                    .font(regular(14.0))
                                    .text_color(p.text)
                                    .desired_rows(3)
                                    .desired_width(f32::INFINITY),
                            )
                        })
                        .inner;
                    changed |= resp.changed();
                }
                Action::Launch(target) => {
                    let width = ui.available_width() - 26.0;
                    changed |= ui::text_field(ui, p, target, "Program, file, folder or web address", width).changed();
                }
            }
            ui.add_space(2.0);
        });
    };

    if wide {
        ui.spacing_mut().item_spacing.x = 14.0;
        ui.columns(2, |cols| {
            for (i, m) in shared.config.macros.iter_mut().enumerate() {
                draw(&mut cols[i % 2], m);
            }
        });
    } else {
        for m in shared.config.macros.iter_mut() {
            draw(ui, m);
        }
    }

    if let Some(next) = set_recording {
        shared.recording = next;
        // Keep typed keys out of any text field while recording.
        ui.memory_mut(|m| m.stop_text_input());
    }
    if let Some(slot) = delete {
        shared.config.macros.retain(|m| m.slot != slot);
        shared.recording = None;
        changed = true;
    }

    if count == 0 {
        ui::caption(ui, p, "No macros yet.");
    }
    if count < MAX_MACROS {
        ui.add_space(2.0);
        if ui::button(ui, p, "New macro")
            && let Some(slot) = shared.config.free_slot()
        {
            let name = clean_name(&format!("Macro {slot}"));
            shared.config.macros.push(Macro { slot, name, action: Action::Keys { steps: Vec::new(), delay: 20 } });
            shared.config.macros.sort_by_key(|m| m.slot);
            changed = true;
        }
    }
    ui.add_space(6.0);
    ui::caption(ui, p, "To use a macro, open a device, go to Buttons, pick a button and choose the macro.");

    if changed {
        shared.commit();
    }
}

pub fn background_page(ui: &mut egui::Ui, p: &Palette, shared: &mut Shared) {
    intro(ui, p, "OpenDriver runs nothing in the background unless you allow it here.");
    let on = shared.config.background;

    ui::card(ui, p, "Helper", |ui| {
        let mut wanted = on;
        let hint = "A small helper that keeps running after this window is closed. It sleeps until a macro button is pressed or another app comes to the front.";
        if ui::toggle_row(ui, p, "Allow background helper", hint, &mut wanted) {
            if wanted {
                shared.asking = true; // confirmed in a dialog first
            } else {
                shared.turn_off();
            }
        }
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let (color, status) = match (on, shared.helper_running) {
                (false, _) => (p.muted, "Off. Nothing is running."),
                (true, true) => (p.accent, "Running."),
                (true, false) => (p.warn, "Allowed, but not running right now."),
            };
            ui::dot(ui, color);
            ui::text(ui, status, regular(13.0), p.muted);
            if on && !shared.helper_running && ui::link(ui, p, "Start") {
                shared.commit();
            }
        });
        ui.add_space(2.0);
    });

    ui.add_enabled_ui(on, |ui| {
        ui::card(ui, p, "Options", |ui| {
            let mut autostart = shared.config.autostart;
            if ui::toggle_row(ui, p, "Start with Windows", "Adds the helper to your start-up programs.", &mut autostart) {
                shared.set_autostart(autostart);
                shared.commit();
            }
            ui.add_space(6.0);
            let mut follow = shared.config.app_profiles;
            let hint = "Puts a device on the profile you chose for the app in front. Rules are set per device, on its Apps tab.";
            if ui::toggle_row(ui, p, "Switch profiles per app", hint, &mut follow) {
                shared.config.app_profiles = follow;
                shared.commit();
            }
            ui.add_space(6.0);
            let mut alert = shared.config.battery_alert;
            let hint = "The helper reads the battery every ten minutes and notifies you once when it reaches the low-battery level set for the device.";
            if ui::toggle_row(ui, p, "Low battery notification", hint, &mut alert) {
                shared.config.battery_alert = alert;
                shared.commit();
            }
            ui.add_space(2.0);
        });
    });

    ui::card(ui, p, "What needs it", |ui| {
        let macros = shared.config.macros.len();
        ui::row(ui, p, "Macros", &format!("{macros} configured"));
        let rules = shared.config.rules.len();
        let following = if shared.config.app_profiles { "on" } else { "off" };
        ui::row(ui, p, "Per-app profiles", &format!("{rules} rules · {following}"));
        ui::row(ui, p, "Low battery notification", if shared.config.battery_alert { "On" } else { "Off" });
        ui::caption(
            ui,
            p,
            "DPI, polling rate, power, lighting, button binds and profiles are stored on the device and work without it.",
        );
        ui.add_space(2.0);
    });
}

fn demo_config() -> Config {
    Config {
        macros: vec![
            Macro {
                slot: 1,
                name: "Copy, new tab, paste".into(),
                action: Action::Keys {
                    steps: vec![
                        Step::Down(keys::VK_CONTROL),
                        Step::Down(0x43),
                        Step::Up(0x43),
                        Step::Up(keys::VK_CONTROL),
                        Step::Down(keys::VK_CONTROL),
                        Step::Down(0x54),
                        Step::Up(0x54),
                        Step::Up(keys::VK_CONTROL),
                        Step::Down(keys::VK_CONTROL),
                        Step::Down(0x56),
                        Step::Up(0x56),
                        Step::Up(keys::VK_CONTROL),
                    ],
                    delay: 20,
                },
            },
            Macro { slot: 2, name: "Signature".into(), action: Action::Text("Best regards,\nAlex".into()) },
        ],
        ..Config::default()
    }
}
