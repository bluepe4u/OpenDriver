//! Razer's 90-byte configuration protocol (as documented by the OpenRazer
//! project) and the background worker that keeps the UI in sync with the
//! connected devices.
//!
//! Everything is written with VARSTORE, i.e. into the device's own memory, so
//! settings survive reboots and this app does not need to keep running.

use std::mem::discriminant;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::devices::Model;
use crate::hid::{Hid, Port};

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

/// Battery-related settings of a wireless device.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Power {
    /// Seconds of inactivity before the device sleeps.
    pub idle: u16,
    /// Percent at which the device starts warning about its battery.
    pub low_battery: u8,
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
    /// Empty when the device has no DPI stages.
    pub stages: Vec<Dpi>,
    /// Index of the stage the mouse is on, if the current DPI matches it.
    pub active: Option<usize>,
    /// Hz.
    pub poll: u16,
    /// `None` for devices without a battery.
    pub power: Option<Power>,
    /// `None` for devices without lighting this app can drive.
    pub light: Option<Light>,
    /// Empty where binds are not enabled.
    pub buttons: Vec<Button>,
}

impl Settings {
    /// The writes that bring a device to exactly these settings.
    pub fn commands(&self) -> Vec<Cmd> {
        let mut cmds = Vec::new();
        if !self.stages.is_empty() {
            cmds.push(Cmd::Stages(self.stages.clone(), self.active.unwrap_or(0)));
        }
        cmds.push(Cmd::Dpi(self.dpi));
        cmds.push(Cmd::Poll(self.poll));
        if let Some(power) = self.power {
            cmds.push(Cmd::Idle(power.idle));
            cmds.push(Cmd::LowBattery(power.low_battery));
        }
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

/// What one particular device supports. It is asked of the device when it
/// connects, so the same code drives models that differ in these.
#[derive(Clone, PartialEq, Debug)]
pub struct Caps {
    /// The protocol variant (transaction id) this device answers to.
    pub transaction: u8,
    pub battery: bool,
    /// Sleep timer and low-battery level.
    pub power: bool,
    pub stages: bool,
    /// Lighting zones that answered.
    pub zones: Vec<u8>,
}

/// Protocol variants, newest first.
const TRANSACTIONS: [u8; 3] = [0x1F, 0x3F, 0xFF];
/// Lighting zone ids worth asking about: underglow, logo, wheel, backlight, "all".
const ZONES: [u8; 5] = [0x0A, 0x04, 0x01, 0x05, 0x00];

pub struct Mouse {
    port: Box<dyn Port>,
    model: &'static Model,
    caps: Caps,
    firmware: String,
    serial: String,
}

/// `Ok(false)` when the device says it does not know a command.
fn supported<T>(result: Result<T, Fault>) -> Result<bool, Fault> {
    match result {
        Ok(_) => Ok(true),
        Err(Fault::Unsupported) => Ok(false),
        Err(e) => Err(e),
    }
}

impl Mouse {
    /// Wrap an open port. `identify` must succeed before anything else is asked.
    pub fn new(port: Box<dyn Port>, model: &'static Model) -> Mouse {
        let caps =
            Caps { transaction: TRANSACTIONS[0], battery: false, power: false, stages: false, zones: Vec::new() };
        Mouse { port, model, caps, firmware: String::new(), serial: String::new() }
    }

    /// Find this model among the connected devices (one pass over the system).
    pub fn connect(model: &'static Model) -> Option<Mouse> {
        let port = Hid::scan(VENDOR, REPORT as u16 + 1).into_iter().find(|hid| model.has(hid.product_id))?;
        Some(Mouse::new(Box::new(port), model))
    }

    pub fn wired(&self) -> bool {
        self.model.wired_pid == Some(self.port.product_id())
    }

    pub fn caps(&self) -> &Caps {
        &self.caps
    }

    pub fn firmware(&self) -> &str {
        &self.firmware
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// Send one command and return the reply's 80 argument bytes.
    fn command(&self, class: u8, id: u8, size: u8, args: &[u8]) -> Result<[u8; 80], Fault> {
        // Byte 0 is the HID report id; the Razer packet follows.
        let mut out = [0u8; REPORT + 1];
        out[2] = self.caps.transaction;
        out[6] = size;
        out[7] = class;
        out[8] = id;
        out[9..9 + args.len()].copy_from_slice(args);
        out[89] = out[3..89].iter().fold(0, |crc, b| crc ^ b);
        if !self.port.set_feature(&out) {
            return Err(Fault::Lost);
        }
        let wait = Duration::from_millis(if self.wired() { 8 } else { 35 });
        for _ in 0..12 {
            if !self.port.instant() {
                std::thread::sleep(wait);
            }
            let mut reply = [0u8; REPORT + 1];
            if !self.port.get_feature(&mut reply) {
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

    /// Work out which protocol variant the device speaks and what it
    /// supports. Needs the device awake; only reads.
    pub fn identify(&mut self) -> Result<(), Fault> {
        let mut firmware = None;
        for transaction in TRANSACTIONS {
            self.caps.transaction = transaction;
            match self.command(0x00, 0x81, 0x02, &[]) {
                Ok(reply) => {
                    firmware = Some(reply);
                    break;
                }
                Err(Fault::Lost) => return Err(Fault::Lost),
                Err(_) => {}
            }
        }
        let firmware = firmware.ok_or(Fault::Asleep)?;
        self.firmware = format!("{}.{:02}", firmware[0], firmware[1]);
        self.serial = match self.command(0x00, 0x82, 0x16, &[]) {
            Ok(reply) => reply[..22].iter().take_while(|b| b.is_ascii_graphic()).map(|&b| b as char).collect(),
            Err(Fault::Unsupported) => String::new(),
            Err(e) => return Err(e),
        };

        self.caps.battery = supported(self.command(0x07, 0x80, 0x02, &[]))?;
        self.caps.power = self.caps.battery
            && supported(self.command(0x07, 0x83, 0x02, &[]))?
            && supported(self.command(0x07, 0x81, 0x01, &[]))?;
        self.caps.stages = supported(self.command(0x04, 0x86, 0x26, &[VARSTORE]))?;
        self.caps.zones.clear();
        for zone in ZONES {
            if supported(self.command(0x0F, 0x84, 0x03, &[VARSTORE, zone]))? {
                self.caps.zones.push(zone);
            }
        }
        Ok(())
    }

    /// Battery percent and whether it is charging; `None` without a battery.
    pub fn battery(&self) -> Result<Option<(u8, bool)>, Fault> {
        if !self.caps.battery {
            return Ok(None);
        }
        let level = self.command(0x07, 0x80, 0x02, &[])?[1];
        let charging = match self.command(0x07, 0x84, 0x02, &[]) {
            Ok(reply) => reply[1] != 0,
            Err(Fault::Unsupported) => false,
            Err(e) => return Err(e),
        };
        Ok(Some((to_percent(level), charging)))
    }

    fn power(&self) -> Result<Option<Power>, Fault> {
        if !self.caps.power {
            return Ok(None);
        }
        let r = self.command(0x07, 0x83, 0x02, &[])?;
        let idle = u16::from_be_bytes([r[0], r[1]]);
        let low_battery = to_percent(self.command(0x07, 0x81, 0x01, &[])?[0]);
        Ok(Some(Power { idle, low_battery }))
    }

    /// Percent at which the device itself starts warning about its battery.
    pub fn low_battery(&self) -> Result<Option<u8>, Fault> {
        Ok(self.power()?.map(|p| p.low_battery))
    }

    /// Current DPI, stages, and the active stage.
    fn sensitivity(&self) -> Result<(Dpi, Vec<Dpi>, Option<usize>), Fault> {
        let pair = |b: &[u8]| (u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]]));
        let r = self.command(0x04, 0x85, 0x07, &[VARSTORE])?;
        let dpi = pair(&r[1..5]);
        if !self.caps.stages {
            return Ok((dpi, Vec::new(), None));
        }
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

    fn light(&self) -> Result<Option<Light>, Fault> {
        let Some(&zone) = self.caps.zones.first() else { return Ok(None) };
        let brightness = self.command(0x0F, 0x84, 0x03, &[VARSTORE, zone])?[2];
        let r = match self.command(0x0F, 0x82, 0x0C, &[VARSTORE, zone]) {
            Ok(r) => r,
            // A zone with brightness only: nothing this app can show as an effect.
            Err(Fault::Unsupported) => return Ok(None),
            Err(e) => return Err(e),
        };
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
        Ok(Some(Light { effect, color, brightness: to_percent(brightness), reverse }))
    }

    /// What one button does on one layer.
    fn bind(&self, button: u8, layer: u8) -> Result<Bind, Fault> {
        let r = self.command(0x02, 0x8C, 0x0A, &[0x01, button, layer])?;
        Ok(Bind::decode(&r[3..10]))
    }

    fn set_bind(&self, button: u8, layer: u8, bind: &Bind) -> Result<(), Fault> {
        // Binds are only enabled for the inputs a model lists.
        if !self.model.buttons.iter().any(|spec| spec.id == button) {
            return Ok(());
        }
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

    /// Read everything. Pass the button binds if they are already known,
    /// to skip re-reading them.
    pub fn settings(&self, known_buttons: Option<Vec<Button>>) -> Result<Settings, Fault> {
        let (dpi, stages, active) = self.sensitivity()?;
        let poll = match self.command(0x00, 0x85, 0x01, &[])?[0] {
            0x01 => 1000,
            0x08 => 125,
            _ => 500,
        };
        let power = self.power()?;
        let light = self.light()?;
        let buttons = match known_buttons {
            Some(buttons) => buttons,
            None => self.buttons()?,
        };
        Ok(Settings { dpi, stages, active, poll, power, light, buttons })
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
        if stages.is_empty() || !self.caps.stages {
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
        if self.caps.zones.is_empty() {
            return Ok(());
        }
        let direction = if reverse { 0x02 } else { 0x01 };
        let send = |led: u8| match effect {
            Effect::Off => self.command(0x0F, 0x02, 0x06, &[VARSTORE, led, 0x00]),
            Effect::Static => self.command(0x0F, 0x02, 0x09, &[VARSTORE, led, 0x01, 0, 0, 1, r, g, b]),
            Effect::Breathe => self.command(0x0F, 0x02, 0x09, &[VARSTORE, led, 0x02, 1, 0, 1, r, g, b]),
            Effect::Spectrum => self.command(0x0F, 0x02, 0x06, &[VARSTORE, led, 0x03]),
            Effect::Wave => self.command(0x0F, 0x02, 0x06, &[VARSTORE, led, 0x04, direction, 0x28]),
        };
        // LED 0 means "all zones"; devices that do not take it get each zone in turn.
        match send(0x00) {
            Err(Fault::Unsupported) => {
                for &zone in &self.caps.zones {
                    match send(zone) {
                        Ok(_) | Err(Fault::Unsupported) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(())
            }
            other => other.map(drop),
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
            Cmd::Idle(_) | Cmd::LowBattery(_) if !self.caps.power => Ok(()),
            Cmd::Idle(seconds) => {
                let [hi, lo] = seconds.clamp(&60, &900).to_be_bytes();
                self.command(0x07, 0x03, 0x02, &[hi, lo]).map(drop)
            }
            Cmd::LowBattery(percent) => self.command(0x07, 0x01, 0x01, &[from_percent(*percent)]).map(drop),
            Cmd::Brightness(percent) => {
                for &zone in &self.caps.zones {
                    self.command(0x0F, 0x04, 0x03, &[VARSTORE, zone, from_percent(*percent)])?;
                }
                Ok(())
            }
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

#[derive(Clone, PartialEq, Default)]
pub struct Snapshot {
    pub link: Link,
    pub wired: bool,
    pub firmware: String,
    pub serial: String,
    /// Percent and whether it is charging; `None` without a battery.
    pub battery: Option<(u8, bool)>,
    /// Last settings read from the device.
    pub settings: Option<Settings>,
    /// Number of commands the worker has consumed so far.
    pub seq: u64,
}

/// The UI's handle on the worker: one command queue and one shared state for
/// every model in the catalogue.
#[derive(Clone)]
pub struct Hub {
    tx: Sender<(usize, Cmd)>,
    shared: Arc<Mutex<Vec<Snapshot>>>,
}

impl Hub {
    /// Queue a command for the device at `index` in the catalogue.
    pub fn send(&self, index: usize, cmd: Cmd) {
        let _ = self.tx.send((index, cmd));
    }

    pub fn snapshot(&self, index: usize) -> Snapshot {
        self.shared.lock().unwrap().get(index).cloned().unwrap_or_default()
    }
}

/// How often the system is searched for devices that are not connected, how
/// often a connected device is read, and how often a sleeping one is retried.
const SCAN_EVERY: Duration = Duration::from_secs(2);
const REFRESH_EVERY: Duration = Duration::from_secs(3);
const RETRY_EVERY: Duration = Duration::from_secs(1);

/// Start the one worker thread that serves every model. `wake_ui` is called
/// only when something the UI shows has changed.
pub fn spawn(models: &'static [Model], wake_ui: impl Fn() + Send + 'static) -> Hub {
    let (tx, rx) = channel();
    let shared = Arc::new(Mutex::new(vec![Snapshot::default(); models.len()]));
    let out = shared.clone();
    std::thread::spawn(move || run(models, rx, out, wake_ui));
    Hub { tx, shared }
}

struct Slot {
    model: &'static Model,
    mouse: Option<Mouse>,
    identified: bool,
    snap: Snapshot,
    /// When this device is next read without being asked.
    due: Instant,
}

fn run(models: &'static [Model], rx: Receiver<(usize, Cmd)>, shared: Arc<Mutex<Vec<Snapshot>>>, wake_ui: impl Fn()) {
    let start = Instant::now();
    let mut slots: Vec<Slot> = models
        .iter()
        .map(|model| Slot { model, mouse: None, identified: false, snap: Snapshot::default(), due: start })
        .collect();
    let mut next_scan = start;
    loop {
        // Sleep until a command arrives or the next thing falls due.
        let now = Instant::now();
        let mut wake_at = slots.iter().filter(|s| s.mouse.is_some()).map(|s| s.due).min();
        if slots.iter().any(|s| s.mouse.is_none()) {
            wake_at = Some(wake_at.map_or(next_scan, |at| at.min(next_scan)));
        }
        let wait = wake_at.map_or(REFRESH_EVERY, |at| at.saturating_duration_since(now));
        let mut pending: Vec<Vec<Cmd>> = vec![Vec::new(); slots.len()];
        let mut take = |(index, cmd): (usize, Cmd)| {
            if let Some(queue) = pending.get_mut(index) {
                queue.push(cmd);
            }
        };
        match rx.recv_timeout(wait) {
            Ok(message) => take(message),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        rx.try_iter().for_each(&mut take);

        // One pass over the system finds every missing model at once.
        let now = Instant::now();
        if now >= next_scan && slots.iter().any(|s| s.mouse.is_none()) {
            let mut found = Hid::scan(VENDOR, REPORT as u16 + 1);
            for slot in slots.iter_mut().filter(|s| s.mouse.is_none()) {
                if let Some(at) = found.iter().position(|hid| slot.model.has(hid.product_id)) {
                    slot.mouse = Some(Mouse::new(Box::new(found.swap_remove(at)), slot.model));
                    slot.identified = false;
                    slot.due = now;
                }
            }
            next_scan = now + SCAN_EVERY;
        }

        let mut changed = false;
        for (slot, cmds) in slots.iter_mut().zip(pending) {
            let before = slot.snap.clone();
            slot.snap.seq += cmds.len() as u64;
            match &mut slot.mouse {
                Some(mouse) if !cmds.is_empty() || now >= slot.due => {
                    let result = step(mouse, &mut slot.snap, &mut slot.identified, coalesce(cmds));
                    slot.snap.link = match result {
                        Ok(()) | Err(Fault::Unsupported) => Link::Online,
                        Err(Fault::Asleep) => Link::Asleep,
                        Err(Fault::Lost) => Link::Missing,
                    };
                    let again = if slot.snap.link == Link::Online { REFRESH_EVERY } else { RETRY_EVERY };
                    slot.due = Instant::now() + again;
                    if slot.snap.link == Link::Missing {
                        slot.mouse = None;
                        slot.snap.settings = None;
                        slot.snap.battery = None;
                        next_scan = Instant::now() + RETRY_EVERY;
                    }
                }
                Some(_) => {}
                None => slot.snap.link = Link::Missing,
            }
            changed |= slot.snap != before;
        }
        if changed {
            *shared.lock().unwrap() = slots.iter().map(|s| s.snap.clone()).collect();
            wake_ui();
        }
    }
}

/// One round with a device: identify it if needed, write what was asked,
/// read what may have changed.
fn step(m: &mut Mouse, snap: &mut Snapshot, identified: &mut bool, cmds: Vec<Cmd>) -> Result<(), Fault> {
    snap.wired = m.wired();
    if !*identified {
        m.identify()?;
        snap.firmware = m.firmware().to_owned();
        snap.serial = m.serial().to_owned();
        *identified = true;
    }
    let wrote = !cmds.is_empty();
    for cmd in &cmds {
        match m.apply(cmd) {
            Ok(()) | Err(Fault::Unsupported) => {}
            Err(e) => return Err(e),
        }
    }
    snap.battery = m.battery()?;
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

// ---------------------------------------------------------------------------
// A simulated device, for testing without hardware
// ---------------------------------------------------------------------------

/// A mouse that exists only in memory and answers the protocol the way the
/// real one was observed to. It checks every packet's checksum and protocol
/// variant, so the code under test has to get those right.
#[cfg(test)]
pub mod sim {
    use super::*;
    use std::collections::HashMap;

    pub struct State {
        pub product_id: u16,
        pub transaction: u8,
        pub asleep: bool,
        pub unplugged: bool,
        pub wireless: bool,
        pub has_power: bool,
        pub has_stages: bool,
        pub zones: Vec<u8>,
        /// Button ids that can be rebound.
        pub buttons: Vec<u8>,
        pub dpi: Dpi,
        pub stages: Vec<Dpi>,
        /// Stage ids are 1-based on the wire.
        pub active_id: u8,
        pub poll_code: u8,
        pub idle: u16,
        pub low_battery: u8,
        pub battery: u8,
        pub charging: bool,
        pub brightness: u8,
        /// Effect bytes as last written: effect id onwards.
        pub effect: Vec<u8>,
        pub binds: HashMap<(u8, u8), Vec<u8>>,
        /// Commands that changed something.
        pub writes: usize,
        reply: [u8; REPORT + 1],
    }

    /// A handle that can be cloned: one goes to the code under test as its
    /// port, the test keeps another to look inside and to pull the plug.
    #[derive(Clone)]
    pub struct SimMouse(pub Arc<Mutex<State>>);

    impl SimMouse {
        /// A wireless mouse like the Pro Click V2 on its dongle.
        pub fn wireless(product_id: u16) -> SimMouse {
            let buttons = vec![0x01, 0x02, 0x03, 0x04, 0x05, 0x09, 0x0A, 0x34, 0x35];
            let binds = buttons
                .iter()
                .flat_map(|&b| {
                    let function = if b == 0x34 {
                        0x0A
                    } else if b == 0x35 {
                        0x09
                    } else {
                        b
                    };
                    [((b, 0), vec![0x01, 1, function]), ((b, 1), vec![0x01, 1, function])]
                })
                .collect();
            SimMouse(Arc::new(Mutex::new(State {
                product_id,
                transaction: 0x1F,
                asleep: false,
                unplugged: false,
                wireless: true,
                has_power: true,
                has_stages: true,
                zones: vec![0x0A],
                buttons,
                dpi: (1600, 1600),
                stages: vec![(400, 400), (800, 800), (1600, 1600), (3200, 3200), (6400, 6400)],
                active_id: 3,
                poll_code: 0x02,
                idle: 900,
                low_battery: 0x4D,
                battery: 0xFF,
                charging: false,
                brightness: 0x54,
                effect: vec![0x03],
                binds,
                writes: 0,
                reply: [0; REPORT + 1],
            })))
        }

        /// An older wired mouse: another protocol variant, no battery, no
        /// stages, no lighting this app can drive, no binds.
        pub fn wired_basic(product_id: u16) -> SimMouse {
            let sim = SimMouse::wireless(product_id);
            {
                let mut s = sim.0.lock().unwrap();
                s.transaction = 0x3F;
                s.wireless = false;
                s.has_power = false;
                s.has_stages = false;
                s.zones.clear();
                s.buttons.clear();
                s.binds.clear();
                s.dpi = (800, 800);
            }
            sim
        }

        pub fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.0.lock().unwrap()
        }
    }

    impl State {
        /// Answer one packet: `Some(reply arguments)` on success, `None` for
        /// a command this device does not have.
        fn answer(&mut self, class: u8, id: u8, a: &[u8]) -> Option<Vec<u8>> {
            let dpi = |d: Dpi| [d.0.to_be_bytes(), d.1.to_be_bytes()].concat();
            let pair = |b: &[u8]| (u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]]));
            let known_zone = |zones: &[u8], zone: u8| zones.contains(&zone);
            match (class, id) {
                (0x00, 0x81) => Some(vec![1, 0]),
                (0x00, 0x82) => Some(b"SIM0000000000001".to_vec()),
                (0x00, 0x85) => Some(vec![self.poll_code]),
                (0x00, 0x05) => {
                    self.poll_code = a[0];
                    self.writes += 1;
                    Some(a[..1].to_vec())
                }
                (0x04, 0x85) => Some([vec![a[0]], dpi(self.dpi), vec![0, 0]].concat()),
                (0x04, 0x05) => {
                    self.dpi = pair(&a[1..5]);
                    self.writes += 1;
                    Some(a[..7].to_vec())
                }
                (0x04, 0x86) if self.has_stages => {
                    let mut out = vec![a[0], self.active_id, self.stages.len() as u8];
                    for (i, stage) in self.stages.iter().enumerate() {
                        out.push(i as u8 + 1);
                        out.extend(dpi(*stage));
                        out.extend([0, 0]);
                    }
                    Some(out)
                }
                (0x04, 0x06) if self.has_stages => {
                    self.active_id = a[1];
                    self.stages = (0..a[2] as usize).map(|i| pair(&a[4 + i * 7..8 + i * 7])).collect();
                    self.writes += 1;
                    Some(a[..3].to_vec())
                }
                (0x07, 0x80) if self.wireless => Some(vec![0, self.battery]),
                (0x07, 0x84) if self.wireless => Some(vec![0, self.charging as u8]),
                (0x07, 0x83) if self.has_power => Some(self.idle.to_be_bytes().to_vec()),
                (0x07, 0x03) if self.has_power => {
                    self.idle = u16::from_be_bytes([a[0], a[1]]);
                    self.writes += 1;
                    Some(a[..2].to_vec())
                }
                (0x07, 0x81) if self.has_power => Some(vec![self.low_battery]),
                (0x07, 0x01) if self.has_power => {
                    self.low_battery = a[0];
                    self.writes += 1;
                    Some(a[..1].to_vec())
                }
                (0x0F, 0x84) if known_zone(&self.zones, a[1]) => Some(vec![a[0], a[1], self.brightness]),
                (0x0F, 0x04) if known_zone(&self.zones, a[1]) => {
                    self.brightness = a[2];
                    self.writes += 1;
                    Some(a[..3].to_vec())
                }
                (0x0F, 0x82) if known_zone(&self.zones, a[1]) => Some([vec![0, a[1]], self.effect.clone()].concat()),
                // Like the real mouse, effects are taken for "all zones" (0) too.
                (0x0F, 0x02) if !self.zones.is_empty() && (a[1] == 0 || known_zone(&self.zones, a[1])) => {
                    self.effect = a[2..9].to_vec();
                    self.writes += 1;
                    Some(a[..3].to_vec())
                }
                (0x02, 0x8C) if self.buttons.contains(&a[1]) => {
                    let bind = self.binds.get(&(a[1], a[2].min(1)))?.clone();
                    Some([vec![a[0], a[1], a[2]], bind].concat())
                }
                (0x02, 0x0C) if self.buttons.contains(&a[1]) => {
                    let len = a[4] as usize;
                    self.binds.insert((a[1], a[2].min(1)), a[3..5 + len].to_vec());
                    self.writes += 1;
                    Some(a[..3].to_vec())
                }
                _ => None,
            }
        }
    }

    impl Port for SimMouse {
        fn product_id(&self) -> u16 {
            self.state().product_id
        }

        fn set_feature(&self, report: &[u8]) -> bool {
            let mut s = self.state();
            if s.unplugged || report.len() != REPORT + 1 {
                return false;
            }
            let mut reply = [0u8; REPORT + 1];
            reply.copy_from_slice(report);
            let crc = report[3..89].iter().fold(0, |crc, b| crc ^ b);
            let args = report[9..89].to_vec();
            reply[1] = if crc != report[89] {
                0x03
            } else if s.asleep {
                0x04
            } else if report[2] != s.transaction {
                0x05
            } else {
                match s.answer(report[7], report[8], &args) {
                    Some(data) => {
                        reply[9..9 + data.len()].copy_from_slice(&data);
                        0x02
                    }
                    None => 0x05,
                }
            };
            s.reply = reply;
            true
        }

        fn get_feature(&self, report: &mut [u8]) -> bool {
            let s = self.state();
            if s.unplugged {
                return false;
            }
            report.copy_from_slice(&s.reply);
            true
        }

        fn instant(&self) -> bool {
            true
        }
    }

    /// A mouse for the first model in the catalogue, backed by a simulation.
    pub fn mouse(sim: &SimMouse, model: &'static Model) -> Mouse {
        Mouse::new(Box::new(sim.clone()), model)
    }
}

#[cfg(test)]
mod tests {
    use super::sim::{SimMouse, mouse};
    use super::*;
    use crate::devices::MODELS;

    fn sample() -> Settings {
        Settings {
            dpi: (1600, 1600),
            stages: vec![(800, 800), (1600, 1600)],
            active: Some(1),
            poll: 500,
            power: Some(Power { idle: 300, low_battery: 15 }),
            light: Some(Light { effect: Effect::Static, color: [1, 2, 3], brightness: 40, reverse: false }),
            buttons: vec![
                Button { id: 4, layers: [Bind::Mouse(4), Bind::Mouse(4)] },
                Button { id: 5, layers: [Bind::Mouse(5), Bind::Mouse(5)] },
            ],
        }
    }

    fn model(id: &str) -> &'static Model {
        MODELS.iter().find(|m| m.id == id).unwrap()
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

    #[test]
    fn reads_a_wireless_mouse_like_the_real_one() {
        let sim = SimMouse::wireless(0x00D1);
        let mut m = mouse(&sim, model("razer-pro-click-v2"));
        m.identify().unwrap();
        assert_eq!(m.caps(), &Caps { transaction: 0x1F, battery: true, power: true, stages: true, zones: vec![0x0A] });
        assert_eq!((m.firmware(), m.serial()), ("1.00", "SIM0000000000001"));
        assert!(!m.wired());
        assert_eq!(m.battery().unwrap(), Some((100, false)));

        // The same values the real mouse reported when first read.
        let s = m.settings(None).unwrap();
        assert_eq!(s.dpi, (1600, 1600));
        assert_eq!(s.stages.len(), 5);
        assert_eq!(s.active, Some(2));
        assert_eq!(s.poll, 500);
        assert_eq!(s.power, Some(Power { idle: 900, low_battery: 30 }));
        assert_eq!(s.light.map(|l| (l.effect, l.brightness)), Some((Effect::Spectrum, 33)));
        assert_eq!(s.buttons.len(), 9);
        assert_eq!(s.buttons[7].layers[0], Bind::Mouse(0x0A), "tilt left");
        assert_eq!(sim.state().writes, 0, "reading must not write");
    }

    #[test]
    fn every_setting_survives_a_write_and_read() {
        let sim = SimMouse::wireless(0x00D1);
        let mut m = mouse(&sim, model("razer-pro-click-v2"));
        m.identify().unwrap();
        let before = m.settings(None).unwrap();

        let mut wanted = before.clone();
        wanted.dpi = (1250, 900);
        wanted.stages = vec![(500, 500), (1250, 900), (4000, 4000)];
        wanted.active = Some(1);
        wanted.poll = 1000;
        wanted.power = Some(Power { idle: 300, low_battery: 20 });
        wanted.light = Some(Light { effect: Effect::Wave, color: [0x44, 0xD6, 0x2C], brightness: 60, reverse: true });
        let binds = [
            Bind::Key { mods: 3, key: 6 },
            Bind::Media(0xE9),
            Bind::Dpi(6),
            Bind::Clutch((400, 300)),
            Bind::Turbo { button: 1, interval: 100 },
            Bind::DoubleClick(1),
            Bind::Shift,
            Bind::Disabled,
            Bind::macro_slot(12),
        ];
        for (button, bind) in wanted.buttons.iter_mut().skip(1).zip(&binds) {
            button.layers = [bind.clone(), Bind::Mouse(2)];
        }
        for cmd in wanted.commands_from(Some(&before)) {
            m.apply(&cmd).unwrap_or_else(|e| panic!("{cmd:?}: {e:?}"));
        }
        assert_eq!(m.settings(None).unwrap(), wanted);

        // A static colour reads back as that colour.
        m.apply(&Cmd::Light(Effect::Static, [255, 0, 64], false)).unwrap();
        let light = m.settings(None).unwrap().light.unwrap();
        assert_eq!((light.effect, light.color), (Effect::Static, [255, 0, 64]));

        // And back again, writing only what differs.
        let now = m.settings(None).unwrap();
        for cmd in before.commands_from(Some(&now)) {
            m.apply(&cmd).unwrap();
        }
        assert_eq!(m.settings(None).unwrap(), before);
    }

    #[test]
    fn values_are_kept_inside_what_the_device_takes() {
        let sim = SimMouse::wireless(0x00D1);
        let mut m = mouse(&sim, model("razer-pro-click-v2"));
        m.identify().unwrap();
        m.apply(&Cmd::Dpi((50, 60_000))).unwrap();
        assert_eq!(sim.state().dpi, (DPI_MIN, 30_000));
        m.apply(&Cmd::Idle(5)).unwrap();
        assert_eq!(sim.state().idle, 60);
        m.apply(&Cmd::Idle(5000)).unwrap();
        assert_eq!(sim.state().idle, 900);
        m.apply(&Cmd::Brightness(250)).unwrap();
        assert_eq!(sim.state().brightness, 255);
        // More stages than the device holds are cut off, not sent.
        m.apply(&Cmd::Stages(vec![(800, 800); 9], 8)).unwrap();
        let (stages, active) = {
            let state = sim.state();
            (state.stages.len(), state.active_id)
        };
        assert_eq!((stages, active), (5, 5));
        // A bind for an input the model does not list is not sent at all.
        let writes = sim.state().writes;
        m.apply(&Cmd::Bind(0x60, 0, Bind::Disabled)).unwrap();
        assert_eq!(sim.state().writes, writes);
    }

    #[test]
    fn an_older_wired_mouse_works_with_what_it_has() {
        let sim = SimMouse::wired_basic(0x0098);
        let mut m = mouse(&sim, model("razer-deathadder-essential"));
        m.identify().unwrap();
        assert_eq!(m.caps(), &Caps { transaction: 0x3F, battery: false, power: false, stages: false, zones: vec![] });
        assert!(m.wired());
        assert_eq!(m.battery().unwrap(), None);

        let s = m.settings(None).unwrap();
        assert_eq!((s.dpi, s.stages.len(), s.active), ((800, 800), 0, None));
        assert_eq!((s.power, s.light, s.buttons.len()), (None, None, 0));

        // Everything a profile might hold is accepted; what the device lacks is skipped.
        let writes = sim.state().writes;
        for cmd in sample().commands() {
            m.apply(&cmd).unwrap_or_else(|e| panic!("{cmd:?}: {e:?}"));
        }
        assert_eq!(sim.state().writes, writes + 2, "only DPI and polling rate are written");
        let s = m.settings(None).unwrap();
        assert_eq!((s.dpi, s.poll), ((1600, 1600), 500));
        // Its DPI ceiling applies.
        m.apply(&Cmd::Dpi((30_000, 30_000))).unwrap();
        assert_eq!(sim.state().dpi, (6_400, 6_400));
    }

    #[test]
    fn every_model_in_the_catalogue_can_be_driven() {
        for model in MODELS {
            for (product_id, wireless) in [(model.wired_pid, false), (model.dongle_pid, true)] {
                let Some(product_id) = product_id else { continue };
                let sim = SimMouse::wireless(product_id);
                sim.state().wireless = wireless;
                sim.state().has_power = wireless;
                let mut m = mouse(&sim, model);
                m.identify().unwrap();
                assert_eq!(m.wired(), !wireless, "{}", model.id);
                let before = m.settings(None).unwrap();
                assert_eq!(before.buttons.len(), model.buttons.len(), "{}", model.id);
                assert_eq!(before.power.is_some(), wireless, "{}", model.id);
                m.apply(&Cmd::Dpi((model.dpi_max, model.dpi_max))).unwrap();
                assert_eq!(m.settings(None).unwrap().dpi, (model.dpi_max, model.dpi_max), "{}", model.id);
            }
        }
    }

    #[test]
    fn a_sleeping_or_unplugged_mouse_is_told_apart() {
        let sim = SimMouse::wireless(0x00D1);
        sim.state().asleep = true;
        let mut m = mouse(&sim, model("razer-pro-click-v2"));
        assert_eq!(m.identify(), Err(Fault::Asleep));
        sim.state().asleep = false;
        assert_eq!(m.identify(), Ok(()));
        sim.state().asleep = true;
        assert_eq!(m.apply(&Cmd::Poll(1000)), Err(Fault::Asleep));
        assert_eq!(m.settings(None).unwrap_err(), Fault::Asleep);
        sim.state().unplugged = true;
        assert_eq!(m.apply(&Cmd::Poll(1000)), Err(Fault::Lost));
        assert_eq!(sim.state().writes, 0);
    }

    #[test]
    fn the_worker_round_follows_the_device() {
        let sim = SimMouse::wireless(0x00D1);
        let mut m = mouse(&sim, model("razer-pro-click-v2"));
        let (mut snap, mut identified) = (Snapshot::default(), false);

        // Asleep at first: nothing is known yet.
        sim.state().asleep = true;
        assert_eq!(step(&mut m, &mut snap, &mut identified, vec![]), Err(Fault::Asleep));
        assert!(!identified && snap.settings.is_none());

        // Awake: identified and fully read.
        sim.state().asleep = false;
        step(&mut m, &mut snap, &mut identified, vec![]).unwrap();
        assert!(identified);
        assert_eq!((snap.firmware.as_str(), snap.battery), ("1.00", Some((100, false))));
        assert_eq!(snap.settings.as_ref().unwrap().buttons.len(), 9);

        // A write is read back; the newest of two queued values wins.
        let cmds = coalesce(vec![Cmd::Poll(125), Cmd::Dpi((900, 900)), Cmd::Poll(1000)]);
        assert_eq!(cmds, vec![Cmd::Dpi((900, 900)), Cmd::Poll(1000)]);
        let writes = sim.state().writes;
        step(&mut m, &mut snap, &mut identified, cmds).unwrap();
        assert_eq!(sim.state().writes, writes + 2);
        let s = snap.settings.as_ref().unwrap();
        assert_eq!((s.dpi, s.poll, s.active), ((900, 900), 1000, None));

        // The DPI button on the mouse itself is noticed on a routine round.
        sim.state().dpi = (3200, 3200);
        sim.state().active_id = 4;
        step(&mut m, &mut snap, &mut identified, vec![]).unwrap();
        let s = snap.settings.as_ref().unwrap();
        assert_eq!((s.dpi, s.active), ((3200, 3200), Some(3)));

        // A routine round does not re-read what cannot change by itself...
        sim.state().poll_code = 0x08;
        step(&mut m, &mut snap, &mut identified, vec![]).unwrap();
        assert_eq!(snap.settings.as_ref().unwrap().poll, 1000);
        // ...but a reload does.
        step(&mut m, &mut snap, &mut identified, vec![Cmd::Reload]).unwrap();
        assert_eq!(snap.settings.as_ref().unwrap().poll, 125);
    }

    #[test]
    fn percentages_round_trip() {
        for percent in 0..=100u8 {
            assert_eq!(to_percent(from_percent(percent)), percent);
        }
        assert_eq!((to_percent(0x4D), to_percent(0x54), to_percent(0xFF)), (30, 33, 100));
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

/// Talks to a real mouse: `cargo test -- --ignored --nocapture --test-threads=1`.
/// It waits for the mouse to wake, and puts back every value it changes.
#[cfg(test)]
mod hardware {
    use super::*;
    use crate::devices::MODELS;

    /// Connect to the first model and wait (up to ten minutes) until it answers.
    pub fn awake() -> Mouse {
        let mut m = Mouse::connect(&MODELS[0]).expect("no dongle or cable found");
        let started = Instant::now();
        loop {
            match m.identify() {
                Ok(()) => return m,
                Err(Fault::Asleep) if started.elapsed().as_secs() < 600 => {
                    std::thread::sleep(Duration::from_millis(400));
                }
                Err(e) => panic!("mouse did not answer: {e:?}"),
            }
        }
    }

    #[test]
    #[ignore = "needs a Pro Click V2"]
    fn settings_round_trip() {
        let m = awake();
        let before = m.settings(None).expect("could not read settings");
        println!("caps {:?}\nbattery {:?}\nbefore {before:?}", m.caps(), m.battery());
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

        let power = before.power.expect("a wireless mouse has power settings");
        let poll = if before.poll == 1000 { 500 } else { 1000 };
        // Never a shorter timer than the mouse has: one that has sat idle for
        // longer than the new value would fall asleep in the middle of the test.
        let idle = if power.idle == 900 { 840 } else { 900 };
        let low = if power.low_battery == 20 { 25 } else { 20 };
        m.apply(&Cmd::Poll(poll)).unwrap();
        m.apply(&Cmd::Idle(idle)).unwrap();
        m.apply(&Cmd::LowBattery(low)).unwrap();
        let s = m.settings(None).unwrap();
        assert_eq!((s.poll, s.power), (poll, Some(Power { idle, low_battery: low })));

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
