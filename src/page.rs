//! One device: its connection to the worker and its settings page.

use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Key, Layout, Modifiers};

use crate::devices::{ButtonSpec, Model};
use crate::keys;
use crate::pages::Shared;
use crate::profiles::{self, Profile};
use crate::razer::{Bind, Button, Cmd, DPI_MIN, Dpi, Effect, Hub, Light, Link, Power, Settings, Snapshot};
use crate::ui::{self, Palette, mono, regular, semibold};

const DEBOUNCE: Duration = Duration::from_millis(250);
const COLORS: [[u8; 3]; 8] = [
    [0xFF, 0xFF, 0xFF],
    [0x44, 0xD6, 0x2C],
    [0x00, 0xC8, 0xB4],
    [0x2E, 0x8B, 0xFF],
    [0x8A, 0x5C, 0xFF],
    [0xFF, 0x4F, 0xA3],
    [0xFF, 0x3B, 0x30],
    [0xFF, 0x9F, 0x0A],
];

/// What was changed from this window, so it can be taken back.
///
/// A step is recorded when a change made here has reached the device; what
/// the device changes by itself (its DPI button) is followed without one.
#[derive(Default)]
pub struct History {
    /// What the device was on when it connected.
    original: Option<Settings>,
    /// What it was last known to have settled on.
    baseline: Option<Settings>,
    past: Vec<Settings>,
    future: Vec<Settings>,
    /// A change made here is on its way to the device.
    dirty: bool,
}

impl History {
    const DEPTH: usize = 50;

    /// A change is being made from this window.
    pub fn touch(&mut self) {
        self.dirty = true;
    }

    /// The device has settled on `now`.
    pub fn settle(&mut self, now: &Settings) {
        if self.original.is_none() {
            self.original = Some(now.clone());
        }
        if let Some(before) = self.baseline.take()
            && self.dirty
            && before != *now
        {
            self.past.push(before);
            if self.past.len() > Self::DEPTH {
                self.past.remove(0);
            }
            self.future.clear();
        }
        self.baseline = Some(now.clone());
        self.dirty = false;
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Whether the device differs from how it was found.
    pub fn can_revert(&self, now: &Settings) -> bool {
        self.original.as_ref().is_some_and(|original| original != now)
    }

    /// Step back: returns what to put the device on.
    pub fn undo(&mut self, now: &Settings) -> Option<Settings> {
        let target = self.past.pop()?;
        self.future.push(now.clone());
        self.baseline = Some(target.clone());
        self.dirty = false;
        Some(target)
    }

    pub fn redo(&mut self, now: &Settings) -> Option<Settings> {
        let target = self.future.pop()?;
        self.past.push(now.clone());
        self.baseline = Some(target.clone());
        self.dirty = false;
        Some(target)
    }

    pub fn original(&self) -> Option<&Settings> {
        self.original.as_ref()
    }

    /// The device went away; the next one starts afresh.
    pub fn forget(&mut self) {
        *self = History::default();
    }
}

pub struct Device {
    pub model: &'static Model,
    /// Position in the catalogue, which is how the worker knows the device.
    index: usize,
    /// `None` in demo mode, where nothing is sent anywhere.
    hub: Option<Hub>,
    pub snap: Snapshot,
    /// What the controls show; follows the device except while being edited.
    edit: Option<Settings>,
    /// Commands handed to the worker so far.
    sent: u64,
    /// Changes from sliders, held back briefly so a drag is one write.
    pending: Vec<(Cmd, Instant)>,
    history: History,
    profiles: Vec<Profile>,
    /// Show separate X and Y sliders even while both values are equal.
    split: bool,
    /// Text being typed as an exact DPI, and whether it still needs focus.
    dpi_text: Option<(String, bool)>,
    /// Name being typed for a new profile, and whether it still needs focus.
    profile_name: Option<(String, bool)>,
    /// A share code being pasted in, and whether the field still needs focus.
    import_code: Option<(String, bool)>,
    /// What the last copy or import did, shown briefly.
    share_note: Option<(&'static str, Instant)>,
    /// Which tab is showing: an index into `tabs()`.
    tab: usize,
    /// Button layer being edited: 0 = normal, 1 = shift.
    layer: usize,
    /// Index of the button whose function is being chosen.
    picking: Option<usize>,
    /// The picker is waiting for a key combination.
    capturing: bool,
    /// The last choice was refused because it would remove left click.
    refused: bool,
    /// The picker was just opened and has not taken over the current bind's values yet.
    fresh: bool,
    /// DPI offered for a clutch bind, and index of the rapid-fire rate offered.
    clutch_dpi: f32,
    turbo_rate: usize,
    /// The app rule being put together: program name and chosen profile.
    rule_app: String,
    rule_profile: Option<String>,
    /// Programs with a window open, once the user asked for the list.
    running: Option<Vec<String>>,
}

/// Where a device's state comes from.
pub enum Source {
    /// The worker serving real hardware.
    Live(Hub),
    /// Sample data, for `--demo`.
    Demo,
    /// A catalogue entry that is not shown as connected in the demo.
    Absent,
}

/// The tabs of a device page.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Settings,
    Buttons,
    Apps,
}

impl Device {
    pub fn new(model: &'static Model, index: usize, source: Source) -> Self {
        let (hub, snap, profiles) = match source {
            Source::Live(hub) => (Some(hub), Snapshot::default(), profiles::load(model.id)),
            Source::Demo => {
                let (snap, profiles) = demo_data(model);
                (None, snap, profiles)
            }
            Source::Absent => (None, Snapshot::default(), Vec::new()),
        };
        Device {
            model,
            index,
            hub,
            snap,
            edit: None,
            sent: 0,
            pending: Vec::new(),
            history: History::default(),
            profiles,
            split: false,
            dpi_text: None,
            profile_name: None,
            import_code: None,
            share_note: None,
            tab: 0,
            layer: 0,
            picking: None,
            capturing: false,
            refused: false,
            fresh: false,
            clutch_dpi: 400.0,
            turbo_rate: 1,
            rule_app: String::new(),
            rule_profile: None,
            running: None,
        }
    }

    /// Hand a command to the worker without recording a step.
    fn send_quiet(&mut self, cmd: Cmd) {
        if let Some(hub) = &self.hub {
            self.sent += 1;
            hub.send(self.index, cmd);
        }
    }

    /// Write a change to the device now.
    fn send(&mut self, cmd: Cmd) {
        self.history.touch();
        self.send_quiet(cmd);
    }

    /// Read the device again from scratch.
    pub fn reload(&mut self) {
        if self.snap.link == Link::Online {
            self.send_quiet(Cmd::Reload);
        }
    }

    /// Write a change once the user stops adjusting it.
    fn send_later(&mut self, cmd: Cmd) {
        self.history.touch();
        self.pending.retain(|(c, _)| c.key() != cmd.key());
        self.pending.push((cmd, Instant::now() + DEBOUNCE));
    }

    pub fn flush(&mut self, ctx: &egui::Context) {
        if self.pending.is_empty() {
            return;
        }
        let now = Instant::now();
        let (due, waiting): (Vec<_>, Vec<_>) = self.pending.drain(..).partition(|(_, at)| *at <= now);
        self.pending = waiting;
        for (cmd, _) in due {
            self.send(cmd);
        }
        if !self.pending.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }

    /// Take the device's state as the truth unless the user is mid-change.
    pub fn sync(&mut self, pointer_down: bool) {
        let quiet = self.pending.is_empty() && !pointer_down;
        let Some(hub) = &self.hub else {
            // Demo: nothing to follow, so what the controls show is the state.
            if self.edit.is_none() {
                self.edit = self.snap.settings.clone();
            }
            if quiet && let Some(now) = &self.edit {
                self.history.settle(now);
            }
            return;
        };
        self.snap = hub.snapshot(self.index);
        let settled = quiet && self.snap.seq == self.sent;
        match &self.snap.settings {
            None => {
                self.edit = None;
                self.history.forget();
            }
            Some(now) => {
                if settled || self.edit.is_none() {
                    self.edit = Some(now.clone());
                }
                if settled {
                    self.history.settle(now);
                }
            }
        }
    }

    fn save_profiles(&self) {
        if self.hub.is_some() {
            profiles::save(self.model.id, &self.profiles);
            // A running helper switches between these, so it has to hear about edits.
            crate::background::reload();
        }
    }

    /// Show the tab at this position, if there is one.
    pub fn show_tab(&mut self, tab: usize) {
        self.tab = tab;
    }

    /// Whether the device is plugged in (awake or not).
    pub fn present(&self) -> bool {
        self.snap.link != Link::Missing
    }

    /// One-line state for the device list.
    pub fn status(&self) -> String {
        match (self.snap.link, self.snap.battery) {
            (Link::Online, Some((level, true))) => format!("Charging · {level}%"),
            (Link::Online, Some((level, false))) => format!("{} · {level}%", self.model.kind),
            (Link::Online, None) => format!("{} · cable", self.model.kind),
            (Link::Asleep, _) => "Asleep".into(),
            (Link::Missing, _) => "Not connected".into(),
        }
    }

    fn tabs(&self, s: &Settings) -> Vec<(Tab, &'static str)> {
        let mut tabs = vec![(Tab::Settings, "Settings")];
        if !s.buttons.is_empty() {
            tabs.push((Tab::Buttons, "Buttons"));
        }
        tabs.push((Tab::Apps, "Apps"));
        tabs
    }

    pub fn page(&mut self, ui: &mut egui::Ui, p: &Palette, shared: &mut Shared) {
        ui.add_space(16.0);
        let Some(mut s) = self.edit.take() else {
            self.empty(ui, p);
            return;
        };
        if self.snap.link != Link::Online {
            ui.disable();
        }

        // Tabs on the left; undo, redo and revert on the right.
        let tabs = self.tabs(&s);
        self.tab = self.tab.min(tabs.len() - 1);
        let mut jump: Option<Settings> = None;
        ui::line(ui, 34.0, |ui| {
            let labels: Vec<&str> = tabs.iter().map(|(_, label)| *label).collect();
            let width = 113.0 * tabs.len() as f32;
            ui::segmented(ui, p, "device-tab", &labels, &mut self.tab, Some(width));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let quiet = !ui.ctx().egui_wants_keyboard_input();
                let keys = |ui: &mut egui::Ui, shift: bool, key: Key| {
                    let mods = if shift { Modifiers::CTRL | Modifiers::SHIFT } else { Modifiers::CTRL };
                    quiet && ui.input_mut(|i| i.consume_key(mods, key))
                };
                let revert = ui::link_if(ui, p, "Revert", self.history.can_revert(&s));
                let redo_keys = keys(ui, true, Key::Z) || keys(ui, false, Key::Y);
                let redo = ui::link_if(ui, p, "Redo", self.history.can_redo()) || redo_keys;
                let undo = ui::link_if(ui, p, "Undo", self.history.can_undo()) || keys(ui, false, Key::Z);
                if undo {
                    jump = self.history.undo(&s);
                } else if redo {
                    jump = self.history.redo(&s);
                } else if revert && let Some(original) = self.history.original().cloned() {
                    // Going back to the start is a change like any other: it can be undone.
                    self.history.touch();
                    jump = Some(original);
                }
            });
        });
        ui.add_space(6.0);
        if let Some(target) = jump {
            for cmd in target.commands_from(Some(&s)) {
                self.send_quiet(cmd);
            }
            s = target;
        }

        if !self.model.tested {
            ui::card(ui, p, "Not yet run on real hardware", |ui| {
                ui::caption(
                    ui,
                    p,
                    "Support for this model comes from the OpenRazer project's device data. The settings below should work; button binds stay off until they have been confirmed on a real one.",
                );
                ui.add_space(2.0);
            });
        }
        let wide = ui.available_width() >= 640.0;
        match tabs[self.tab].0 {
            Tab::Buttons => self.buttons_tab(ui, p, &mut s, shared),
            Tab::Apps => self.apps_tab(ui, p, shared),
            Tab::Settings if wide => {
                ui.spacing_mut().item_spacing.x = 14.0;
                ui.columns(2, |cols| {
                    self.sensitivity(&mut cols[0], p, &mut s);
                    self.power(&mut cols[0], p, &mut s);
                    self.polling(&mut cols[1], p, &mut s);
                    self.lighting(&mut cols[1], p, &mut s);
                    self.profiles_card(&mut cols[1], p, &mut s);
                });
            }
            Tab::Settings => {
                self.sensitivity(ui, p, &mut s);
                self.polling(ui, p, &mut s);
                self.power(ui, p, &mut s);
                self.lighting(ui, p, &mut s);
                self.profiles_card(ui, p, &mut s);
            }
        }
        self.footer(ui, p);
        self.edit = Some(s);
        ui.add_space(8.0);
    }

    /// Name for the window header.
    pub fn title(&self) -> String {
        format!("{} {}", self.model.maker, self.model.name)
    }

    /// Connection state for the window header: colour and words.
    pub fn link_status(&self, p: &Palette) -> (egui::Color32, &'static str) {
        match self.snap.link {
            Link::Online if self.snap.wired => (p.ok, "Connected · cable"),
            Link::Online => (p.ok, "Connected · 2.4 GHz"),
            Link::Asleep => (p.warn, "Asleep or off"),
            Link::Missing => (p.muted, "Not connected"),
        }
    }

    fn empty(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (title, hint) = match self.snap.link {
            Link::Missing => {
                ("Not connected".to_owned(), format!("Plug in the {}'s USB dongle or its cable.", self.model.name))
            }
            _ => (
                "Waiting for the device".to_owned(),
                "Move it or press a button to wake it. Its switch must be on 2.4 GHz, not Bluetooth.".to_owned(),
            ),
        };
        ui.add_space(110.0);
        ui.vertical_centered(|ui| {
            ui::text(ui, title, ui::title(18.0), p.text);
            ui.add_space(2.0);
            ui::text(ui, hint, regular(14.0), p.muted);
        });
    }

    /// Change the current DPI; the selected stage follows it.
    fn change_dpi(&mut self, s: &mut Settings, dpi: Dpi, now: bool) {
        if dpi == s.dpi {
            return;
        }
        s.dpi = dpi;
        let cmd = match s.active {
            Some(i) => {
                s.stages[i] = dpi;
                Cmd::Stages(s.stages.clone(), i)
            }
            None => Cmd::Dpi(dpi),
        };
        if now { self.send(cmd) } else { self.send_later(cmd) }
    }

    fn sensitivity(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings) {
        let split = self.split || s.dpi.0 != s.dpi.1 || s.stages.iter().any(|d| d.0 != d.1);

        // The switch lives on the title line; apply it once the card is drawn.
        let mut wants_split = split;
        ui::card_with(
            ui,
            p,
            "Sensitivity",
            |ui| {
                ui::toggle(ui, p, &mut wants_split);
                ui::text(ui, "Separate X / Y", regular(13.0), p.muted);
            },
            |ui| self.sensitivity_body(ui, p, s, split),
        );
        if wants_split != split {
            self.split = wants_split;
            self.dpi_text = None;
            if !wants_split {
                // Back to one value for both axes.
                s.dpi.1 = s.dpi.0;
                s.stages.iter_mut().for_each(|d| d.1 = d.0);
                self.send(Cmd::Stages(s.stages.clone(), s.active.unwrap_or(0)));
                self.send(Cmd::Dpi(s.dpi));
            }
        }
    }

    fn sensitivity_body(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings, split: bool) {
        let max = self.model.dpi_max;
        let snap = |v: f32| ((v / 50.0).round() as u16 * 50).clamp(DPI_MIN, max);
        if let Some((mut buf, focus)) = self.dpi_text.take() {
            // Typing an exact value.
            let resp = ui.add(
                egui::TextEdit::singleline(&mut buf)
                    .frame(egui::Frame::new())
                    .font(semibold(40.0))
                    .text_color(p.text)
                    .char_limit(5)
                    .desired_width(130.0),
            );
            if focus {
                resp.request_focus();
            }
            let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
            if resp.lost_focus() || cancelled {
                if let (false, Ok(v)) = (cancelled, buf.trim().parse::<u32>()) {
                    let v = v.clamp(DPI_MIN as u32, max as u32) as u16;
                    self.change_dpi(s, (v, v), true);
                }
            } else {
                self.dpi_text = Some((buf, false));
            }
        } else if split {
            ui::big_value(ui, p, &format!("{} × {}", s.dpi.0, s.dpi.1), "DPI");
        } else {
            let resp = ui::big_value(ui, p, &s.dpi.0.to_string(), "DPI")
                .on_hover_cursor(egui::CursorIcon::Text)
                .on_hover_text("Click to type an exact value");
            if resp.clicked() {
                self.dpi_text = Some((s.dpi.0.to_string(), true));
            }
        }

        let (lo, hi) = (DPI_MIN as f32, max as f32);
        if split {
            let (mut x, mut y) = (s.dpi.0 as f32, s.dpi.1 as f32);
            let axis = |ui: &mut egui::Ui, label: &str, id: &str, v: &mut f32| {
                ui.horizontal(|ui| {
                    ui::text(ui, label, regular(13.0), p.muted);
                    ui::slider(ui, p, id, v, lo, hi, true)
                })
                .inner
            };
            let moved_x = axis(ui, "X", "dpi-x", &mut x);
            let moved_y = axis(ui, "Y", "dpi-y", &mut y);
            if moved_x || moved_y {
                let dpi = (if moved_x { snap(x) } else { s.dpi.0 }, if moved_y { snap(y) } else { s.dpi.1 });
                self.change_dpi(s, dpi, false);
            }
        } else {
            let mut v = s.dpi.0 as f32;
            if ui::slider(ui, p, "dpi", &mut v, lo, hi, true) {
                self.change_dpi(s, (snap(v), snap(v)), false);
            }
        }

        if s.stages.is_empty() {
            return; // a device without DPI stages
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui::text(ui, "Stages", regular(14.0), p.text);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                if s.stages.len() > 1 && ui::link(ui, p, "Remove") {
                    let i = s.active.unwrap_or(s.stages.len() - 1);
                    s.stages.remove(i);
                    if s.active.is_some() {
                        let i = i.min(s.stages.len() - 1);
                        s.active = Some(i);
                        s.dpi = s.stages[i];
                        self.send(Cmd::Stages(s.stages.clone(), i));
                    } else {
                        self.send(Cmd::Stages(s.stages.clone(), 0));
                        self.send(Cmd::Dpi(s.dpi));
                    }
                }
                if s.stages.len() < self.model.max_stages && ui::link(ui, p, "Add") {
                    s.stages.push(s.dpi);
                    let i = s.stages.len() - 1;
                    s.active = Some(i);
                    self.send(Cmd::Stages(s.stages.clone(), i));
                }
            });
        });
        let labels: Vec<String> =
            s.stages.iter().map(|&(x, y)| if x == y { x.to_string() } else { format!("{x}×{y}") }).collect();
        if let Some(i) = ui::chips(ui, p, "stages", &labels, s.active) {
            s.active = Some(i);
            s.dpi = s.stages[i];
            self.send(Cmd::Stages(s.stages.clone(), i));
        }
        ui::caption(ui, p, "The DPI button cycles through these stages.");
    }

    fn polling(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings) {
        let rates = self.model.poll_rates;
        ui::card(ui, p, "Polling rate", |ui| {
            let labels: Vec<String> = rates.iter().map(|r| format!("{r} Hz")).collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let mut i = rates.iter().position(|r| *r == s.poll).unwrap_or(0);
            if ui::segmented(ui, p, "poll", &labels, &mut i, None) {
                s.poll = rates[i];
                self.send(Cmd::Poll(s.poll));
            }
            ui::caption(ui, p, "Higher is smoother and uses more battery.");
        });
    }

    fn power(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings) {
        let Some(power) = &mut s.power else { return }; // a device without a battery
        ui::card(ui, p, "Power", |ui| {
            let mut minutes = power.idle as f32 / 60.0;
            ui::row(ui, p, "Sleep after", &format!("{} min", (power.idle + 30) / 60));
            if ui::slider(ui, p, "idle", &mut minutes, 1.0, 15.0, false) {
                let idle = minutes.round() as u16 * 60;
                if idle != power.idle {
                    power.idle = idle;
                    self.send_later(Cmd::Idle(idle));
                }
            }
            ui.add_space(6.0);
            let mut low = power.low_battery as f32;
            ui::row(ui, p, "Low battery warning", &format!("{}%", power.low_battery));
            if ui::slider(ui, p, "low", &mut low, 5.0, 50.0, false) {
                let low = (low / 5.0).round() as u8 * 5;
                if low != power.low_battery {
                    power.low_battery = low;
                    self.send_later(Cmd::LowBattery(low));
                }
            }
        });
    }

    fn lighting(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings) {
        let Some(light) = &mut s.light else { return };
        ui::card(ui, p, "Lighting", |ui| {
            const EFFECTS: [Effect; 5] = [Effect::Off, Effect::Static, Effect::Breathe, Effect::Spectrum, Effect::Wave];
            let mut i = EFFECTS.iter().position(|e| *e == light.effect).unwrap_or(0);
            let names = ["Off", "Static", "Breathe", "Spectrum", "Wave"];
            if ui::segmented(ui, p, "effect", &names, &mut i, None) {
                light.effect = EFFECTS[i];
                self.send(Cmd::Light(light.effect, light.color, light.reverse));
            }

            if matches!(light.effect, Effect::Static | Effect::Breathe) {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if let Some(color) = ui::swatches(ui, p, "colors", &COLORS, light.color) {
                        light.color = color;
                        self.send(Cmd::Light(light.effect, color, light.reverse));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.color_edit_button_srgb(&mut light.color).changed() {
                            self.send_later(Cmd::Light(light.effect, light.color, light.reverse));
                        }
                    });
                });
            }

            if light.effect == Effect::Wave {
                ui.add_space(4.0);
                ui::line(ui, 36.0, |ui| {
                    ui::text(ui, "Direction", regular(14.0), p.text);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut i = light.reverse as usize;
                        if ui::segmented(ui, p, "wave", &["Forward", "Reverse"], &mut i, Some(170.0)) {
                            light.reverse = i == 1;
                            self.send(Cmd::Light(light.effect, light.color, light.reverse));
                        }
                    });
                });
            }

            if light.effect != Effect::Off {
                ui.add_space(6.0);
                let mut brightness = light.brightness as f32;
                ui::row(ui, p, "Brightness", &format!("{}%", light.brightness));
                if ui::slider(ui, p, "brightness", &mut brightness, 0.0, 100.0, false) {
                    let brightness = brightness.round() as u8;
                    if brightness != light.brightness {
                        light.brightness = brightness;
                        self.send_later(Cmd::Brightness(brightness));
                    }
                }
            }
        });
    }

    fn profiles_card(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings) {
        ui::card(ui, p, "Profiles", |ui| {
            let current = self.profiles.iter().position(|profile| profile.settings == *s);

            if self.profiles.is_empty() {
                ui::caption(ui, p, "Save the current settings under a name to switch setups in one click.");
            } else {
                let mut apply = None;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for (i, profile) in self.profiles.iter().enumerate() {
                        if ui::pill(ui, p, &profile.name, current == Some(i)) {
                            apply = Some(i);
                        }
                    }
                });
                if let Some(i) = apply {
                    // Only what differs from the current settings is written.
                    let target = self.profiles[i].settings.clone();
                    for cmd in target.commands_from(Some(s)) {
                        self.send(cmd);
                    }
                    *s = target;
                }
            }

            ui.add_space(2.0);
            if let Some((mut name, focus)) = self.profile_name.take() {
                let mut keep = true;
                ui.horizontal(|ui| {
                    let resp = ui::text_field(ui, p, &mut name, "Profile name", 150.0);
                    if focus {
                        resp.request_focus();
                    }
                    let entered = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    let save = ui::button(ui, p, "Save") || entered;
                    let cancel = ui::link(ui, p, "Cancel") || ui.input(|i| i.key_pressed(Key::Escape));
                    let clean = profiles::clean_name(&name);
                    if save && !clean.is_empty() {
                        let profile = Profile { name: clean, settings: s.clone() };
                        match self.profiles.iter_mut().find(|existing| existing.name == profile.name) {
                            Some(existing) => *existing = profile,
                            None => self.profiles.push(profile),
                        }
                        self.save_profiles();
                        keep = false;
                    } else if cancel {
                        keep = false;
                    }
                });
                if keep {
                    self.profile_name = Some((name, false));
                }
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    if current.is_none() && ui::link(ui, p, "Save current as…") {
                        self.profile_name = Some((String::new(), true));
                    }
                    if let Some(i) = current {
                        ui::caption(ui, p, &format!("“{}” is active.", self.profiles[i].name));
                        if ui::link(ui, p, "Delete") {
                            self.profiles.remove(i);
                            self.save_profiles();
                        }
                    }
                });
            }
            self.sharing(ui, p, s, current);
        });
    }

    /// Share codes: a profile as a line of text to send to someone, and the
    /// field that takes one in.
    fn sharing(&mut self, ui: &mut egui::Ui, p: &Palette, s: &Settings, current: Option<usize>) {
        if let Some((mut code, focus)) = self.import_code.take() {
            let mut keep = true;
            ui.horizontal(|ui| {
                let resp = ui::text_field(ui, p, &mut code, "Paste a share code", 150.0);
                if focus {
                    resp.request_focus();
                }
                let entered = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                let import = ui::button(ui, p, "Import") || entered;
                let cancel = ui::link(ui, p, "Cancel") || ui.input(|i| i.key_pressed(Key::Escape));
                if import {
                    match profiles::from_share_code(&code) {
                        Some(mut profile) => {
                            // Keep an existing profile of the same name.
                            let taken = |name: &str| self.profiles.iter().any(|existing| existing.name == name);
                            let base = profile.name.clone();
                            let mut n = 2;
                            while taken(&profile.name) {
                                profile.name = profiles::clean_name(&format!("{base} {n}"));
                                n += 1;
                            }
                            self.profiles.push(profile);
                            self.save_profiles();
                            self.share_note = Some(("Imported. Click the profile to apply it.", Instant::now()));
                            keep = false;
                        }
                        None => self.share_note = Some(("That is not a valid share code.", Instant::now())),
                    }
                } else if cancel {
                    keep = false;
                }
            });
            if keep {
                self.import_code = Some((code, false));
            }
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                if ui::link(ui, p, "Copy share code") {
                    // The active profile under its name, or the current settings.
                    let profile = match current {
                        Some(i) => self.profiles[i].clone(),
                        None => Profile { name: "Shared".into(), settings: s.clone() },
                    };
                    ui.ctx().copy_text(profiles::share_code(&profile));
                    self.share_note = Some(("Copied to the clipboard.", Instant::now()));
                }
                if ui::link(ui, p, "Import code…") {
                    self.import_code = Some((String::new(), true));
                }
            });
        }
        if let Some((note, since)) = self.share_note {
            if since.elapsed() < Duration::from_secs(4) {
                ui::caption(ui, p, note);
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            } else {
                self.share_note = None;
            }
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.add_space(2.0);
        ui.vertical_centered(|ui| {
            let mut line = String::from("Changes are saved on the device.");
            if !self.snap.firmware.is_empty() {
                line += &format!("  ·  Firmware {}  ·  Serial {}", self.snap.firmware, self.snap.serial);
            }
            ui::caption(ui, p, &line);
        });
    }
}

/// Sample data for `--demo`, to look at the UI without any hardware. It is
/// shaped like the model: a cable-only mouse has no battery, and an entry
/// without binds shows none.
fn demo_data(model: &'static Model) -> (Snapshot, Vec<Profile>) {
    let wireless = model.dongle_pid.is_some();
    let basic = !wireless;
    let settings = Settings {
        dpi: (1600, 1600),
        stages: if basic { Vec::new() } else { vec![(400, 400), (800, 800), (1600, 1600), (3200, 3200), (6400, 6400)] },
        active: if basic { None } else { Some(2) },
        poll: 500,
        power: wireless.then_some(Power { idle: 300, low_battery: 15 }),
        light: (!basic).then_some(Light { effect: Effect::Static, color: COLORS[1], brightness: 40, reverse: false }),
        buttons: model
            .buttons
            .iter()
            .map(|spec| {
                let normal = match spec.id {
                    0x04 => Bind::Key { mods: keys::CTRL, key: 0x06 },
                    0x05 => Bind::macro_slot(1),
                    _ => Bind::Mouse(spec.default),
                };
                Button { id: spec.id, layers: [normal, Bind::Mouse(spec.default)] }
            })
            .collect(),
    };
    let mut precise = settings.clone();
    precise.dpi = (800, 800);
    precise.active = if basic { None } else { Some(1) };
    precise.poll = 1000;
    let profiles = vec![
        Profile { name: "Work".into(), settings: settings.clone() },
        Profile { name: "Precise".into(), settings: precise },
    ];
    let snap = Snapshot {
        link: Link::Online,
        wired: !wireless,
        firmware: "1.00".into(),
        serial: "DEMO0000000000".into(),
        battery: wireless.then_some((82, false)),
        settings: Some(settings),
        seq: 0,
    };
    (snap, profiles)
}

// ---------------------------------------------------------------------------
// Buttons
// ---------------------------------------------------------------------------

const MOUSE_FUNCTIONS: [(u8, &str); 7] = [
    (1, "Left click"),
    (2, "Right click"),
    (3, "Middle click"),
    (4, "Back"),
    (5, "Forward"),
    (9, "Scroll up"),
    (10, "Scroll down"),
];
const MEDIA_KEYS: [(u16, &str); 6] = [
    (0xCD, "Play / Pause"),
    (0xB5, "Next track"),
    (0xB6, "Previous track"),
    (0xE9, "Volume up"),
    (0xEA, "Volume down"),
    (0xE2, "Mute"),
];
/// Rapid-fire rates offered, in presses per second.
const TURBO_RATES: [u16; 4] = [5, 10, 15, 20];
const DPI_FUNCTIONS: [(u8, &str); 4] =
    [(1, "Next DPI stage"), (2, "Previous DPI stage"), (6, "Cycle DPI up"), (7, "Cycle DPI down")];

/// What a bind does, in words.
fn bind_label(spec: &ButtonSpec, bind: &Bind, shared: &Shared) -> String {
    let named = |table: &[(u16, &str)], id: u16| table.iter().find(|(i, _)| *i == id).map(|(_, n)| (*n).to_owned());
    match bind {
        Bind::Mouse(f) if *f == spec.default => spec.default_label.to_owned(),
        Bind::Mouse(f) => MOUSE_FUNCTIONS
            .iter()
            .find(|(id, _)| id == f)
            .map(|(_, name)| (*name).to_owned())
            .unwrap_or_else(|| format!("Mouse function {f}")),
        Bind::Key { mods, key } => match bind.as_macro().and_then(|slot| shared.config.macro_in(slot)) {
            Some(m) => format!("Macro · {}", m.name),
            None => keys::combo_name(*mods, *key),
        },
        Bind::Media(usage) => named(&MEDIA_KEYS, *usage).unwrap_or_else(|| format!("Media key {usage:#x}")),
        Bind::Dpi(f) => {
            named(&DPI_FUNCTIONS.map(|(i, n)| (i as u16, n)), *f as u16).unwrap_or_else(|| format!("DPI function {f}"))
        }
        Bind::Clutch((x, y)) if x == y => format!("DPI clutch · {x}"),
        Bind::Clutch((x, y)) => format!("DPI clutch · {x}×{y}"),
        Bind::Turbo { button, interval } => {
            let what = MOUSE_FUNCTIONS.iter().find(|(id, _)| id == button).map_or("Click", |(_, name)| *name);
            format!("Rapid fire · {what} · {}/s", 1000 / (*interval).max(1))
        }
        Bind::DoubleClick(_) => "Double click".to_owned(),
        Bind::Shift => "Shift layer".to_owned(),
        Bind::Disabled => "Disabled".to_owned(),
        Bind::Other(_) => "Custom function".to_owned(),
    }
}

impl Device {
    fn buttons_tab(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings, shared: &mut Shared) {
        if ui.available_width() >= 640.0 {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.columns(2, |cols| {
                self.button_list(&mut cols[0], p, s, shared);
                self.button_help(&mut cols[1], p, s);
            });
        } else {
            self.button_list(ui, p, s, shared);
            self.button_help(ui, p, s);
        }
        self.picker(ui.ctx(), p, s, shared);
    }

    fn open_picker(&mut self, index: usize) {
        self.picking = Some(index);
        self.capturing = false;
        self.refused = false;
        self.fresh = true;
    }

    fn button_list(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings, shared: &mut Shared) {
        let model = self.model;
        ui::card(ui, p, "Buttons", |ui| {
            ui::segmented(ui, p, "button-layer", &["Normal", "Shift layer"], &mut self.layer, None);
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(6.0);
            let mut open = None;
            for (i, button) in s.buttons.iter().enumerate() {
                let Some(spec) = model.buttons.iter().find(|b| b.id == button.id) else { continue };
                let bind = &button.layers[self.layer];
                let changed = *bind != Bind::Mouse(spec.default);
                let label = bind_label(spec, bind, shared);
                if ui::value_row(ui, p, &format!("{:02}", i + 1), spec.name, &label, changed) {
                    open = Some(i);
                }
            }
            if let Some(i) = open {
                self.open_picker(i);
            }
            ui.add_space(4.0);
        });
    }

    fn button_help(&mut self, ui: &mut egui::Ui, p: &Palette, s: &mut Settings) {
        let model = self.model;
        ui::card(ui, p, "How binds work", |ui| {
            ui::caption(
                ui,
                p,
                "Binds are stored in the device. They keep working on any computer, with OpenDriver closed.",
            );
            ui::caption(
                ui,
                p,
                "Bind a button to “Shift layer” and, while you hold it, every other button does what it is set to on the Shift layer instead.",
            );
            ui::caption(
                ui,
                p,
                "Macros are the exception: the device only sends a trigger key, and the background helper plays the macro.",
            );
            ui.add_space(2.0);
        });
        ui::card(ui, p, "Reset", |ui| {
            ui::caption(
                ui,
                p,
                "Put every button back to what it did out of the box, on both layers. Undo takes it back.",
            );
            if ui::pill(ui, p, "Reset all buttons", false) {
                for button in &mut s.buttons {
                    let Some(spec) = model.buttons.iter().find(|b| b.id == button.id) else { continue };
                    for layer in 0..2 {
                        let default = Bind::Mouse(spec.default);
                        if button.layers[layer] != default {
                            button.layers[layer] = default.clone();
                            self.send(Cmd::Bind(button.id, layer as u8, default));
                        }
                    }
                }
            }
            ui.add_space(4.0);
        });
    }

    /// The dialog that chooses what one button does.
    fn picker(&mut self, ctx: &egui::Context, p: &Palette, s: &mut Settings, shared: &mut Shared) {
        let Some(index) = self.picking else { return };
        let Some(spec) = s.buttons.get(index).and_then(|b| self.model.buttons.iter().find(|m| m.id == b.id)) else {
            self.picking = None;
            return;
        };
        let layer = self.layer;
        let current = s.buttons[index].layers[layer].clone();
        let mut choice: Option<Bind> = None;
        let mut close = false;

        // A key combination pressed while the picker is listening.
        if self.capturing {
            for event in ctx.input(|i| i.events.clone()) {
                if let egui::Event::Key { key, pressed: true, modifiers, .. } = event
                    && let Some((usage, _)) = keys::from_egui(key)
                {
                    choice = Some(Bind::Key { mods: keys::mods_from_egui(modifiers), key: usage });
                }
            }
        }

        let modal = egui::Modal::new(egui::Id::unique("bind-picker")).frame(ui::dialog_frame(p)).show(ctx, |ui| {
            ui.set_width(736.0);
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            ui::text(ui, spec.name, ui::title(19.0), p.text);
            let layer_name = if layer == 0 { "Normal layer" } else { "Shift layer" };
            ui::caption(ui, p, &format!("{layer_name}  ·  now: {}", bind_label(spec, &current, shared)));
            if self.refused {
                ui::text(ui, "Left click has to stay on at least one button.", regular(13.0), p.warn);
            }
            if std::mem::take(&mut self.fresh) {
                match current {
                    Bind::Clutch((x, _)) => self.clutch_dpi = x as f32,
                    Bind::Turbo { interval, .. } => {
                        let rate = 1000 / interval.max(1);
                        self.turbo_rate = TURBO_RATES.iter().position(|r| *r >= rate).unwrap_or(TURBO_RATES.len() - 1);
                    }
                    _ => {}
                }
            }
            // Two columns of choices; they scroll if the window is short.
            const COLUMN: f32 = 356.0;
            let room = (ui.ctx().content_rect().height() - 190.0).max(200.0);
            egui::ScrollArea::vertical().max_height(room).show(ui, |ui| {
                let group = |ui: &mut egui::Ui, title: &str, options: Vec<(String, Bind)>| {
                    let mut picked = None;
                    ui.add_space(6.0);
                    ui::caps(ui, title, p.muted);
                    ui.horizontal_wrapped(|ui| {
                        for (label, bind) in options {
                            if ui::pill(ui, p, &label, bind == current) {
                                picked = Some(bind);
                            }
                        }
                    });
                    picked
                };

                ui.horizontal_top(|ui| {
                    // Left: what the button can simply be.
                    ui.vertical(|ui| {
                        ui.set_width(COLUMN);
                        let default = Bind::Mouse(spec.default);
                        let mut basics = vec![(format!("Default · {}", spec.default_label), default)];
                        if layer == 0 {
                            basics.push(("Shift layer".to_owned(), Bind::Shift));
                        }
                        basics.push(("Disabled".to_owned(), Bind::Disabled));

                        let mut mouse: Vec<(String, Bind)> = MOUSE_FUNCTIONS
                            .iter()
                            .filter(|(f, _)| *f != spec.default)
                            .map(|(f, name)| ((*name).to_owned(), Bind::Mouse(*f)))
                            .collect();
                        mouse.push(("Double click".to_owned(), Bind::DoubleClick(1)));
                        let media = MEDIA_KEYS.iter().map(|(u, n)| ((*n).to_owned(), Bind::Media(*u))).collect();

                        for (title, options) in [("Basics", basics), ("Mouse", mouse), ("Media", media)] {
                            if let Some(bind) = group(ui, title, options) {
                                choice = Some(bind);
                            }
                        }

                        ui.add_space(6.0);
                        ui::caps(ui, "Keyboard", p.muted);
                        ui.horizontal_wrapped(|ui| {
                            let is_key = matches!(current, Bind::Key { .. }) && current.as_macro().is_none();
                            if is_key && let Bind::Key { mods, key } = &current {
                                ui::pill(ui, p, &keys::combo_name(*mods, *key), true);
                            }
                            let label = if self.capturing { "Press a key or combination…" } else { "Choose keys…" };
                            if ui::pill(ui, p, label, self.capturing) {
                                self.capturing = !self.capturing;
                            }
                        });
                    });
                    ui.add_space(22.0);

                    // Right: the functions with a setting of their own.
                    ui.vertical(|ui| {
                        ui.set_width(COLUMN);
                        let dpi = DPI_FUNCTIONS.iter().map(|(f, n)| ((*n).to_owned(), Bind::Dpi(*f))).collect();
                        if let Some(bind) = group(ui, "Sensitivity", dpi) {
                            choice = Some(bind);
                        }

                        ui.add_space(6.0);
                        ui::caps(ui, "DPI clutch while held", p.muted);
                        ui.horizontal(|ui| {
                            let dpi = ((self.clutch_dpi / 50.0).round() as u16 * 50).clamp(DPI_MIN, self.model.dpi_max);
                            if ui::pill(ui, p, &format!("Drop to {dpi} DPI"), matches!(current, Bind::Clutch(_))) {
                                choice = Some(Bind::Clutch((dpi, dpi)));
                            }
                            ui::slider(ui, p, "clutch-dpi", &mut self.clutch_dpi, 100.0, 3200.0, true);
                        });

                        ui.add_space(6.0);
                        ui::caps(ui, "Rapid fire while held · presses per second", p.muted);
                        ui.horizontal_wrapped(|ui| {
                            let interval = 1000 / TURBO_RATES[self.turbo_rate];
                            for (button, name) in [(1u8, "Left click"), (2, "Right click"), (3, "Middle click")] {
                                let on = matches!(current, Bind::Turbo { button: b, .. } if b == button);
                                if ui::pill(ui, p, name, on) {
                                    choice = Some(Bind::Turbo { button, interval });
                                }
                            }
                        });
                        let labels = TURBO_RATES.map(|rate| rate.to_string());
                        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                        ui::segmented(ui, p, "turbo-rate", &labels, &mut self.turbo_rate, Some(COLUMN));

                        ui.add_space(6.0);
                        ui::caps(ui, "Macro", p.muted);
                        if shared.config.macros.is_empty() {
                            ui::caption(ui, p, "No macros yet. Create one on the Macros page.");
                        } else if !shared.config.background {
                            ui.horizontal_wrapped(|ui| {
                                ui::caption(ui, p, "Macros need the background helper, which is off.");
                                if ui::link(ui, p, "Turn on…") {
                                    shared.asking = true;
                                    close = true;
                                }
                            });
                        } else {
                            ui.horizontal_wrapped(|ui| {
                                for m in &shared.config.macros {
                                    let bind = Bind::macro_slot(m.slot);
                                    if ui::pill(ui, p, &m.name, bind == current) {
                                        choice = Some(bind);
                                    }
                                }
                            });
                        }
                    });
                });
            });
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui::link(ui, p, "Close") {
                    close = true;
                }
            });
        });
        if modal.should_close() {
            close = true;
        }

        if let Some(bind) = choice {
            // Never leave the mouse without a left click.
            let keeps_left_click = layer != 0
                || s.buttons.iter().enumerate().any(|(i, b)| {
                    let after = if i == index { &bind } else { &b.layers[0] };
                    *after == Bind::Mouse(1)
                });
            if keeps_left_click {
                s.buttons[index].layers[layer] = bind.clone();
                self.send(Cmd::Bind(spec.id, layer as u8, bind));
                close = true;
            } else {
                self.refused = true;
                self.capturing = false;
            }
        }
        if close {
            self.picking = None;
            self.capturing = false;
        }
    }
}

// ---------------------------------------------------------------------------
// Per-app profiles
// ---------------------------------------------------------------------------

impl Device {
    fn apps_tab(&mut self, ui: &mut egui::Ui, p: &Palette, shared: &mut Shared) {
        if ui.available_width() >= 640.0 {
            ui.spacing_mut().item_spacing.x = 14.0;
            ui.columns(2, |cols| {
                self.app_rules(&mut cols[0], p, shared);
                self.app_switching(&mut cols[1], p, shared);
            });
        } else {
            self.app_switching(ui, p, shared);
            self.app_rules(ui, p, shared);
        }
    }

    /// The opt-in switch, its state, and what happens when no rule matches.
    fn app_switching(&mut self, ui: &mut egui::Ui, p: &Palette, shared: &mut Shared) {
        let device = self.model.id;
        ui::card(ui, p, "Automatic switching", |ui| {
            let allowed = shared.config.background;
            let mut on = allowed && shared.config.app_profiles;
            let hint = "When another app comes to the front, the background helper puts this device on the profile you chose for that app. Windows reports the change; nothing is polled, and only the settings that differ are written.";
            if ui::toggle_row(ui, p, "Switch profiles per app", hint, &mut on) {
                if allowed {
                    shared.config.app_profiles = on;
                    shared.commit();
                } else {
                    // The helper has to be agreed to first, in its own dialog.
                    shared.asking = true;
                }
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (color, status) = match (allowed, shared.config.app_profiles, shared.helper_running) {
                    (false, _, _) => (p.muted, "Needs the background helper, which is off."),
                    (true, false, _) => (p.muted, "Off."),
                    (true, true, true) => (p.ok, "On. Following the app in front."),
                    (true, true, false) => (p.warn, "On, but the helper is not running."),
                };
                ui::dot(ui, color);
                ui::text(ui, status, regular(13.0), p.muted);
            });
            ui.add_space(2.0);
        });

        ui::card(ui, p, "When no rule matches", |ui| {
            let current = shared.config.fallback(device).map(str::to_owned);
            let mut choice: Option<Option<String>> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if ui::pill(ui, p, "Leave as is", current.is_none()) {
                    choice = Some(None);
                }
                for profile in &self.profiles {
                    if ui::pill(ui, p, &profile.name, current.as_deref() == Some(profile.name.as_str())) {
                        choice = Some(Some(profile.name.clone()));
                    }
                }
            });
            if let Some(profile) = choice {
                shared.config.set_fallback(device, profile);
                shared.commit();
            }
            ui::caption(
                ui,
                p,
                "While OpenDriver's own window is in front nothing is switched, so you can change settings freely.",
            );
            ui.add_space(2.0);
        });
    }

    /// The rules for this device, and the form that adds one.
    fn app_rules(&mut self, ui: &mut egui::Ui, p: &Palette, shared: &mut Shared) {
        let device = self.model.id;
        ui::card(ui, p, "Rules", |ui| {
            let rules: Vec<(String, String)> = shared
                .config
                .rules
                .iter()
                .filter(|r| r.device == device)
                .map(|r| (r.app.clone(), r.profile.clone()))
                .collect();
            if rules.is_empty() {
                ui::caption(ui, p, "No rules yet. Add one below: an app, and the profile to use while it is in front.");
            }
            let mut remove = None;
            for (app, profile) in &rules {
                let known = self.profiles.iter().any(|saved| saved.name == *profile);
                ui::line(ui, 30.0, |ui| {
                    ui::text(ui, app.clone(), mono(13.0), p.text);
                    ui::text(ui, "→", regular(14.0), p.muted);
                    if known {
                        ui::text(ui, profile.clone(), regular(14.0), p.text);
                    } else {
                        ui::text(ui, format!("{profile} (profile deleted)"), regular(14.0), p.warn);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui::link(ui, p, "Remove") {
                            remove = Some(app.clone());
                        }
                    });
                });
            }
            if let Some(app) = remove {
                shared.config.rules.retain(|r| !(r.device == device && r.app == app));
                shared.commit();
            }
            ui.add_space(2.0);
        });

        ui::card(ui, p, "Add a rule", |ui| {
            if self.profiles.is_empty() {
                ui::caption(ui, p, "Rules choose between saved profiles. Save one on the Settings tab first.");
                ui.add_space(2.0);
                return;
            }
            ui::caps(ui, "App", p.muted);
            let width = ui.available_width() - 26.0;
            ui::text_field(ui, p, &mut self.rule_app, "program.exe", width);
            let label = if self.running.is_some() { "Refresh running apps" } else { "Pick from running apps" };
            if ui::link(ui, p, label) {
                self.running = Some(if shared.demo {
                    ["blender.exe", "chrome.exe", "code.exe", "cs2.exe", "spotify.exe"].map(String::from).to_vec()
                } else {
                    crate::apps::running()
                });
            }
            if let Some(running) = &self.running {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for exe in running {
                        if ui::pill(ui, p, exe, self.rule_app.trim().eq_ignore_ascii_case(exe)) {
                            self.rule_app = exe.clone();
                        }
                    }
                });
            }

            ui.add_space(4.0);
            ui::caps(ui, "Profile", p.muted);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for profile in &self.profiles {
                    if ui::pill(ui, p, &profile.name, self.rule_profile.as_deref() == Some(profile.name.as_str())) {
                        self.rule_profile = Some(profile.name.clone());
                    }
                }
            });

            ui.add_space(4.0);
            // "cs2" means "cs2.exe".
            let mut app = self.rule_app.trim().to_lowercase();
            if !app.is_empty() && !app.contains('.') {
                app.push_str(".exe");
            }
            match (app.is_empty(), self.rule_profile.clone()) {
                (false, Some(profile)) => {
                    if ui::button(ui, p, "Add rule") {
                        shared.config.rules.retain(|r| !(r.device == device && r.app == app));
                        shared.config.rules.push(crate::config::Rule { device: device.to_owned(), app, profile });
                        shared.commit();
                        self.rule_app.clear();
                        self.rule_profile = None;
                    }
                }
                _ => ui::caption(ui, p, "Choose an app and a profile."),
            }
            ui.add_space(2.0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(dpi: u16) -> Settings {
        Settings {
            dpi: (dpi, dpi),
            stages: Vec::new(),
            active: None,
            poll: 500,
            power: None,
            light: None,
            buttons: Vec::new(),
        }
    }

    #[test]
    fn history_steps_back_and_forth() {
        let mut h = History::default();
        let (a, b, c) = (settings(800), settings(1600), settings(3200));
        h.settle(&a);
        assert!(!h.can_undo() && !h.can_revert(&a));

        // Two changes made here, each reaching the device.
        h.touch();
        h.settle(&b);
        h.touch();
        h.settle(&c);
        assert!(h.can_undo() && !h.can_redo() && h.can_revert(&c));

        assert_eq!(h.undo(&c), Some(b.clone()));
        h.settle(&b); // the device follows; that is not a new step
        assert_eq!(h.undo(&b), Some(a.clone()));
        h.settle(&a);
        assert!(!h.can_undo() && h.can_redo() && !h.can_revert(&a));
        assert_eq!(h.undo(&a), None);

        assert_eq!(h.redo(&a), Some(b.clone()));
        h.settle(&b);
        assert_eq!(h.redo(&b), Some(c.clone()));
        h.settle(&c);
        assert!(!h.can_redo());

        // A new change after stepping back drops what could have been redone.
        assert_eq!(h.undo(&c), Some(b.clone()));
        h.settle(&b);
        h.touch();
        h.settle(&settings(1000));
        assert!(!h.can_redo());
        assert_eq!(h.original(), Some(&a));
    }

    #[test]
    fn history_ignores_what_the_device_does_by_itself() {
        let mut h = History::default();
        h.settle(&settings(800));
        // The DPI button on the mouse: no change was made here.
        h.settle(&settings(1600));
        assert!(!h.can_undo());
        // A change made here that the device did not take is not a step either.
        h.touch();
        h.settle(&settings(1600));
        assert!(!h.can_undo());
        // Unplugging forgets everything.
        h.touch();
        h.settle(&settings(400));
        h.forget();
        assert!(!h.can_undo() && h.original().is_none());
    }

    #[test]
    fn history_is_bounded() {
        let mut h = History::default();
        for dpi in 0..200u16 {
            h.touch();
            h.settle(&settings(100 + dpi));
        }
        assert_eq!(h.past.len(), History::DEPTH);
    }
}
