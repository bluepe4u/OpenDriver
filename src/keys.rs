//! Keyboard keys in the three numbering schemes the app deals with: egui's
//! (what the window receives), USB HID usages (what a device stores in a
//! bind) and Windows virtual-key codes (what a macro replays).

use eframe::egui::{Key, Modifiers};

/// HID modifier bits, as stored in a device key bind.
pub const CTRL: u8 = 0x01;
pub const SHIFT: u8 = 0x02;
pub const ALT: u8 = 0x04;
pub const WIN: u8 = 0x08;

/// Windows virtual-key codes for the modifiers.
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_ALT: u16 = 0x12;
pub const VK_WIN: u16 = 0x5B;

/// Named keys that are neither letters, digits nor function keys:
/// (egui key, label, HID usage, virtual key).
const NAMED: &[(Key, &str, u8, u16)] = &[
    (Key::Enter, "Enter", 0x28, 0x0D),
    (Key::Escape, "Esc", 0x29, 0x1B),
    (Key::Backspace, "Backspace", 0x2A, 0x08),
    (Key::Tab, "Tab", 0x2B, 0x09),
    (Key::Space, "Space", 0x2C, 0x20),
    (Key::Minus, "-", 0x2D, 0xBD),
    (Key::Equals, "=", 0x2E, 0xBB),
    (Key::OpenBracket, "[", 0x2F, 0xDB),
    (Key::CloseBracket, "]", 0x30, 0xDD),
    (Key::Backslash, "\\", 0x31, 0xDC),
    (Key::Semicolon, ";", 0x33, 0xBA),
    (Key::Quote, "'", 0x34, 0xDE),
    (Key::Backtick, "`", 0x35, 0xC0),
    (Key::Comma, ",", 0x36, 0xBC),
    (Key::Period, ".", 0x37, 0xBE),
    (Key::Slash, "/", 0x38, 0xBF),
    (Key::CapsLock, "Caps Lock", 0x39, 0x14),
    (Key::PrintScreen, "Print Screen", 0x46, 0x2C),
    (Key::Pause, "Pause", 0x48, 0x13),
    (Key::Insert, "Insert", 0x49, 0x2D),
    (Key::Home, "Home", 0x4A, 0x24),
    (Key::PageUp, "Page Up", 0x4B, 0x21),
    (Key::Delete, "Delete", 0x4C, 0x2E),
    (Key::End, "End", 0x4D, 0x23),
    (Key::PageDown, "Page Down", 0x4E, 0x22),
    (Key::ArrowRight, "Right", 0x4F, 0x27),
    (Key::ArrowLeft, "Left", 0x50, 0x25),
    (Key::ArrowDown, "Down", 0x51, 0x28),
    (Key::ArrowUp, "Up", 0x52, 0x26),
];

/// HID usage and virtual key of a key the window received.
pub fn from_egui(key: Key) -> Option<(u8, u16)> {
    if let Some(&(_, _, hid, vk)) = NAMED.iter().find(|(k, ..)| *k == key) {
        return Some((hid, vk));
    }
    let name = key.name();
    let bytes = name.as_bytes();
    match bytes {
        [c @ b'A'..=b'Z'] => Some((0x04 + (c - b'A'), *c as u16)),
        [b'0'] => Some((0x27, 0x30)),
        [c @ b'1'..=b'9'] => Some((0x1E + (c - b'1'), *c as u16)),
        [b'F', rest @ ..] => {
            let n: u8 = std::str::from_utf8(rest).ok()?.parse().ok()?;
            match n {
                1..=12 => Some((0x3A + n - 1, 0x70 + n as u16 - 1)),
                13..=24 => Some((0x68 + n - 13, 0x7C + n as u16 - 13)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// HID modifier bits for the modifiers held in the window.
pub fn mods_from_egui(m: Modifiers) -> u8 {
    (if m.ctrl { CTRL } else { 0 })
        | (if m.shift { SHIFT } else { 0 })
        | (if m.alt { ALT } else { 0 })
        | (if m.mac_cmd { WIN } else { 0 })
}

/// Label of a key by HID usage.
pub fn hid_name(hid: u8) -> String {
    match hid {
        0x04..=0x1D => ((b'A' + hid - 0x04) as char).to_string(),
        0x1E..=0x26 => ((b'1' + hid - 0x1E) as char).to_string(),
        0x27 => "0".into(),
        0x3A..=0x45 => format!("F{}", hid - 0x3A + 1),
        0x68..=0x73 => format!("F{}", hid - 0x68 + 13),
        _ => match NAMED.iter().find(|(_, _, h, _)| *h == hid) {
            Some((_, label, ..)) => (*label).to_owned(),
            None => format!("Key {hid:#04x}"),
        },
    }
}

/// Label of a key by virtual-key code.
pub fn vk_name(vk: u16) -> String {
    match vk {
        VK_CONTROL => "Ctrl".into(),
        VK_SHIFT => "Shift".into(),
        VK_ALT => "Alt".into(),
        VK_WIN => "Win".into(),
        0x41..=0x5A | 0x30..=0x39 => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        _ => match NAMED.iter().find(|(_, _, _, v)| *v == vk) {
            Some((_, label, ..)) => (*label).to_owned(),
            None => format!("Key {vk:#04x}"),
        },
    }
}

/// "Ctrl + Shift + C" for a HID modifier mask and key.
pub fn combo_name(mods: u8, hid: u8) -> String {
    let mut parts = Vec::new();
    for (bit, label) in [(CTRL, "Ctrl"), (SHIFT, "Shift"), (ALT, "Alt"), (WIN, "Win")] {
        if mods & bit != 0 {
            parts.push(label.to_owned());
        }
    }
    parts.push(hid_name(hid));
    parts.join(" + ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_digits_and_function_keys_map() {
        assert_eq!(from_egui(Key::A), Some((0x04, 0x41)));
        assert_eq!(from_egui(Key::Z), Some((0x1D, 0x5A)));
        assert_eq!(from_egui(Key::Num0), Some((0x27, 0x30)));
        assert_eq!(from_egui(Key::Num1), Some((0x1E, 0x31)));
        assert_eq!(from_egui(Key::F1), Some((0x3A, 0x70)));
        assert_eq!(from_egui(Key::F13), Some((0x68, 0x7C)));
        assert_eq!(from_egui(Key::F24), Some((0x73, 0x87)));
        assert_eq!(from_egui(Key::Enter), Some((0x28, 0x0D)));
        assert_eq!(combo_name(CTRL | SHIFT, 0x06), "Ctrl + Shift + C");
        assert_eq!(hid_name(0x68), "F13");
        assert_eq!(vk_name(0x7C), "F13");
    }
}
