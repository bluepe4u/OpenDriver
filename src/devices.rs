//! The catalogue of devices OpenDriver knows how to configure.
//!
//! All of them speak Razer's configuration protocol. What a given mouse
//! supports beyond the basics (battery, sleep timer, DPI stages, lighting
//! zones, which protocol variant) is asked of the device when it connects, so
//! an entry here only needs what cannot be asked: ids, name and DPI ceiling.
//!
//! Only the Pro Click V2 has been run on real hardware. The other entries
//! come from the OpenRazer project's device data and are marked untested;
//! button binds stay off for them, because the bind commands are not part of
//! that data and a wrong one could leave a mouse without its left click.

/// A physical input that can be given another function.
pub struct ButtonSpec {
    /// Id the device uses for this input.
    pub id: u8,
    pub name: &'static str,
    /// Razer mouse-function id it performs out of the box.
    pub default: u8,
    /// What that default does, in words.
    pub default_label: &'static str,
}

pub struct Model {
    /// Stable key, used for file names and on the command line.
    pub id: &'static str,
    pub maker: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    /// USB product id when connected by cable.
    pub wired_pid: Option<u16>,
    /// USB product id of the wireless dongle.
    pub dongle_pid: Option<u16>,
    pub dpi_max: u16,
    pub max_stages: usize,
    /// Supported polling rates in Hz, slowest first.
    pub poll_rates: &'static [u16],
    /// Remappable inputs. Empty where binds are not enabled.
    pub buttons: &'static [ButtonSpec],
    /// Run on real hardware by the authors.
    pub tested: bool,
}

impl Model {
    pub fn has(&self, product_id: u16) -> bool {
        self.wired_pid == Some(product_id) || self.dongle_pid == Some(product_id)
    }
}

const STANDARD_RATES: &[u16] = &[125, 500, 1000];

/// An entry taken from OpenRazer's device data, not run on hardware here.
const fn untested(
    id: &'static str,
    name: &'static str,
    wired_pid: Option<u16>,
    dongle_pid: Option<u16>,
    dpi_max: u16,
) -> Model {
    Model {
        id,
        maker: "Razer",
        name,
        kind: "Mouse",
        wired_pid,
        dongle_pid,
        dpi_max,
        max_stages: 5,
        poll_rates: STANDARD_RATES,
        buttons: &[],
        tested: false,
    }
}

pub static MODELS: &[Model] = &[
    Model {
        id: "razer-pro-click-v2",
        maker: "Razer",
        name: "Pro Click V2",
        kind: "Mouse",
        wired_pid: Some(0x00D0),
        dongle_pid: Some(0x00D1),
        dpi_max: 30_000,
        max_stages: 5,
        poll_rates: STANDARD_RATES,
        buttons: &[
            ButtonSpec { id: 0x01, name: "Left button", default: 0x01, default_label: "Left click" },
            ButtonSpec { id: 0x02, name: "Right button", default: 0x02, default_label: "Right click" },
            ButtonSpec { id: 0x03, name: "Wheel click", default: 0x03, default_label: "Middle click" },
            ButtonSpec { id: 0x04, name: "Back button", default: 0x04, default_label: "Back" },
            ButtonSpec { id: 0x05, name: "Forward button", default: 0x05, default_label: "Forward" },
            ButtonSpec { id: 0x09, name: "Wheel up", default: 0x09, default_label: "Scroll up" },
            ButtonSpec { id: 0x0A, name: "Wheel down", default: 0x0A, default_label: "Scroll down" },
            ButtonSpec { id: 0x34, name: "Wheel tilt left", default: 0x0A, default_label: "Scroll left" },
            ButtonSpec { id: 0x35, name: "Wheel tilt right", default: 0x09, default_label: "Scroll right" },
        ],
        tested: true,
    },
    // Ids and DPI ceilings from OpenRazer. Where a later firmware raised the
    // ceiling, the launch value is used: too low is harmless, too high is not.
    untested("razer-deathadder-v3-pro", "DeathAdder V3 Pro", Some(0x00B6), Some(0x00B7), 30_000),
    untested("razer-viper-v3-pro", "Viper V3 Pro", Some(0x00C0), Some(0x00C1), 35_000),
    untested("razer-viper-v2-pro", "Viper V2 Pro", Some(0x00A5), Some(0x00A6), 30_000),
    untested("razer-basilisk-v3", "Basilisk V3", Some(0x0099), None, 26_000),
    untested("razer-basilisk-v3-pro", "Basilisk V3 Pro", Some(0x00AA), Some(0x00AB), 30_000),
    untested("razer-deathadder-v2", "DeathAdder V2", Some(0x0084), None, 20_000),
    untested("razer-deathadder-essential", "DeathAdder Essential", Some(0x0098), None, 6_400),
    untested("razer-viper-ultimate", "Viper Ultimate", Some(0x007A), Some(0x007B), 20_000),
    untested("razer-viper-mini", "Viper Mini", Some(0x008A), None, 8_500),
    untested("razer-cobra-pro", "Cobra Pro", Some(0x00AF), Some(0x00B0), 30_000),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_is_distinct() {
        let mut ids: Vec<&str> = MODELS.iter().map(|m| m.id).collect();
        let mut pids: Vec<u16> = MODELS.iter().flat_map(|m| [m.wired_pid, m.dongle_pid]).flatten().collect();
        let (id_count, pid_count) = (ids.len(), pids.len());
        ids.sort();
        ids.dedup();
        pids.sort();
        pids.dedup();
        assert_eq!(ids.len(), id_count, "two models share an id");
        assert_eq!(pids.len(), pid_count, "two models share a USB product id");
        assert_eq!(MODELS.len(), 11);
        for model in MODELS {
            assert!(model.wired_pid.is_some() || model.dongle_pid.is_some(), "{} has no USB id", model.id);
            assert!(model.dpi_max >= 6_400 && !model.poll_rates.is_empty());
            // Binds only where they were verified on hardware.
            assert!(model.buttons.is_empty() || model.tested);
        }
    }
}
