//! Named sets of settings, kept as a small text file per device in
//! `%APPDATA%\OpenDriver`. The device itself only remembers one configuration;
//! applying a profile simply writes that profile's values to it.

use std::path::PathBuf;

use crate::razer::{Bind, Button, Dpi, Effect, Light, Settings};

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
        out += &format!("poll={}\nidle={}\nlow_battery={}\n", s.poll, s.idle, s.low_battery);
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
        idle: 300,
        low_battery: 15,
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
            "idle" => s.idle = value.parse().unwrap_or(s.idle),
            "low_battery" => s.low_battery = value.parse().unwrap_or(s.low_battery),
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
                    idle: 300,
                    low_battery: 15,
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
                    idle: 900,
                    low_battery: 5,
                    light: None,
                    buttons: vec![Button { id: 0x01, layers: [Bind::Mouse(1), Bind::Mouse(1)] }],
                },
            },
        ];
        assert_eq!(parse(&format(&profiles)), profiles);
    }

    #[test]
    fn ignores_damaged_entries() {
        assert!(parse("[Broken]\ndpi=abc\nstages=\n").is_empty());
        assert!(parse("[OutOfRange]\ndpi=800x800\nstages=800x800\nactive=4\n").is_empty());
        assert!(parse("dpi=800x800\n").is_empty());
    }
}
