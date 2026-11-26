//! Razer's 90-byte configuration protocol (as documented by the OpenRazer
//! project) and a background worker that keeps the UI in sync with a device.
//!
//! Everything is written with VARSTORE, i.e. into the device's own memory, so
//! settings survive reboots and this app does not need to keep running.

use std::mem::discriminant;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::devices::Model;
use crate::hid::Hid;

const VENDOR: u16 = 0x1532;
const REPORT: usize = 90;
const VARSTORE: u8 = 0x01;

pub const DPI_MIN: u16 = 100;

/// Horizontal and vertical sensitivity.
pub type Dpi = (u16, u16);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Fault {
    /// The dongle answered but the device did not (asleep, off, or on Bluetooth).
    Asleep,
    /// The device rejected this particular command.
    Unsupported,
    /// The USB device is gone.
    Lost,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Effect {
    Off,
    Static,
    Breathe,
    Spectrum,
    Wave,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Light {
    pub effect: Effect,
    pub color: [u8; 3],
    /// Percent.
    pub brightness: u8,
    /// Wave runs the other way round.
    pub reverse: bool,
}

/// What a button does. Stored in the device, so it works on any computer.
#[derive(Clone, PartialEq, Debug)]
pub enum Bind {
    /// A mouse function: 1 left, 2 right, 3 middle, 4 back, 5 forward,
    /// 9 scroll up, 10 scroll down.
    Mouse(u8),
    /// A key with HID modifier bits and HID usage.
    Key {
        mods: u8,
        key: u8,
    },
    /// A media key (HID consumer usage).
    Media(u16),
    /// A DPI function: 1 next stage, 2 previous, 6 cycle up, 7 cycle down.
    Dpi(u8),
    /// "Sniper": while held, the sensor runs at this DPI instead.
    Clutch(Dpi),
    /// Rapid fire: while held, a mouse button (1 left, 2 right, 3 middle) is
    /// pressed again and again, `interval` milliseconds apart.
    Turbo {
        button: u8,
        interval: u16,
    },
    /// One press sends two clicks of a mouse button.
    DoubleClick(u8),
    /// While held, the other buttons use their second layer.
    Shift,
    Disabled,
    /// Something this app does not model; kept exactly as found.
    Other(Vec<u8>),
}

impl Bind {
    /// The key that triggers macro `slot` (F13 for slot 1 ... F24 for 12).
    pub fn macro_slot(slot: u8) -> Bind {
        Bind::Key { mods: 0, key: 0x68 + slot - 1 }
    }

    /// The macro slot this bind triggers, if it is one of those keys.
    pub fn as_macro(&self) -> Option<u8> {
        match self {
            Bind::Key { mods: 0, key: key @ 0x68..=0x73 } => Some(key - 0x68 + 1),
            _ => None,
        }
    }

    fn encode(&self) -> Vec<u8> {
        match self {
            Bind::Mouse(f) => vec![0x01, 1, *f],
            Bind::Key { mods, key } => vec![0x02, 2, *mods, *key],
            Bind::Media(usage) => vec![0x0A, 2, (usage >> 8) as u8, *usage as u8],
            Bind::Dpi(f) => vec![0x06, 1, *f],
            Bind::Clutch((x, y)) => {
                let ([xh, xl], [yh, yl]) = (x.to_be_bytes(), y.to_be_bytes());
                vec![0x06, 5, 0x05, xh, xl, yh, yl]
            }
            Bind::Turbo { button, interval } => {
                let [hi, lo] = interval.to_be_bytes();
                vec![0x0E, 3, *button, hi, lo]
            }
            Bind::DoubleClick(button) => vec![0x0B, 1, *button],
            Bind::Shift => vec![0x0C, 1, 0x01],
            Bind::Disabled => vec![0x00, 0],
            Bind::Other(raw) => raw.clone(),
        }
    }

    /// From the device's `class, length, data...` form.
    fn decode(raw: &[u8]) -> Bind {
        let len = (raw[1] as usize).min(raw.len() - 2);
        match (raw[0], &raw[2..2 + len]) {
            (0x00, _) => Bind::Disabled,
            (0x01, [f]) => Bind::Mouse(*f),
            (0x02, [mods, key]) => Bind::Key { mods: *mods, key: *key },
            (0x0A, [hi, lo]) => Bind::Media(u16::from_be_bytes([*hi, *lo])),
            (0x06, [f]) => Bind::Dpi(*f),
            (0x06, [0x05, xh, xl, yh, yl]) => {
                Bind::Clutch((u16::from_be_bytes([*xh, *xl]), u16::from_be_bytes([*yh, *yl])))
            }
            (0x0E, [button, hi, lo]) => Bind::Turbo { button: *button, interval: u16::from_be_bytes([*hi, *lo]) },
            (0x0B, [button]) => Bind::DoubleClick(*button),
            (0x0C, [0x01]) => Bind::Shift,
            _ => Bind::Other(raw[..2 + len].to_vec()),
        }
    }
}

/// One remappable input and what it does on the normal and the shift layer.
#[derive(Clone, PartialEq, Debug)]
pub struct Button {
    pub id: u8,
    pub layers: [Bind; 2],
}

#[derive(Clone, PartialEq, Debug)]
pub struct Settings {
    pub dpi: Dpi,
    pub stages: Vec<Dpi>,
    /// Index of the stage the mouse is on, if the current DPI matches it.
    pub active: Option<usize>,
    /// Hz.
    pub poll: u16,
    /// Seconds of inactivity before the mouse sleeps.
    pub idle: u16,
    /// Percent at which the mouse starts warning about its battery.
    pub low_battery: u8,
    pub light: Option<Light>,
    pub buttons: Vec<Button>,
}

impl Settings {
    /// The writes that bring a device to exactly these settings.
    pub fn commands(&self) -> Vec<Cmd> {
        let mut cmds = vec![
            Cmd::Stages(self.stages.clone(), self.active.unwrap_or(0)),
            Cmd::Dpi(self.dpi),
            Cmd::Poll(self.poll),
            Cmd::Idle(self.idle),
            Cmd::LowBattery(self.low_battery),
        ];
        if let Some(l) = self.light {
            cmds.push(Cmd::Brightness(l.brightness));
            cmds.push(Cmd::Light(l.effect, l.color, l.reverse));
        }
        for button in &self.buttons {
            for (layer, bind) in button.layers.iter().enumerate() {
                cmds.push(Cmd::Bind(button.id, layer as u8, bind.clone()));
            }
        }
        cmds
    }

    /// The writes that turn a device known to be at `previous` into these
    /// settings: only what differs. Without a known starting point,
    /// everything is written.
    pub fn commands_from(&self, previous: Option<&Settings>) -> Vec<Cmd> {
        let all = self.commands();
        let Some(previous) = previous else { return all };
        let before = previous.commands();
        // Writing the stages also moves the DPI to the selected stage, so
        // the DPI has to be written again whenever the stages are.
        let stages_changed = all.iter().any(|c| matches!(c, Cmd::Stages(..)) && !before.contains(c));
        all.into_iter().filter(|c| !before.contains(c) || (stages_changed && matches!(c, Cmd::Dpi(_)))).collect()
    }
}

pub struct Mouse {
    hid: Hid,
    model: &'static Model,
}

impl Mouse {
    pub fn open(model: &'static Model) -> Option<Mouse> {
        let wanted = |pid| pid == model.wired_pid || pid == model.dongle_pid;
        let hid = Hid::find(VENDOR, REPORT as u16 + 1, wanted)?;
        Some(Mouse { hid, model })
    }

    pub fn wired(&self) -> bool {
        self.hid.product_id == self.model.wired_pid
    }

    /// Send one command and return the reply's 80 argument bytes.
    fn command(&self, class: u8, id: u8, size: u8, args: &[u8]) -> Result<[u8; 80], Fault> {
        // Byte 0 is the HID report id; the Razer packet follows.
        let mut out = [0u8; REPORT + 1];
        out[2] = self.model.transaction;
        out[6] = size;
        out[7] = class;
        out[8] = id;
        out[9..9 + args.len()].copy_from_slice(args);
        out[89] = out[3..89].iter().fold(0, |crc, b| crc ^ b);
        if !self.hid.set_feature(&out) {
            return Err(Fault::Lost);
        }
        let wait = Duration::from_millis(if self.wired() { 8 } else { 35 });
        for _ in 0..12 {
            std::thread::sleep(wait);
            let mut reply = [0u8; REPORT + 1];
            if !self.hid.get_feature(&mut reply) {
                return Err(Fault::Lost);
            }
            if reply[7] != class || reply[8] != id {
                continue; // stale reply to an earlier command
            }
            match reply[1] {
                0x02 => return Ok(reply[9..89].try_into().unwrap()),
                0x00 | 0x01 => continue, // not processed yet
                0x04 => return Err(Fault::Asleep),
                _ => return Err(Fault::Unsupported),
            }
        }
        Err(Fault::Asleep)
    }

    pub fn identity(&self) -> Result<(String, String), Fault> {
        let fw = self.command(0x00, 0x81, 0x02, &[])?;
        let serial = self.command(0x00, 0x82, 0x16, &[])?;
        let serial: String = serial[..22].iter().take_while(|b| b.is_ascii_graphic()).map(|&b| b as char).collect();
        Ok((format!("{}.{:02}", fw[0], fw[1]), serial))
    }

    /// Battery percent and whether it is charging.
    pub fn battery(&self) -> Result<(u8, bool), Fault> {
        let level = self.command(0x07, 0x80, 0x02, &[])?[1];
        let charging = self.command(0x07, 0x84, 0x02, &[])?[1] != 0;
        Ok((to_percent(level), charging))
    }

    /// Current DPI, stages, and the active stage.
    fn sensitivity(&self) -> Result<(Dpi, Vec<Dpi>, Option<usize>), Fault> {
        let pair = |b: &[u8]| (u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]]));
        let r = self.command(0x04, 0x85, 0x07, &[VARSTORE])?;
        let dpi = pair(&r[1..5]);
        let r = self.command(0x04, 0x86, 0x26, &[VARSTORE])?;
        let count = (r[2] as usize).min(self.model.max_stages);
        let mut stages = Vec::with_capacity(count);
        let mut active = None;
        for i in 0..count {
            let o = 3 + i * 7;
            let stage = pair(&r[o + 1..o + 5]);
            if r[o] == r[1] && stage == dpi {
                active = Some(i);
            }
            stages.push(stage);
        }
        Ok((dpi, stages, active))
    }

    fn light(&self, led: u8) -> Result<Light, Fault> {
        let brightness = self.command(0x0F, 0x84, 0x03, &[VARSTORE, led])?[2];
        let r = self.command(0x0F, 0x82, 0x0C, &[VARSTORE, led])?;
        let effect = match r[2] {
            0x00 => Effect::Off,
            0x01 => Effect::Static,
            0x02 => Effect::Breathe,
            0x04 => Effect::Wave,
            _ => Effect::Spectrum,
        };
        let color = match effect {
            Effect::Static | Effect::Breathe => [r[6], r[7], r[8]],
            _ => [0x44, 0xD6, 0x2C],
        };
        let reverse = effect == Effect::Wave && r[3] == 0x02;
        Ok(Light { effect, color, brightness: to_percent(brightness), reverse })
    }

    /// What one button does on one layer.
    fn bind(&self, button: u8, layer: u8) -> Result<Bind, Fault> {
        let r = self.command(0x02, 0x8C, 0x0A, &[0x01, button, layer])?;
        Ok(Bind::decode(&r[3..10]))
    }

    fn set_bind(&self, button: u8, layer: u8, bind: &Bind) -> Result<(), Fault> {
        let mut args = vec![0x01, button, layer];
        args.extend(bind.encode());
        args.truncate(10);
        self.command(0x02, 0x0C, 0x0A, &args).map(drop)
    }

    fn buttons(&self) -> Result<Vec<Button>, Fault> {
        let mut buttons = Vec::with_capacity(self.model.buttons.len());
        for spec in self.model.buttons {
            let layers = match (self.bind(spec.id, 0), self.bind(spec.id, 1)) {
                (Ok(normal), Ok(shift)) => [normal, shift],
                (Err(Fault::Unsupported), _) | (_, Err(Fault::Unsupported)) => continue,
                (Err(e), _) | (_, Err(e)) => return Err(e),
            };
            buttons.push(Button { id: spec.id, layers });
        }
        Ok(buttons)
    }

    /// Percent at which the device itself starts warning about its battery.
    pub fn low_battery(&self) -> Result<u8, Fault> {
        Ok(to_percent(self.command(0x07, 0x81, 0x01, &[])?[0]))
    }

    /// Read everything. Pass the button binds if they are already known,
    /// to skip re-reading them.
    pub fn settings(&self, known_buttons: Option<Vec<Button>>) -> Result<Settings, Fault> {
        let (dpi, stages, active) = self.sensitivity()?;
        let poll = match self.command(0x00, 0x85, 0x01, &[])?[0] {
            0x01 => 1000,
            0x08 => 125,
            _ => 500,
        };
        let r = self.command(0x07, 0x83, 0x02, &[])?;
        let idle = u16::from_be_bytes([r[0], r[1]]);
        let low_battery = self.low_battery()?;
        let light = match self.model.led.map(|led| self.light(led)) {
            Some(Ok(light)) => Some(light),
            Some(Err(Fault::Unsupported)) | None => None,
            Some(Err(e)) => return Err(e),
        };
        let buttons = match known_buttons {
            Some(buttons) => buttons,
            None => self.buttons()?,
        };
        Ok(Settings { dpi, stages, active, poll, idle, low_battery, light, buttons })
    }

    fn dpi_bytes(&self, (x, y): Dpi) -> [u8; 4] {
        let [xh, xl] = x.clamp(DPI_MIN, self.model.dpi_max).to_be_bytes();
        let [yh, yl] = y.clamp(DPI_MIN, self.model.dpi_max).to_be_bytes();
        [xh, xl, yh, yl]
    }

    fn set_dpi(&self, dpi: Dpi) -> Result<(), Fault> {
        let [xh, xl, yh, yl] = self.dpi_bytes(dpi);
        self.command(0x04, 0x05, 0x07, &[VARSTORE, xh, xl, yh, yl, 0, 0]).map(drop)
    }

    fn set_stages(&self, stages: &[Dpi], active: usize) -> Result<(), Fault> {
        let stages = &stages[..stages.len().min(self.model.max_stages)];
        if stages.is_empty() {
            return Ok(());
        }
        let active = active.min(stages.len() - 1);
        let mut args = vec![VARSTORE, active as u8 + 1, stages.len() as u8];
        for (i, dpi) in stages.iter().enumerate() {
            args.push(i as u8 + 1);
            args.extend(self.dpi_bytes(*dpi));
            args.extend([0, 0]);
        }
        self.command(0x04, 0x06, 0x26, &args)?;
        self.set_dpi(stages[active])
    }

    fn set_effect(&self, effect: Effect, [r, g, b]: [u8; 3], reverse: bool) -> Result<(), Fault> {
        let direction = if reverse { 0x02 } else { 0x01 };
        let send = |led: u8| match effect {
            Effect::Off => self.command(0x0F, 0x02, 0x06, &[VARSTORE, led, 0x00]),
            Effect::Static => self.command(0x0F, 0x02, 0x09, &[VARSTORE, led, 0x01, 0, 0, 1, r, g, b]),
            Effect::Breathe => self.command(0x0F, 0x02, 0x09, &[VARSTORE, led, 0x02, 1, 0, 1, r, g, b]),
            Effect::Spectrum => self.command(0x0F, 0x02, 0x06, &[VARSTORE, led, 0x03]),
            Effect::Wave => self.command(0x0F, 0x02, 0x06, &[VARSTORE, led, 0x04, direction, 0x28]),
        };
        // LED 0 means "all zones"; fall back to the zone's own id.
        match (send(0x00), self.model.led) {
            (Err(Fault::Unsupported), Some(led)) => send(led).map(drop),
            (other, _) => other.map(drop),
        }
    }

    pub fn apply(&self, cmd: &Cmd) -> Result<(), Fault> {
        match cmd {
            Cmd::Dpi(dpi) => self.set_dpi(*dpi),
            Cmd::Stages(stages, active) => self.set_stages(stages, *active),
            Cmd::Poll(hz) => {
                let code = match hz {
                    1000 => 0x01,
                    125 => 0x08,
                    _ => 0x02,
                };
                self.command(0x00, 0x05, 0x01, &[code]).map(drop)
            }
            Cmd::Idle(seconds) => {
                let [hi, lo] = seconds.clamp(&60, &900).to_be_bytes();
                self.command(0x07, 0x03, 0x02, &[hi, lo]).map(drop)
            }
            Cmd::LowBattery(percent) => self.command(0x07, 0x01, 0x01, &[from_percent(*percent)]).map(drop),
            Cmd::Brightness(percent) => match self.model.led {
                Some(led) => self.command(0x0F, 0x04, 0x03, &[VARSTORE, led, from_percent(*percent)]).map(drop),
                None => Ok(()),
            },
            Cmd::Light(effect, color, reverse) => self.set_effect(*effect, *color, *reverse),
            Cmd::Bind(button, layer, bind) => self.set_bind(*button, *layer, bind),
            Cmd::Reload => Ok(()),
        }
    }
}

fn to_percent(raw: u8) -> u8 {
    ((raw as u32 * 100 + 127) / 255) as u8
}

fn from_percent(percent: u8) -> u8 {
    ((percent.min(100) as u32 * 255 + 50) / 100) as u8
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
pub enum Cmd {
    Dpi(Dpi),
    /// Stage list and the index of the stage to switch to.
    Stages(Vec<Dpi>, usize),
    Poll(u16),
    Idle(u16),
    LowBattery(u8),
    Brightness(u8),
    /// Effect, colour, reversed wave.
    Light(Effect, [u8; 3], bool),
    /// Button id, layer (0 normal, 1 shift), function.
    Bind(u8, u8, Bind),
    /// Write nothing; read everything again (something else may have
    /// changed the device, such as the helper switching profiles).
    Reload,
}

impl Cmd {
    /// Commands with the same key replace each other when queued together.
    pub fn key(&self) -> (std::mem::Discriminant<Cmd>, u8, u8) {
        match self {
            Cmd::Bind(button, layer, _) => (discriminant(self), *button, *layer),
            _ => (discriminant(self), 0, 0),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Link {
    /// No dongle or cable.
    #[default]
    Missing,
    /// Dongle present, device not answering.
    Asleep,
    Online,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub link: Link,
    pub wired: bool,
    pub firmware: String,
    pub serial: String,
    pub battery: u8,
    pub charging: bool,
    /// Last settings read from the device.
    pub settings: Option<Settings>,
    /// Number of commands the worker has consumed so far.
    pub seq: u64,
}

pub fn spawn(model: &'static Model, wake_ui: impl Fn() + Send + 'static) -> (Sender<Cmd>, Arc<Mutex<Snapshot>>) {
    let (tx, rx) = channel();
    let shared = Arc::new(Mutex::new(Snapshot::default()));
    let out = shared.clone();
    std::thread::spawn(move || run(model, rx, out, wake_ui));
    (tx, shared)
}

fn run(model: &'static Model, rx: Receiver<Cmd>, shared: Arc<Mutex<Snapshot>>, wake_ui: impl Fn()) {
    let mut mouse: Option<Mouse> = None;
    let mut snap = Snapshot::default();
    let mut identified = false;
    loop {
        let wait = Duration::from_secs(if snap.link == Link::Online { 3 } else { 1 });
        let mut cmds = Vec::new();
        match rx.recv_timeout(wait) {
            Ok(cmd) => cmds.push(cmd),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        cmds.extend(rx.try_iter());
        snap.seq += cmds.len() as u64;

        if mouse.is_none() {
            mouse = Mouse::open(model);
            identified = false;
        }
        let result = match &mouse {
            Some(m) => step(m, &mut snap, &mut identified, coalesce(cmds)),
            None => Err(Fault::Lost),
        };
        snap.link = match result {
            Ok(()) | Err(Fault::Unsupported) => Link::Online,
            Err(Fault::Asleep) => Link::Asleep,
            Err(Fault::Lost) => {
                mouse = None;
                snap.settings = None;
                Link::Missing
            }
        };
        *shared.lock().unwrap() = snap.clone();
        wake_ui();
    }
}

fn step(m: &Mouse, snap: &mut Snapshot, identified: &mut bool, cmds: Vec<Cmd>) -> Result<(), Fault> {
    snap.wired = m.wired();
    if !*identified {
        (snap.firmware, snap.serial) = m.identity()?;
        *identified = true;
    }
    let wrote = !cmds.is_empty();
    for cmd in &cmds {
        match m.apply(cmd) {
            Ok(()) | Err(Fault::Unsupported) => {}
            Err(e) => return Err(e),
        }
    }
    (snap.battery, snap.charging) = m.battery()?;
    match &mut snap.settings {
        // Routine tick: only what the buttons on the mouse itself can change.
        Some(s) if !wrote => (s.dpi, s.stages, s.active) = m.sensitivity()?,
        previous => {
            let rebound = cmds.iter().any(|c| matches!(c, Cmd::Bind(..) | Cmd::Reload));
            let known = previous.as_ref().filter(|_| !rebound).map(|s| s.buttons.clone());
            snap.settings = Some(m.settings(known)?);
        }
    }
    Ok(())
}

/// Keep only the newest command of each kind, preserving order.
fn coalesce(cmds: Vec<Cmd>) -> Vec<Cmd> {
    let mut out: Vec<Cmd> = Vec::new();
    for cmd in cmds {
        out.retain(|c| c.key() != cmd.key());
        out.push(cmd);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Settings {
        Settings {
            dpi: (1600, 1600),
            stages: vec![(800, 800), (1600, 1600)],
            active: Some(1),
            poll: 500,
            idle: 300,
            low_battery: 15,
            light: Some(Light { effect: Effect::Static, color: [1, 2, 3], brightness: 40, reverse: false }),
            buttons: vec![
                Button { id: 4, layers: [Bind::Mouse(4), Bind::Mouse(4)] },
                Button { id: 5, layers: [Bind::Mouse(5), Bind::Mouse(5)] },
            ],
        }
    }

    #[test]
    fn switching_writes_only_what_differs() {
        let a = sample();
        assert!(a.commands_from(Some(&a)).is_empty());
        assert_eq!(a.commands_from(None), a.commands());

        let mut b = a.clone();
        b.poll = 1000;
        b.buttons[1].layers[0] = Bind::Key { mods: 0, key: 4 };
        assert_eq!(b.commands_from(Some(&a)), vec![Cmd::Poll(1000), Cmd::Bind(5, 0, Bind::Key { mods: 0, key: 4 })]);

        // New stages drag the DPI write along, even if the DPI value is unchanged.
        let mut c = a.clone();
        c.stages[0] = (400, 400);
        assert_eq!(
            c.commands_from(Some(&a)),
            vec![Cmd::Stages(vec![(400, 400), (1600, 1600)], 1), Cmd::Dpi((1600, 1600))]
        );
    }
}

/// Puts a device back on the settings it was found with when a hardware
/// test ends - including when the test fails halfway.
#[cfg(test)]
pub struct RestoreOnDrop<'a> {
    pub mouse: &'a Mouse,
    pub settings: Settings,
}

#[cfg(test)]
impl Drop for RestoreOnDrop<'_> {
    fn drop(&mut self) {
        for cmd in self.settings.commands() {
            let _ = self.mouse.apply(&cmd);
        }
    }
}

/// Talks to a real mouse: `cargo test -- --ignored --nocapture`.
/// It waits for the mouse to wake, and puts back every value it changes.
#[cfg(test)]
mod hardware {
    use super::*;
    use crate::devices::MODELS;

    #[test]
    #[ignore = "needs a Pro Click V2"]
    fn settings_round_trip() {
        let m = Mouse::open(&MODELS[0]).expect("no dongle or cable found");
        // The mouse sleeps quickly; wait up to ten minutes for someone to move it.
        let started = std::time::Instant::now();
        let before = loop {
            match m.settings(None) {
                Ok(s) => break s,
                Err(Fault::Asleep) if started.elapsed().as_secs() < 600 => {
                    std::thread::sleep(Duration::from_millis(400));
                }
                Err(e) => panic!("mouse did not answer: {e:?}"),
            }
        };
        println!("identity {:?}\nbattery {:?}\nbefore {before:?}", m.identity(), m.battery());
        let _restore = RestoreOnDrop { mouse: &m, settings: before.clone() };
        let restore = |m: &Mouse| {
            for cmd in before.commands() {
                m.apply(&cmd).unwrap_or_else(|e| panic!("{cmd:?} failed: {e:?}"));
            }
        };

        // Writing back what is already there must not change anything.
        restore(&m);
        assert_eq!(m.settings(None).unwrap(), before, "rewriting current values changed them");

        // Real changes, each read back.
        m.apply(&Cmd::Dpi((1650, 1650))).unwrap();
        assert_eq!(m.settings(None).unwrap().dpi, (1650, 1650));
        m.apply(&Cmd::Dpi((1700, 900))).unwrap();
        assert_eq!(m.settings(None).unwrap().dpi, (1700, 900), "separate X/Y");

        let mut stages = before.stages.clone();
        stages[0] = (450, 300);
        m.apply(&Cmd::Stages(stages.clone(), 0)).unwrap();
        let s = m.settings(None).unwrap();
        assert_eq!((s.stages, s.active, s.dpi), (stages, Some(0), (450, 300)));

        let poll = if before.poll == 1000 { 500 } else { 1000 };
        let idle = if before.idle == 300 { 360 } else { 300 };
        let low = if before.low_battery == 20 { 25 } else { 20 };
        m.apply(&Cmd::Poll(poll)).unwrap();
        m.apply(&Cmd::Idle(idle)).unwrap();
        m.apply(&Cmd::LowBattery(low)).unwrap();
        let s = m.settings(None).unwrap();
        assert_eq!((s.poll, s.idle, s.low_battery), (poll, idle, low));

        if before.light.is_some() {
            m.apply(&Cmd::Light(Effect::Static, [255, 0, 64], false)).unwrap();
            m.apply(&Cmd::Brightness(50)).unwrap();
            let l = m.settings(None).unwrap().light.unwrap();
            assert_eq!((l.effect, l.color, l.brightness), (Effect::Static, [255, 0, 64], 50));
            for effect in [Effect::Off, Effect::Breathe, Effect::Spectrum] {
                m.apply(&Cmd::Light(effect, [0, 128, 255], false)).unwrap();
                assert_eq!(m.settings(None).unwrap().light.unwrap().effect, effect);
            }
            for reverse in [true, false] {
                m.apply(&Cmd::Light(Effect::Wave, [0, 0, 0], reverse)).unwrap();
                let l = m.settings(None).unwrap().light.unwrap();
                assert_eq!((l.effect, l.reverse), (Effect::Wave, reverse), "wave direction");
            }
        }

        // Button binds: every kind, on both layers of the forward button.
        if let Some(forward) = before.buttons.iter().find(|b| b.id == 0x05) {
            let kinds = [
                Bind::Key { mods: 0x03, key: 0x06 },
                Bind::Media(0x00E9),
                Bind::Dpi(6),
                Bind::Mouse(3),
                Bind::Shift,
                Bind::Disabled,
                Bind::macro_slot(12),
                Bind::Clutch((400, 400)),
                Bind::Turbo { button: 1, interval: 100 },
                Bind::DoubleClick(1),
                Bind::Clutch((1250, 600)),
            ];
            for (i, bind) in kinds.iter().enumerate() {
                let layer = (i % 2) as u8;
                m.apply(&Cmd::Bind(0x05, layer, bind.clone())).unwrap();
                assert_eq!(&m.bind(0x05, layer).unwrap(), bind, "bind on layer {layer}");
                m.apply(&Cmd::Bind(0x05, layer, forward.layers[layer as usize].clone())).unwrap();
            }
            assert_eq!(Bind::macro_slot(12).as_macro(), Some(12));
        }

        // Switching profiles writes only the difference between two sets,
        // starting from a device that is known to be on the first.
        restore(&m);
        assert_eq!(m.settings(None).unwrap(), before, "not back on the original settings");
        let mut other = before.clone();
        other.dpi = (1250, 1250);
        other.active = None;
        other.poll = if before.poll == 125 { 500 } else { 125 };
        let step = other.commands_from(Some(&before));
        // DPI and polling rate, plus the stages because none is selected now.
        assert!(step.len() <= 3, "expected three writes at most, got {step:?}");
        for cmd in &step {
            m.apply(cmd).unwrap();
        }
        assert_eq!(m.settings(None).unwrap(), other, "partial switch");
        for cmd in before.commands_from(Some(&other)) {
            m.apply(&cmd).unwrap();
        }
        assert_eq!(m.settings(None).unwrap(), before, "partial switch back");

        restore(&m);
        assert_eq!(m.settings(None).unwrap(), before, "original settings were not restored");
        println!("restored {:?}", m.settings(None).unwrap());
    }
}
