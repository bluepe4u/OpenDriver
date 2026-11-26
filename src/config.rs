//! App-wide settings and macros, kept as one small text file.
//!
//! Everything lives in `%APPDATA%\OpenDriver`; set `OPENDRIVER_HOME` to keep
//! it somewhere else (a USB stick, a test folder).

use std::path::PathBuf;

/// Macros are triggered by F13..F24, so there are twelve slots.
pub const MAX_MACROS: usize = 12;
pub const NAME_LIMIT: usize = 24;

pub fn home() -> Option<PathBuf> {
    match std::env::var_os("OPENDRIVER_HOME") {
        Some(dir) => Some(PathBuf::from(dir)),
        None => Some(PathBuf::from(std::env::var_os("APPDATA")?).join("OpenDriver")),
    }
}

/// One key going down or up, as a Windows virtual-key code.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Down(u16),
    Up(u16),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Action {
    /// Replay key presses, pausing `delay` ms between steps.
    Keys { steps: Vec<Step>, delay: u16 },
    /// Type a piece of text.
    Text(String),
    /// Open a program, file, folder or URL.
    Launch(String),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Macro {
    /// 1..=12; slot N is triggered by F(12+N).
    pub slot: u8,
    pub name: String,
    pub action: Action,
}

/// "When this app is in front, put this device on this profile."
#[derive(Clone, PartialEq, Debug)]
pub struct Rule {
    /// Device id from the catalogue.
    pub device: String,
    /// Executable file name in lower case, e.g. "cs2.exe".
    pub app: String,
    pub profile: String,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Config {
    /// The user agreed to a helper that keeps running without the window.
    pub background: bool,
    /// Start that helper when Windows starts.
    pub autostart: bool,
    /// Let the helper check the battery now and then and warn when it is low.
    pub battery_alert: bool,
    /// Let the helper switch device profiles to follow the app in front.
    pub app_profiles: bool,
    pub rules: Vec<Rule>,
    /// Per device id: the profile to use when no rule matches.
    pub fallbacks: Vec<(String, String)>,
    pub macros: Vec<Macro>,
}

impl Config {
    pub fn load() -> Config {
        home()
            .and_then(|dir| std::fs::read_to_string(dir.join("config")).ok())
            .map(|text| parse(&text))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(dir) = home() else { return };
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("config"), format(self));
    }

    /// The profile a device should be on while `app` is in front: the
    /// matching rule, else the device's fallback, else none (leave it alone).
    pub fn target(&self, device: &str, app: Option<&str>) -> Option<&str> {
        let rule = app.and_then(|app| self.rules.iter().find(|r| r.device == device && r.app == app));
        match rule {
            Some(rule) => Some(rule.profile.as_str()),
            None => self.fallback(device),
        }
    }

    pub fn fallback(&self, device: &str) -> Option<&str> {
        self.fallbacks.iter().find(|(d, _)| d == device).map(|(_, profile)| profile.as_str())
    }

    pub fn set_fallback(&mut self, device: &str, profile: Option<String>) {
        self.fallbacks.retain(|(d, _)| d != device);
        if let Some(profile) = profile {
            self.fallbacks.push((device.to_owned(), profile));
        }
    }

    pub fn macro_in(&self, slot: u8) -> Option<&Macro> {
        self.macros.iter().find(|m| m.slot == slot)
    }

    /// Lowest unused slot, if any.
    pub fn free_slot(&self) -> Option<u8> {
        (1..=MAX_MACROS as u8).find(|slot| self.macro_in(*slot).is_none())
    }
}

pub fn clean_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).collect();
    cleaned.trim().chars().take(NAME_LIMIT).collect()
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "")
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn on_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

fn format(config: &Config) -> String {
    let mut out = format!(
        "background={}\nautostart={}\nbattery_alert={}\napp_profiles={}\n",
        on_off(config.background),
        on_off(config.autostart),
        on_off(config.battery_alert),
        on_off(config.app_profiles),
    );
    for rule in &config.rules {
        out += &format!("rule={}|{}|{}\n", rule.device, rule.app, rule.profile);
    }
    for (device, profile) in &config.fallbacks {
        out += &format!("fallback={device}|{profile}\n");
    }
    for m in &config.macros {
        out += &format!("\n[macro {}]\nname={}\n", m.slot, m.name);
        match &m.action {
            Action::Keys { steps, delay } => {
                let steps: Vec<String> = steps
                    .iter()
                    .map(|s| match s {
                        Step::Down(vk) => format!("d{vk}"),
                        Step::Up(vk) => format!("u{vk}"),
                    })
                    .collect();
                out += &format!("keys={}\ndelay={delay}\n", steps.join(" "));
            }
            Action::Text(text) => out += &format!("text={}\n", escape(text)),
            Action::Launch(target) => out += &format!("launch={}\n", escape(target)),
        }
    }
    out
}

fn parse(text: &str) -> Config {
    let mut config = Config::default();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(slot) = line.strip_prefix("[macro ").and_then(|l| l.strip_suffix(']')) {
            let slot = slot.trim().parse().unwrap_or(0);
            let action = Action::Keys { steps: Vec::new(), delay: 20 };
            config.macros.push(Macro { slot, name: String::new(), action });
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        match (config.macros.last_mut(), key) {
            (None, "background") => config.background = value == "on",
            (None, "autostart") => config.autostart = value == "on",
            (None, "battery_alert") => config.battery_alert = value == "on",
            (None, "app_profiles") => config.app_profiles = value == "on",
            (None, "rule") => {
                let mut parts = value.splitn(3, '|');
                if let (Some(device), Some(app), Some(profile)) = (parts.next(), parts.next(), parts.next())
                    && !app.is_empty()
                    && !profile.is_empty()
                {
                    let (device, app) = (device.to_owned(), app.to_lowercase());
                    config.rules.retain(|r| !(r.device == device && r.app == app));
                    config.rules.push(Rule { device, app, profile: profile.to_owned() });
                }
            }
            (None, "fallback") => {
                if let Some((device, profile)) = value.split_once('|') {
                    config.set_fallback(device, Some(profile.to_owned()));
                }
            }
            (Some(m), "name") => m.name = clean_name(value),
            (Some(m), "keys") => {
                let steps = value
                    .split_whitespace()
                    .filter_map(|token| {
                        let vk = token.get(1..)?.parse().ok()?;
                        match token.as_bytes()[0] {
                            b'd' => Some(Step::Down(vk)),
                            b'u' => Some(Step::Up(vk)),
                            _ => None,
                        }
                    })
                    .collect();
                let delay = match &m.action {
                    Action::Keys { delay, .. } => *delay,
                    _ => 20,
                };
                m.action = Action::Keys { steps, delay };
            }
            (Some(m), "delay") => {
                if let Action::Keys { delay, .. } = &mut m.action {
                    *delay = value.parse().unwrap_or(20).min(2000);
                }
            }
            (Some(m), "text") => m.action = Action::Text(unescape(value)),
            (Some(m), "launch") => m.action = Action::Launch(unescape(value)),
            _ => {}
        }
    }
    // One macro per valid slot.
    let mut seen = [false; MAX_MACROS + 1];
    config.macros.retain(|m| {
        let ok = (1..=MAX_MACROS as u8).contains(&m.slot) && !seen[m.slot as usize];
        if ok {
            seen[m.slot as usize] = true;
        }
        ok
    });
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let config = Config {
            background: true,
            autostart: false,
            battery_alert: true,
            app_profiles: true,
            rules: vec![
                Rule { device: "mouse".into(), app: "cs2.exe".into(), profile: "Aim | low".into() },
                Rule { device: "mouse".into(), app: "blender.exe".into(), profile: "Work".into() },
            ],
            fallbacks: vec![("mouse".into(), "Work".into())],
            macros: vec![
                Macro {
                    slot: 1,
                    name: "Copy".into(),
                    action: Action::Keys {
                        steps: vec![Step::Down(17), Step::Down(67), Step::Up(67), Step::Up(17)],
                        delay: 35,
                    },
                },
                Macro { slot: 4, name: "Sig".into(), action: Action::Text("Regards,\nA \\ B = c".into()) },
                Macro { slot: 12, name: "Calc".into(), action: Action::Launch("C:\\Windows\\calc.exe".into()) },
            ],
        };
        assert_eq!(parse(&format(&config)), config);
    }

    #[test]
    fn picks_the_rule_then_the_fallback() {
        let mut config = parse("rule=mouse|CS2.exe|Aim\nrule=mouse|cs2.exe|Aim 2\nrule=other|cs2.exe|X\n");
        // Later duplicates replace earlier ones; app names are case-insensitive.
        assert_eq!(config.rules.len(), 2);
        assert_eq!(config.target("mouse", Some("cs2.exe")), Some("Aim 2"));
        assert_eq!(config.target("mouse", Some("notepad.exe")), None);
        assert_eq!(config.target("mouse", None), None);
        config.set_fallback("mouse", Some("Work".into()));
        assert_eq!(config.target("mouse", Some("notepad.exe")), Some("Work"));
        assert_eq!(config.target("mouse", None), Some("Work"));
        assert_eq!(config.target("mouse", Some("cs2.exe")), Some("Aim 2"));
        config.set_fallback("mouse", None);
        assert_eq!(config.target("mouse", None), None);
    }

    #[test]
    fn drops_bad_and_duplicate_slots() {
        let config = parse("[macro 0]\nname=a\n[macro 2]\nname=b\n[macro 2]\nname=c\n[macro 99]\nname=d\n");
        assert_eq!(config.macros.len(), 1);
        assert_eq!(config.macros[0].name, "b");
        assert!(!config.background);
    }
}
