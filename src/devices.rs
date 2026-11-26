//! The catalogue of devices OpenDriver knows how to configure.
//!
//! Adding a device that speaks the same Razer protocol is one more entry in
//! `MODELS`; the UI builds its pages from the capabilities listed here.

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
    /// Stable key, used for the profile file name.
    pub id: &'static str,
    pub maker: &'static str,
    pub name: &'static str,
    pub kind: &'static str,
    /// USB product id when connected by cable.
    pub wired_pid: u16,
    /// USB product id of the wireless dongle.
    pub dongle_pid: u16,
    /// Razer transaction id this generation expects.
    pub transaction: u8,
    pub dpi_max: u16,
    pub max_stages: usize,
    /// Supported polling rates in Hz, slowest first.
    pub poll_rates: &'static [u16],
    /// LED zone id of the lighting, if the device has any.
    pub led: Option<u8>,
    /// Remappable inputs, as reported by the device itself.
    pub buttons: &'static [ButtonSpec],
}

pub static MODELS: &[Model] = &[Model {
    id: "razer-pro-click-v2",
    maker: "Razer",
    name: "Pro Click V2",
    kind: "Mouse",
    wired_pid: 0x00D0,
    dongle_pid: 0x00D1,
    transaction: 0x1F,
    dpi_max: 30_000,
    max_stages: 5,
    poll_rates: &[125, 500, 1000],
    led: Some(0x0A),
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
}];
