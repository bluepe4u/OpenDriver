//! The command line: the same settings as the window, for scripts, shortcuts
//! and macro pads.
//!
//! ```text
//! opendriver list
//! opendriver get
//! opendriver set dpi 1600
//! opendriver set dpi 1600 1200
//! opendriver set stage 2
//! opendriver set stages 400 800 1600 3200
//! opendriver set poll 1000
//! opendriver set sleep 300
//! opendriver set brightness 40
//! opendriver set light static ff8800
//! opendriver profile Work
//! opendriver profiles
//! ```
//!
//! Add `--device <name>` to pick one of several connected devices.

use crate::devices::{MODELS, Model};
use crate::profiles;
use crate::razer::{Cmd, Effect, Fault, Mouse, Settings};

pub const COMMANDS: [&str; 6] = ["list", "get", "set", "profile", "profiles", "help"];

pub const HELP: &str = "\
OpenDriver command line

  opendriver list                      connected devices
  opendriver get                       current settings
  opendriver set dpi <x> [y]           sensitivity
  opendriver set stage <n>             switch to DPI stage n
  opendriver set stages <dpi> ...      replace the DPI stages (400 or 400x300 each)
  opendriver set poll <hz>             polling rate
  opendriver set sleep <seconds>       sleep timer (60-900)
  opendriver set low-battery <percent> low-battery level
  opendriver set brightness <percent>  lighting brightness
  opendriver set light <off|static|breathe|spectrum|wave> [rrggbb]
  opendriver profiles                  saved profiles
  opendriver profile <name>            apply a saved profile

  --device <name>   pick a device when several are connected
  (without a command, the window opens)
";

/// What the user asked for.
#[derive(Debug, PartialEq)]
pub enum Action {
    Help,
    List,
    Get,
    Profiles,
    Profile(String),
    Dpi(u16, u16),
    Stage(usize),
    Stages(Vec<(u16, u16)>),
    Poll(u16),
    Sleep(u16),
    LowBattery(u8),
    Brightness(u8),
    Light(Effect, Option<[u8; 3]>),
}

/// Turn the arguments into an action and an optional device name.
pub fn parse(args: &[String]) -> Result<(Action, Option<String>), String> {
    let mut words: Vec<&str> = Vec::new();
    let mut device = None;
    let mut rest = args.iter().map(String::as_str);
    while let Some(arg) = rest.next() {
        if arg == "--device" {
            device = Some(rest.next().ok_or("--device needs a name")?.to_lowercase());
        } else {
            words.push(arg);
        }
    }
    let number = |text: &str, what: &str| -> Result<u32, String> {
        text.parse::<u32>().map_err(|_| format!("{what} must be a number, not \"{text}\""))
    };
    let action = match words.as_slice() {
        [] | ["help"] => Action::Help,
        ["list"] => Action::List,
        ["get"] => Action::Get,
        ["profiles"] => Action::Profiles,
        ["profile", name @ ..] if !name.is_empty() => Action::Profile(name.join(" ")),
        ["set", "dpi", x] => {
            let x = number(x, "DPI")?.min(u16::MAX as u32) as u16;
            Action::Dpi(x, x)
        }
        ["set", "dpi", x, y] => {
            Action::Dpi(number(x, "DPI")?.min(u16::MAX as u32) as u16, number(y, "DPI")?.min(u16::MAX as u32) as u16)
        }
        ["set", "stages", list @ ..] if !list.is_empty() => {
            let stage = |text: &&str| -> Result<(u16, u16), String> {
                let (x, y) = text.split_once('x').unwrap_or((text, text));
                Ok((number(x, "DPI")?.min(u16::MAX as u32) as u16, number(y, "DPI")?.min(u16::MAX as u32) as u16))
            };
            Action::Stages(list.iter().map(stage).collect::<Result<_, _>>()?)
        }
        ["set", "stage", n] => match number(n, "The stage")? {
            0 => return Err("Stages are counted from 1".into()),
            n => Action::Stage(n as usize - 1),
        },
        ["set", "poll", hz] => Action::Poll(number(hz, "The polling rate")?.min(u16::MAX as u32) as u16),
        ["set", "sleep", seconds] => Action::Sleep(number(seconds, "The sleep timer")?.min(u16::MAX as u32) as u16),
        ["set", "low-battery", percent] => Action::LowBattery(number(percent, "The level")?.min(100) as u8),
        ["set", "brightness", percent] => Action::Brightness(number(percent, "Brightness")?.min(100) as u8),
        ["set", "light", effect, color @ ..] => {
            let effect = match *effect {
                "off" => Effect::Off,
                "static" => Effect::Static,
                "breathe" => Effect::Breathe,
                "spectrum" => Effect::Spectrum,
                "wave" => Effect::Wave,
                other => return Err(format!("Unknown lighting effect \"{other}\"")),
            };
            let color = match color {
                [] => None,
                [hex] => {
                    let hex = hex.trim_start_matches('#');
                    let value = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6);
                    let value = value.ok_or_else(|| format!("A colour looks like ff8800, not \"{hex}\""))?;
                    Some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
                }
                _ => return Err("Too many values after the effect".into()),
            };
            Action::Light(effect, color)
        }
        other => return Err(format!("Unknown command \"{}\". Try: opendriver help", other.join(" "))),
    };
    Ok((action, device))
}

fn describe(model: &Model, mouse: &Mouse) -> Result<String, Fault> {
    let how = if mouse.wired() { "cable" } else { "2.4 GHz" };
    let mut line = format!("{} {} ({how})  firmware {}", model.maker, model.name, mouse.firmware());
    if let Some((level, charging)) = mouse.battery()? {
        line += &format!("  battery {level}%{}", if charging { " charging" } else { "" });
    }
    Ok(line)
}

fn settings_text(s: &Settings) -> String {
    let dpi = |(x, y): (u16, u16)| if x == y { x.to_string() } else { format!("{x}x{y}") };
    let mut out = format!("dpi {}\n", dpi(s.dpi));
    if !s.stages.is_empty() {
        let stages: Vec<String> = s
            .stages
            .iter()
            .enumerate()
            .map(|(i, stage)| if s.active == Some(i) { format!("[{}]", dpi(*stage)) } else { dpi(*stage) })
            .collect();
        out += &format!("stages {}\n", stages.join(" "));
    }
    out += &format!("poll {}\n", s.poll);
    if let Some(power) = s.power {
        out += &format!("sleep {}\nlow-battery {}\n", power.idle, power.low_battery);
    }
    if let Some(light) = s.light {
        let effect = match light.effect {
            Effect::Off => "off".to_owned(),
            Effect::Static => format!("static {:02x}{:02x}{:02x}", light.color[0], light.color[1], light.color[2]),
            Effect::Breathe => format!("breathe {:02x}{:02x}{:02x}", light.color[0], light.color[1], light.color[2]),
            Effect::Spectrum => "spectrum".to_owned(),
            Effect::Wave => if light.reverse { "wave reverse" } else { "wave" }.to_owned(),
        };
        out += &format!("light {effect}\nbrightness {}\n", light.brightness);
    }
    out
}

/// Carry out an action on one identified device. Returns what to print.
pub fn execute(
    action: &Action,
    model: &'static Model,
    mouse: &Mouse,
    saved: &[profiles::Profile],
) -> Result<String, String> {
    let asleep = |fault: Fault| match fault {
        Fault::Asleep => "The device is asleep or switched off.".to_owned(),
        Fault::Lost => "The device was unplugged.".to_owned(),
        Fault::Unsupported => "This device does not support that.".to_owned(),
    };
    let current = || mouse.settings(Some(Vec::new())).map_err(asleep);
    let apply = |cmds: Vec<Cmd>| -> Result<String, String> {
        for cmd in &cmds {
            mouse.apply(cmd).map_err(asleep)?;
        }
        Ok(settings_text(&current()?))
    };
    match action {
        Action::Help => Ok(HELP.to_owned()),
        Action::List => describe(model, mouse).map(|line| line + "\n").map_err(asleep),
        Action::Get => Ok(format!("{}\n{}", describe(model, mouse).map_err(asleep)?, settings_text(&current()?))),
        Action::Profiles => Ok(saved.iter().map(|p| format!("{}\n", p.name)).collect()),
        Action::Profile(name) => {
            let profile = saved
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("No profile called \"{name}\" for the {}.", model.name))?;
            // Binds are part of a profile, so read them too and write only what differs.
            let now = mouse.settings(None).map_err(asleep)?;
            apply(profile.settings.commands_from(Some(&now)))
        }
        Action::Dpi(x, y) => apply(vec![Cmd::Dpi((*x, *y))]),
        Action::Stage(n) => {
            let s = current()?;
            if *n >= s.stages.len() {
                return Err(format!("There are {} stages.", s.stages.len()));
            }
            apply(vec![Cmd::Stages(s.stages, *n)])
        }
        Action::Stages(stages) => {
            let s = current()?;
            if s.stages.is_empty() {
                return Err("This device has no DPI stages.".into());
            }
            if stages.len() > model.max_stages {
                return Err(format!("This device holds up to {} stages.", model.max_stages));
            }
            // Stay on the stage with the same number, as far as there still is one.
            let active = s.active.unwrap_or(0).min(stages.len() - 1);
            apply(vec![Cmd::Stages(stages.clone(), active)])
        }
        Action::Poll(hz) => {
            if !model.poll_rates.contains(hz) {
                let rates: Vec<String> = model.poll_rates.iter().map(u16::to_string).collect();
                return Err(format!("The polling rate can be {}.", rates.join(", ")));
            }
            apply(vec![Cmd::Poll(*hz)])
        }
        Action::Sleep(_) | Action::LowBattery(_) if !mouse.caps().power => {
            Err("This device has no battery settings.".into())
        }
        Action::Sleep(seconds) => apply(vec![Cmd::Idle(*seconds)]),
        Action::LowBattery(percent) => apply(vec![Cmd::LowBattery(*percent)]),
        Action::Brightness(_) | Action::Light(..) if mouse.caps().zones.is_empty() => {
            Err("This device has no lighting OpenDriver can set.".into())
        }
        Action::Brightness(percent) => apply(vec![Cmd::Brightness(*percent)]),
        Action::Light(effect, color) => {
            let now = current()?.light;
            let color = color.or(now.map(|l| l.color)).unwrap_or([0x44, 0xD6, 0x2C]);
            apply(vec![Cmd::Light(*effect, color, now.is_some_and(|l| l.reverse))])
        }
    }
}

/// Run a command line against the connected devices. Returns the text to
/// print and the exit code.
pub fn run(args: &[String]) -> (String, i32) {
    let (action, wanted) = match parse(args) {
        Ok(parsed) => parsed,
        Err(message) => return (format!("{message}\n"), 2),
    };
    if action == Action::Help {
        return (HELP.to_owned(), 0);
    }
    let mut out = String::new();
    let mut found = false;
    for model in MODELS {
        let name = format!("{} {} {}", model.id, model.maker, model.name).to_lowercase();
        if wanted.as_ref().is_some_and(|wanted| !name.contains(wanted.as_str())) {
            continue;
        }
        let Some(mut mouse) = Mouse::connect(model) else { continue };
        found = true;
        if let Err(fault) = mouse.identify() {
            let why = if fault == Fault::Asleep { "asleep or switched off" } else { "not answering" };
            out += &format!("{} {}: {why}\n", model.maker, model.name);
            if action == Action::List {
                continue;
            }
            return (out, 1);
        }
        match execute(&action, model, &mouse, &profiles::load(model.id)) {
            Ok(text) => out += &text,
            Err(message) => return (format!("{message}\n"), 1),
        }
        // Everything but `list` acts on the first device that matches.
        if action != Action::List {
            return (out, 0);
        }
    }
    if found { (out, 0) } else { ("No supported device is connected.\n".to_owned(), 1) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::razer::sim::{SimMouse, mouse};
    use crate::razer::{Light, Power};

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn understands_the_commands() {
        let action = |line: &str| parse(&args(line)).map(|(action, _)| action);
        assert_eq!(action(""), Ok(Action::Help));
        assert_eq!(action("list"), Ok(Action::List));
        assert_eq!(action("set dpi 1600"), Ok(Action::Dpi(1600, 1600)));
        assert_eq!(action("set dpi 1600 1200"), Ok(Action::Dpi(1600, 1200)));
        assert_eq!(action("set stage 2"), Ok(Action::Stage(1)));
        assert_eq!(action("set stages 400 800x600"), Ok(Action::Stages(vec![(400, 400), (800, 600)])));
        assert_eq!(action("set poll 1000"), Ok(Action::Poll(1000)));
        assert_eq!(action("set light static #FF8800"), Ok(Action::Light(Effect::Static, Some([255, 136, 0]))));
        assert_eq!(action("set light wave"), Ok(Action::Light(Effect::Wave, None)));
        assert_eq!(action("profile My Game"), Ok(Action::Profile("My Game".into())));
        assert_eq!(parse(&args("get --device Viper")), Ok((Action::Get, Some("viper".into()))));
        for bad in [
            "set dpi abc",
            "set stage 0",
            "set stages",
            "set stages 4oo",
            "set light disco",
            "set light static 12",
            "fly",
            "set",
            "--device",
        ] {
            assert!(action(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn carries_out_the_commands() {
        let model = &MODELS[0];
        let sim = SimMouse::wireless(0x00D1);
        let mut m = mouse(&sim, model);
        m.identify().unwrap();
        let run = |line: &str, saved: &[profiles::Profile]| {
            let (action, _) = parse(&args(line)).unwrap();
            execute(&action, model, &m, saved)
        };

        let text = run("get", &[]).unwrap();
        assert!(text.starts_with("Razer Pro Click V2 (2.4 GHz)  firmware 1.00  battery 100%\n"), "{text}");
        assert!(text.contains("stages 400 800 [1600] 3200 6400\n") && text.contains("light spectrum\n"), "{text}");

        assert!(run("set dpi 1250 900", &[]).unwrap().starts_with("dpi 1250x900\n"));
        assert_eq!(sim.state().dpi, (1250, 900));
        assert!(run("set stage 4", &[]).unwrap().contains("stages 400 800 1600 [3200] 6400"));
        assert_eq!(sim.state().dpi, (3200, 3200));
        assert!(run("set stage 9", &[]).is_err());
        assert!(run("set stages 500 1000x900 2000", &[]).unwrap().contains(
            "stages 500 1000x900 [2000]
"
        ));
        assert!(run("set stages 1 2 3 4 5 6", &[]).unwrap_err().contains("up to 5"));
        run("set stages 400 800 1600 3200 6400", &[]).unwrap();
        run("set poll 1000", &[]).unwrap();
        assert_eq!(sim.state().poll_code, 0x01);
        assert!(run("set poll 333", &[]).unwrap_err().contains("125, 500, 1000"));
        run("set sleep 300", &[]).unwrap();
        assert_eq!(sim.state().idle, 300);
        assert!(run("set light static ff8800", &[]).unwrap().contains("light static ff8800\n"));
        // Without a colour, the one already set is kept.
        assert!(run("set light breathe", &[]).unwrap().contains("light breathe ff8800\n"));

        let mut settings = m.settings(None).unwrap();
        settings.dpi = (700, 700);
        settings.active = None;
        settings.power = Some(Power { idle: 600, low_battery: 10 });
        settings.light = Some(Light { effect: Effect::Off, color: [1, 2, 3], brightness: 10, reverse: false });
        let saved = [profiles::Profile { name: "Desk".into(), settings }];
        assert_eq!(run("profiles", &saved).unwrap(), "Desk\n");
        assert!(run("profile desk", &saved).unwrap().starts_with("dpi 700\n"));
        let (dpi, idle) = {
            let state = sim.state();
            (state.dpi, state.idle)
        };
        assert_eq!((dpi, idle), ((700, 700), 600));
        assert!(run("profile Nope", &saved).is_err());

        // A sleeping device is reported, not written to.
        sim.state().asleep = true;
        assert!(run("set dpi 800", &[]).unwrap_err().contains("asleep"));
    }

    #[test]
    fn says_so_when_a_device_lacks_something() {
        let model = MODELS.iter().find(|m| m.id == "razer-deathadder-essential").unwrap();
        let sim = SimMouse::wired_basic(0x0098);
        let mut m = mouse(&sim, model);
        m.identify().unwrap();
        let run = |line: &str| execute(&parse(&args(line)).unwrap().0, model, &m, &[]);
        assert_eq!(run("get").unwrap(), "Razer DeathAdder Essential (cable)  firmware 1.00\ndpi 800\npoll 500\n");
        assert!(run("set sleep 300").unwrap_err().contains("no battery"));
        assert!(run("set light off").unwrap_err().contains("no lighting"));
        assert!(run("set stage 1").is_err());
        assert!(run("set dpi 99999").unwrap().starts_with("dpi 6400\n"));
    }
}
