//! Named sets of settings, kept as a small text file per device in
//! `%APPDATA%\OpenDriver`. The device itself only remembers one configuration;
//! applying a profile simply writes that profile's values to it.

use std::path::PathBuf;

use crate::razer::{Bind, Button, Dpi, Effect, Light, Power, Settings};

pub const NAME_LIMIT: usize = 20;

#[derive(Clone, PartialEq, Debug)]
pub struct Profile {
    pub name: String,
    pub settings: Settings,
}

fn path(device_id: &str) -> Option<PathBuf> {
    Some(crate::config::home()?.join(format!("{device_id}.profiles")))
}

pub fn load(device_id: &str) -> Vec<Profile> {
    path(device_id).and_then(|p| std::fs::read_to_string(p).ok()).map(|t| parse(&t)).unwrap_or_default()
}

pub fn save(device_id: &str, profiles: &[Profile]) {
    let Some(path) = path(device_id) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, format(profiles));
}

/// Make a name safe for the file format.
pub fn clean_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control() && *c != '[' && *c != ']').collect();
    cleaned.trim().chars().take(NAME_LIMIT).collect()
}

const SHARE_PREFIX: &str = "OD1.";
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n =
            (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        // One more character than there are bytes; no padding.
        for k in 0..=chunk.len() {
            out.push(BASE64[(n >> (18 - 6 * k) & 63) as usize] as char);
        }
    }
    out
}

fn unbase64(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u32>> =
        text.bytes().map(|c| BASE64.iter().position(|b| *b == c).map(|at| at as u32)).collect();
    let digits = digits?;
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    for chunk in digits.chunks(4) {
        if chunk.len() == 1 {
            return None; // a lone character cannot hold a byte
        }
        let n = chunk.iter().enumerate().fold(0, |n, (k, d)| n | d << (18 - 6 * k));
        for k in 0..chunk.len() - 1 {
            out.push((n >> (16 - 8 * k)) as u8);
        }
    }
    Some(out)
}

/// Fletcher-16: enough to catch a code that was cut short or mistyped.
fn checksum(bytes: &[u8]) -> u16 {
    let (mut a, mut b) = (0u16, 0u16);
    for byte in bytes {
        a = (a + *byte as u16) % 255;
        b = (b + a) % 255;
    }
    b << 8 | a
}

/// A profile as one line of text that can be sent to someone else.
pub fn share_code(profile: &Profile) -> String {
    let text = format(std::slice::from_ref(profile));
    format!("{SHARE_PREFIX}{}.{:04x}", base64(text.as_bytes()), checksum(text.as_bytes()))
}

/// The profile in a share code, if the code is intact.
pub fn from_share_code(code: &str) -> Option<Profile> {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let (body, sum) = code.strip_prefix(SHARE_PREFIX)?.rsplit_once('.')?;
    let bytes = unbase64(body)?;
    if u16::from_str_radix(sum, 16).ok()? != checksum(&bytes) {
        return None;
    }
    parse(&String::from_utf8(bytes).ok()?).into_iter().next()
}

fn dpi_text((x, y): Dpi) -> String {
    format!("{x}x{y}")
}

fn dpi_parse(text: &str) -> Option<Dpi> {
    let (x, y) = text.split_once('x')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

fn effect_text(effect: Effect) -> &'static str {
    match effect {
        Effect::Off => "off",
        Effect::Static => "static",
        Effect::Breathe => "breathe",
        Effect::Spectrum => "spectrum",
        Effect::Wave => "wave",
    }
}

fn format(profiles: &[Profile]) -> String {
    let mut out = String::new();
    for p in profiles {
        let s = &p.settings;
        let stages: Vec<String> = s.stages.iter().map(|d| dpi_text(*d)).collect();
        out += &format!("[{}]\n", p.name);
        out += &format!("dpi={}\n", dpi_text(s.dpi));
        out += &format!("stages={}\n", stages.join(" "));
        if let Some(active) = s.active {
            out += &format!("active={active}\n");
        }
        out += &format!("poll={}\n", s.poll);
        if let Some(power) = s.power {
            out += &format!("idle={}\nlow_battery={}\n", power.idle, power.low_battery);
        }
        if let Some(l) = s.light {
            let [r, g, b] = l.color;
            out += &format!(
                "light={} {r:02x}{g:02x}{b:02x} {} {}\n",
                effect_text(l.effect),
                l.brightness,
                if l.reverse { "reverse" } else { "forward" },
            );
        }
        for button in &s.buttons {
            let [normal, shift] = &button.layers;
            out += &format!("button={:02x} {} | {}\n", button.id, bind_text(normal), bind_text(shift));
        }
        out.push('\n');
    }
    out
}

fn bind_text(bind: &Bind) -> String {
    match bind {
        Bind::Mouse(f) => format!("mouse {f}"),
        Bind::Key { mods, key } => format!("key {mods} {key}"),
        Bind::Media(usage) => format!("media {usage}"),
        Bind::Dpi(f) => format!("dpi {f}"),
        Bind::Clutch((x, y)) => format!("clutch {x} {y}"),
        Bind::Turbo { button, interval } => format!("turbo {button} {interval}"),
        Bind::DoubleClick(button) => format!("double {button}"),
        Bind::Shift => "shift".into(),
        Bind::Disabled => "disabled".into(),
        Bind::Other(raw) => {
            let hex: Vec<String> = raw.iter().map(|b| format!("{b:02x}")).collect();
            format!("raw {}", hex.join(""))
        }
    }
}

fn bind_parse(text: &str) -> Option<Bind> {
    let mut parts = text.split_whitespace();
    let kind = parts.next()?;
    let mut number = || parts.next()?.parse::<u16>().ok();
    Some(match kind {
        "mouse" => Bind::Mouse(number()? as u8),
        "key" => Bind::Key { mods: number()? as u8, key: number()? as u8 },
        "media" => Bind::Media(number()?),
        "dpi" => Bind::Dpi(number()? as u8),
        "clutch" => Bind::Clutch((number()?, number()?)),
        "turbo" => Bind::Turbo { button: number()? as u8, interval: number()? },
        "double" => Bind::DoubleClick(number()? as u8),
        "shift" => Bind::Shift,
        "disabled" => Bind::Disabled,
        "raw" => {
            let hex = parts.next()?;
            let raw: Option<Vec<u8>> =
                (0..hex.len() / 2).map(|i| u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()).collect();
            let raw = raw?;
            if raw.len() < 2 {
                return None;
            }
            Bind::Other(raw)
        }
        _ => return None,
    })
}

fn button_parse(text: &str) -> Option<Button> {
    let (id, binds) = text.split_once(' ')?;
    let (normal, shift) = binds.split_once('|')?;
    Some(Button { id: u8::from_str_radix(id, 16).ok()?, layers: [bind_parse(normal)?, bind_parse(shift)?] })
}

fn light_parse(text: &str) -> Option<Light> {
    let mut parts = text.split_whitespace();
    let effect = match parts.next()? {
        "off" => Effect::Off,
        "static" => Effect::Static,
        "breathe" => Effect::Breathe,
        "spectrum" => Effect::Spectrum,
        "wave" => Effect::Wave,
        _ => return None,
    };
    let hex = u32::from_str_radix(parts.next()?, 16).ok()?;
    let brightness = parts.next()?.parse::<u8>().ok()?.min(100);
    let reverse = parts.next() == Some("reverse");
    let color = [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8];
    Some(Light { effect, color, brightness, reverse })
}

fn parse(text: &str) -> Vec<Profile> {
    let blank = || Settings {
        dpi: (0, 0),
        stages: Vec::new(),
        active: None,
        poll: 500,
        power: None,
        light: None,
        buttons: Vec::new(),
    };
    let mut profiles: Vec<Profile> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            profiles.push(Profile { name: clean_name(name), settings: blank() });
            continue;
        }
        let (Some(profile), Some((key, value))) = (profiles.last_mut(), line.split_once('=')) else {
            continue;
        };
        let s = &mut profile.settings;
        match key {
            "dpi" => s.dpi = dpi_parse(value).unwrap_or(s.dpi),
            "stages" => s.stages = value.split_whitespace().filter_map(dpi_parse).collect(),
            "active" => s.active = value.parse().ok(),
            "poll" => s.poll = value.parse().unwrap_or(s.poll),
            // Either line makes the profile carry power settings.
            "idle" => {
                let power = s.power.get_or_insert(Power { idle: 300, low_battery: 15 });
                power.idle = value.parse().unwrap_or(power.idle);
            }
            "low_battery" => {
                let power = s.power.get_or_insert(Power { idle: 300, low_battery: 15 });
                power.low_battery = value.parse().unwrap_or(power.low_battery);
            }
            "light" => s.light = light_parse(value),
            "button" => s.buttons.extend(button_parse(value)),
            _ => {}
        }
    }
    // Drop anything too damaged to apply safely.
    profiles.retain(|p| {
        let s = &p.settings;
        !p.name.is_empty() && s.dpi.0 > 0 && !s.stages.is_empty() && s.active.is_none_or(|a| a < s.stages.len())
    });
    profiles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let profiles = vec![
            Profile {
                name: "Work".into(),
                settings: Settings {
                    dpi: (1600, 1600),
                    stages: vec![(800, 800), (1600, 1600)],
                    active: Some(1),
                    poll: 500,
                    power: Some(Power { idle: 300, low_battery: 15 }),
                    light: Some(Light { effect: Effect::Wave, color: [1, 2, 255], brightness: 40, reverse: true }),
                    buttons: vec![
                        Button { id: 0x04, layers: [Bind::Key { mods: 3, key: 6 }, Bind::Media(0xE9)] },
                        Button { id: 0x34, layers: [Bind::Shift, Bind::Other(vec![0x0E, 3, 1, 0, 0x8E])] },
                        Button { id: 0x05, layers: [Bind::Dpi(6), Bind::Disabled] },
                        Button { id: 0x03, layers: [Bind::Clutch((400, 300)), Bind::DoubleClick(1)] },
                        Button { id: 0x02, layers: [Bind::Turbo { button: 1, interval: 66 }, Bind::Mouse(2)] },
                    ],
                },
            },
            Profile {
                name: "Precise".into(),
                settings: Settings {
                    dpi: (700, 450),
                    stages: vec![(400, 400)],
                    active: None,
                    poll: 1000,
                    power: None,
                    light: None,
                    buttons: vec![Button { id: 0x01, layers: [Bind::Mouse(1), Bind::Mouse(1)] }],
                },
            },
        ];
        assert_eq!(parse(&format(&profiles)), profiles);
    }

    #[test]
    fn share_codes_carry_a_whole_profile() {
        let profile = Profile {
            name: "Aim – low".into(),
            settings: Settings {
                dpi: (800, 600),
                stages: vec![(400, 400), (800, 600)],
                active: Some(1),
                poll: 1000,
                power: Some(Power { idle: 300, low_battery: 15 }),
                light: Some(Light { effect: Effect::Static, color: [255, 0, 64], brightness: 80, reverse: false }),
                buttons: vec![Button {
                    id: 0x05,
                    layers: [Bind::Clutch((400, 400)), Bind::Turbo { button: 1, interval: 50 }],
                }],
            },
        };
        let code = share_code(&profile);
        assert!(code.starts_with("OD1.") && !code.contains(char::is_whitespace), "{code}");
        assert_eq!(from_share_code(&code), Some(profile.clone()));
        // Line breaks and spaces picked up when pasting do not matter.
        let wrapped: String = code
            .chars()
            .enumerate()
            .flat_map(|(i, c)| if i % 40 == 39 { vec![c, '\n', ' '] } else { vec![c] })
            .collect();
        assert_eq!(from_share_code(&wrapped), Some(profile));
        // Damage is noticed.
        let mut broken = code.clone();
        broken.replace_range(10..11, if &code[10..11] == "A" { "B" } else { "A" });
        assert_eq!(from_share_code(&broken), None);
        assert_eq!(from_share_code(&code[..code.len() - 9]), None);
        for junk in ["", "OD1.", "OD1..0000", "hello", "OD1.@@@.0000", "OD2.AAAA.0000"] {
            assert_eq!(from_share_code(junk), None, "{junk:?}");
        }
    }

    #[test]
    fn base64_handles_every_length() {
        for len in 0..40usize {
            let bytes: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(unbase64(&base64(&bytes)), Some(bytes));
        }
    }

    #[test]
    fn ignores_damaged_entries() {
        assert!(parse("[Broken]\ndpi=abc\nstages=\n").is_empty());
        assert!(parse("[OutOfRange]\ndpi=800x800\nstages=800x800\nactive=4\n").is_empty());
        assert!(parse("dpi=800x800\n").is_empty());
    }
}
