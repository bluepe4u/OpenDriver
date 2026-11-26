//! The optional background helper: `opendriver.exe --background`.
//!
//! It exists only for features that must work while the window is closed -
//! macros, per-app profiles, and optionally a low-battery warning - and only
//! runs after the user has agreed to it in the app.
//!
//! It is built to cost nothing while idle: no window toolkit, no polling, no
//! input hooks. Everything arrives as a message, so the single thread sleeps
//! inside `GetMessageW` until there is something to do:
//!
//! - macro buttons are global hotkeys (the device sends F13..F24);
//! - per-app profiles are driven by Windows' own "foreground window changed"
//!   event, and a switch writes only the settings that differ;
//! - the battery check, if enabled, is one timer tick every ten minutes.

use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, RegisterHotKey, SendInput, UnregisterHotKey,
};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
    ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, EVENT_SYSTEM_FOREGROUND, FindWindowW, GetCursorPos, GetMessageW, KillTimer, MF_STRING, MSG,
    PostMessageW, PostQuitMessage, RegisterClassW, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, TPM_RIGHTBUTTON,
    TrackPopupMenu, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY,
    WM_HOTKEY, WM_LBUTTONDBLCLK, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
};

use crate::apps;
use crate::config::{Action, Config, MAX_MACROS, Step};
use crate::devices::MODELS;
use crate::profiles::{self, Profile};
use crate::razer::{Fault, Mouse, Settings};

const CLASS: &str = "OpenDriverHelper";
const WM_RELOAD: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_SWITCHED: u32 = WM_APP + 3;
const TIMER_BATTERY: usize = 1;
/// Fires shortly after the foreground window changed, so a burst of
/// changes (Alt+Tab) is handled once.
const TIMER_SWITCH: usize = 2;
/// Fires to try again after a device did not answer (asleep).
const TIMER_RETRY: usize = 3;
const SWITCH_SETTLE_MS: u32 = 250;
const BATTERY_PERIOD_MS: u32 = 10 * 60 * 1000;
const MENU_OPEN: usize = 1;
const MENU_QUIT: usize = 2;
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

fn wide(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text).encode_wide().chain(Some(0)).collect()
}

// ---------------------------------------------------------------------------
// Controls used by the app window
// ---------------------------------------------------------------------------

fn window() -> Option<HWND> {
    let hwnd = unsafe { FindWindowW(wide(CLASS).as_ptr(), null()) };
    (!hwnd.is_null()).then_some(hwnd)
}

pub fn running() -> bool {
    window().is_some()
}

/// Start the helper as its own process, detached from this one.
pub fn start() {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    if running() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg("--background").creation_flags(DETACHED_PROCESS).spawn();
    }
}

pub fn stop() {
    if let Some(hwnd) = window() {
        unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
    }
}

/// Tell a running helper that the configuration file changed.
pub fn reload() {
    if let Some(hwnd) = window() {
        unsafe { PostMessageW(hwnd, WM_RELOAD, 0, 0) };
    }
}

/// Add or remove the helper from the user's Windows start-up programs.
pub fn set_autostart(on: bool) {
    let (key, name) = (wide(RUN_KEY), wide("OpenDriver"));
    unsafe {
        if on {
            let Ok(exe) = std::env::current_exe() else { return };
            let command = wide(&format!("\"{}\" --background", exe.display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                command.as_ptr() as *const _,
                (command.len() * 2) as u32,
            );
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
        }
    }
}

// ---------------------------------------------------------------------------
// The helper process
// ---------------------------------------------------------------------------

struct State {
    config: Config,
    /// Hotkey ids currently registered.
    hotkeys: Vec<i32>,
    /// A low-battery warning was already shown for this discharge.
    warned: bool,
    /// Handle of the foreground-window event subscription, or 0.
    hook: usize,
    /// Saved profiles per catalogue device.
    profiles: Vec<Vec<Profile>>,
    /// Per catalogue device: the profile this helper last put it on.
    applied: Vec<Option<(String, Settings)>>,
    /// Current wait before retrying a device that did not answer.
    retry_ms: u32,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// The helper window, for callbacks that are not handed it.
static WINDOW: AtomicUsize = AtomicUsize::new(0);
/// A profile switch is being written on its own thread.
static SWITCHING: AtomicBool = AtomicBool::new(false);
static BUSY: [AtomicBool; MAX_MACROS + 1] = [const { AtomicBool::new(false) }; MAX_MACROS + 1];

/// Run the helper until it is told to quit. Returns at once when the user
/// has not enabled background work or another helper is already running.
pub fn run() {
    let config = Config::load();
    if !config.background || running() {
        return;
    }
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide(CLASS);
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = instance;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        // A hidden top-level window: it receives hotkeys, the tray icon's
        // clicks and messages from the app, and is never shown.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        WINDOW.store(hwnd as usize, Ordering::Release);
        *STATE.lock().unwrap() = Some(State {
            config: Config::default(),
            hotkeys: Vec::new(),
            warned: false,
            hook: 0,
            profiles: Vec::new(),
            applied: vec![None; MODELS.len()],
            retry_ms: 0,
        });
        tray(hwnd, NIM_ADD, "OpenDriver helper", None);
        apply_config(hwnd, config);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
    }
}

/// Register the hotkeys and timer the configuration asks for.
unsafe fn apply_config(hwnd: HWND, config: Config) {
    if !config.background {
        unsafe { DestroyWindow(hwnd) };
        return;
    }
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    unsafe {
        for id in state.hotkeys.drain(..) {
            UnregisterHotKey(hwnd, id);
        }
        // The button may be pressed while Ctrl, Shift or Alt are held, so
        // every combination of those is registered for each macro key.
        for m in &config.macros {
            let vk = 0x7C + m.slot as u32 - 1; // VK_F13 ..
            for mask in 0..8i32 {
                let mods = (if mask & 1 != 0 { MOD_CONTROL } else { 0 })
                    | (if mask & 2 != 0 { MOD_SHIFT } else { 0 })
                    | (if mask & 4 != 0 { MOD_ALT } else { 0 })
                    | MOD_NOREPEAT;
                let id = m.slot as i32 * 8 + mask;
                if RegisterHotKey(hwnd, id, mods, vk) != 0 {
                    state.hotkeys.push(id);
                }
            }
        }
        if config.battery_alert {
            SetTimer(hwnd, TIMER_BATTERY, BATTERY_PERIOD_MS, None);
        } else {
            KillTimer(hwnd, TIMER_BATTERY);
        }
        // Follow the app in front only while the user has that switched on.
        if config.app_profiles && state.hook == 0 {
            state.hook = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                null_mut(),
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            ) as usize;
        } else if !config.app_profiles && state.hook != 0 {
            UnhookWinEvent(state.hook as HWINEVENTHOOK);
            state.hook = 0;
            KillTimer(hwnd, TIMER_SWITCH);
            KillTimer(hwnd, TIMER_RETRY);
        }
    }
    // Profiles may have been edited; what was applied before is still true.
    state.profiles = MODELS.iter().map(|model| profiles::load(model.id)).collect();
    let (check_now, follow) = (config.battery_alert, config.app_profiles);
    state.config = config;
    drop(guard);
    if check_now {
        check_battery(hwnd);
    }
    if follow {
        switch_profiles(hwnd);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            let slot = (wparam / 8) as u8;
            let action = STATE.lock().unwrap().as_ref().and_then(|s| s.config.macro_in(slot).map(|m| m.action.clone()));
            if let Some(action) = action {
                play(slot, action);
            }
            0
        }
        WM_RELOAD => {
            unsafe { apply_config(hwnd, Config::load()) };
            0
        }
        WM_TIMER => {
            match wparam {
                TIMER_BATTERY => check_battery(hwnd),
                TIMER_SWITCH | TIMER_RETRY => {
                    unsafe { KillTimer(hwnd, wparam) };
                    switch_profiles(hwnd);
                }
                _ => {}
            }
            0
        }
        WM_SWITCHED => {
            // A switch finished on its thread; wparam says whether every
            // device answered.
            let retry = {
                let mut guard = STATE.lock().unwrap();
                guard.as_mut().map(|state| {
                    state.retry_ms = if wparam != 0 { 0 } else { (state.retry_ms * 2).clamp(2_000, 30_000) };
                    state.retry_ms
                })
            };
            match retry {
                Some(0) => switch_profiles(hwnd), // the app in front may have changed meanwhile
                Some(wait) => unsafe {
                    SetTimer(hwnd, TIMER_RETRY, wait, None);
                },
                None => {}
            }
            0
        }
        WM_TRAY => {
            match lparam as u32 {
                WM_LBUTTONDBLCLK => open_app(),
                WM_RBUTTONUP => unsafe { tray_menu(hwnd) },
                _ => {}
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                MENU_OPEN => open_app(),
                MENU_QUIT => unsafe {
                    DestroyWindow(hwnd);
                },
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            tray(hwnd, NIM_DELETE, "", None);
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Windows calls this when another window comes to the front.
unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let window = WINDOW.load(Ordering::Acquire) as HWND;
    if !window.is_null() {
        unsafe { SetTimer(window, TIMER_SWITCH, SWITCH_SETTLE_MS, None) };
    }
}

/// With `OPENDRIVER_TRACE` set, note each decision in `helper.log`.
fn trace(line: &str) {
    use std::io::Write;
    if std::env::var_os("OPENDRIVER_TRACE").is_none() {
        return;
    }
    let Some(dir) = crate::config::home() else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("helper.log")) {
        let _ = writeln!(file, "{line}");
    }
}

/// Put each device on the profile its rules name for the app in front.
/// The device writes happen on a short-lived thread so that macro buttons
/// stay responsive; `WM_SWITCHED` reports back.
fn switch_profiles(hwnd: HWND) {
    let app = apps::foreground();
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    if !state.config.app_profiles {
        return;
    }
    // While OpenDriver's own window is in front the user is changing things
    // by hand: switch nothing, and forget what this helper last wrote.
    if app.as_deref() == Some(apps::own().as_str()) {
        state.applied.iter_mut().for_each(|applied| *applied = None);
        trace("front=opendriver (editing by hand; nothing switched)");
        return;
    }
    let mut jobs = Vec::new();
    for (i, model) in MODELS.iter().enumerate() {
        let Some(name) = state.config.target(model.id, app.as_deref()) else {
            trace(&format!("front={:?} device={} target=none", app.as_deref().unwrap_or("?"), model.id));
            continue;
        };
        let Some(profile) = state.profiles.get(i).and_then(|all| all.iter().find(|p| p.name == name)) else {
            trace(&format!(
                "front={:?} device={} target={name:?} (no such profile)",
                app.as_deref().unwrap_or("?"),
                model.id
            ));
            continue;
        };
        let current = matches!(&state.applied[i], Some((n, s)) if n == name && *s == profile.settings);
        trace(&format!(
            "front={:?} device={} target={name:?}{}",
            app.as_deref().unwrap_or("?"),
            model.id,
            if current { " (already on it)" } else { "" }
        ));
        if !current {
            jobs.push((i, profile.clone(), state.applied[i].as_ref().map(|(_, s)| s.clone())));
        }
    }
    drop(guard);
    if jobs.is_empty() || SWITCHING.swap(true, Ordering::AcqRel) {
        return;
    }
    let window = hwnd as usize;
    std::thread::spawn(move || {
        let mut all_answered = true;
        for (i, profile, previous) in jobs {
            let commands = profile.settings.commands_from(previous.as_ref());
            let written = Mouse::connect(&MODELS[i]).is_some_and(|mut mouse| {
                mouse.identify().is_ok()
                    && commands.iter().all(|cmd| !matches!(mouse.apply(cmd), Err(Fault::Asleep | Fault::Lost)))
            });
            trace(&format!(
                "device={} profile={:?} writes={} {}",
                MODELS[i].id,
                profile.name,
                commands.len(),
                if written { "applied" } else { "device did not answer; will retry" }
            ));
            if written {
                if let Some(state) = STATE.lock().unwrap().as_mut() {
                    state.applied[i] = Some((profile.name, profile.settings));
                }
            } else {
                all_answered = false;
            }
        }
        SWITCHING.store(false, Ordering::Release);
        unsafe { PostMessageW(window as HWND, WM_SWITCHED, all_answered as usize, 0) };
    });
}

fn open_app() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
}

unsafe fn tray_menu(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_STRING, MENU_OPEN, wide("Open OpenDriver").as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_QUIT, wide("Quit helper").as_ptr());
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // Required so the menu closes when the user clicks elsewhere.
        SetForegroundWindow(hwnd);
        TrackPopupMenu(menu, TPM_RIGHTBUTTON, at.x, at.y, 0, hwnd, null());
        DestroyMenu(menu);
    }
}

/// Add, update or remove the notification-area icon; `balloon` is an
/// optional (title, text) notification.
fn tray(hwnd: HWND, action: u32, tip: &str, balloon: Option<(&str, &str)>) {
    fn copy(text: &str, into: &mut [u16]) {
        let units: Vec<u16> = text.encode_utf16().take(into.len() - 1).collect();
        into[..units.len()].copy_from_slice(&units);
        into[units.len()] = 0;
    }
    unsafe {
        let mut data: NOTIFYICONDATAW = std::mem::zeroed();
        data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        data.hWnd = hwnd;
        data.uID = 1;
        if action != NIM_DELETE {
            data.uFlags = NIF_MESSAGE | NIF_TIP;
            data.uCallbackMessage = WM_TRAY;
            copy(tip, &mut data.szTip);
            if action == NIM_ADD {
                data.uFlags |= NIF_ICON;
                data.hIcon = tray_icon();
            }
            if let Some((title, text)) = balloon {
                data.uFlags |= NIF_INFO;
                copy(title, &mut data.szInfoTitle);
                copy(text, &mut data.szInfo);
            }
        }
        Shell_NotifyIconW(action, &data);
    }
}

/// The app's mark as a Windows icon.
unsafe fn tray_icon() -> windows_sys::Win32::UI::WindowsAndMessaging::HICON {
    let icon = crate::ui::icon();
    // CreateIcon wants BGRA and a (here unused) 1-bit mask.
    let bgra: Vec<u8> = icon.rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let mask = vec![0u8; (icon.width * icon.height / 8) as usize];
    unsafe {
        CreateIcon(GetModuleHandleW(null()), icon.width as i32, icon.height as i32, 1, 32, mask.as_ptr(), bgra.as_ptr())
    }
}

/// One battery read per device; warn once when it drops to the device's own
/// low-battery level. A sleeping device simply does not answer.
fn check_battery(hwnd: HWND) {
    let mut tip = String::from("OpenDriver helper");
    let mut low: Option<String> = None;
    let mut any_low = false;
    for model in MODELS {
        let Some(mut mouse) = Mouse::connect(model) else { continue };
        if mouse.identify().is_err() {
            continue; // asleep, or not one that answers
        }
        let (Ok(Some((level, charging))), Ok(Some(threshold))) = (mouse.battery(), mouse.low_battery()) else {
            continue; // no battery to watch
        };
        tip = format!("OpenDriver · {} {}%", model.name, level);
        if !charging && level <= threshold {
            any_low = true;
            low = Some(format!("{} is at {}%.", model.name, level));
        }
    }
    let mut guard = STATE.lock().unwrap();
    let Some(state) = guard.as_mut() else { return };
    let notify = any_low && !state.warned;
    state.warned = any_low;
    drop(guard);
    match (notify, &low) {
        (true, Some(text)) => tray(hwnd, NIM_MODIFY, &tip, Some(("Battery low", text))),
        _ => tray(hwnd, NIM_MODIFY, &tip, None),
    }
}

// ---------------------------------------------------------------------------
// Macro playback
// ---------------------------------------------------------------------------

fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    }
}

fn send(inputs: &[INPUT]) {
    if !inputs.is_empty() {
        unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    }
}

/// Run a macro on its own short-lived thread; pressing the button again
/// while it is still running does nothing.
fn play(slot: u8, action: Action) {
    let busy = &BUSY[slot as usize % (MAX_MACROS + 1)];
    if busy.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(move || {
        match action {
            Action::Keys { steps, delay } => {
                for step in steps {
                    match step {
                        Step::Down(vk) => send(&[key_input(vk, 0, 0)]),
                        Step::Up(vk) => send(&[key_input(vk, 0, KEYEVENTF_KEYUP)]),
                    }
                    if delay > 0 {
                        std::thread::sleep(Duration::from_millis(delay as u64));
                    }
                }
            }
            Action::Text(text) => {
                let mut inputs = Vec::new();
                for unit in text.replace("\r\n", "\n").encode_utf16() {
                    if unit == b'\n' as u16 {
                        inputs.push(key_input(0x0D, 0, 0));
                        inputs.push(key_input(0x0D, 0, KEYEVENTF_KEYUP));
                    } else {
                        inputs.push(key_input(0, unit, KEYEVENTF_UNICODE));
                        inputs.push(key_input(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                    }
                }
                send(&inputs);
            }
            Action::Launch(target) => unsafe {
                let target = target.trim();
                if !target.is_empty() {
                    ShellExecuteW(
                        null_mut(),
                        wide("open").as_ptr(),
                        wide(target).as_ptr(),
                        null(),
                        null(),
                        SW_SHOWNORMAL,
                    );
                }
            },
        }
        busy.store(false, Ordering::Release);
    });
}

/// End to end on real hardware: the helper process, the app that is really
/// in front, and the mouse actually changing profile and changing back.
/// Keep the same app in front while it runs (about ten seconds).
/// `OPENDRIVER_EXE=<built exe> cargo test -- --ignored --test-threads=1`
#[cfg(test)]
mod hardware {
    use super::*;
    use crate::config::Rule;
    use std::process::Command;
    use std::thread::sleep;
    use std::time::Instant;

    #[test]
    #[ignore = "needs a Pro Click V2 and OPENDRIVER_EXE"]
    fn helper_switches_profiles_with_the_app_in_front() {
        let exe = std::env::var("OPENDRIVER_EXE").expect("set OPENDRIVER_EXE to the built opendriver.exe");
        let model = &MODELS[0];
        let mut mouse = Mouse::connect(model).expect("no dongle or cable found");
        let started = Instant::now();
        while let Err(fault) = mouse.identify() {
            assert!(fault == Fault::Asleep && started.elapsed().as_secs() < 600, "mouse did not answer: {fault:?}");
            sleep(Duration::from_millis(400));
        }
        let before = mouse.settings(None).expect("could not read settings");
        let _restore = crate::razer::RestoreOnDrop { mouse: &mouse, settings: before.clone() };
        // The second profile differs in one harmless setting.
        let mut alt = before.clone();
        alt.poll = if before.poll == 125 { 500 } else { 125 };

        let home = std::env::temp_dir().join(format!("opendriver-test-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        unsafe {
            std::env::set_var("OPENDRIVER_HOME", &home);
            std::env::set_var("OPENDRIVER_TRACE", "1");
        }
        profiles::save(
            model.id,
            &[
                Profile { name: "Base".into(), settings: before.clone() },
                Profile { name: "Alt".into(), settings: alt.clone() },
            ],
        );
        // No focus is stolen: the rule is written for whatever app is in
        // front right now, and then taken away again.
        let front = apps::foreground().expect("no app in front");
        let config = |rules: Vec<Rule>| Config {
            background: true,
            app_profiles: true,
            rules,
            fallbacks: vec![(model.id.into(), "Base".into())],
            ..Config::default()
        };
        config(vec![Rule { device: model.id.into(), app: front.clone(), profile: "Alt".into() }]).save();

        let mut helper = Command::new(&exe).arg("--background").spawn().expect("helper did not start");
        sleep(Duration::from_secs(5)); // its first, full write: the rule's profile
        let with_app = mouse.settings(None);
        // Without the rule the same app falls back to "Base": a one-setting switch.
        config(Vec::new()).save();
        reload();
        sleep(Duration::from_secs(3));
        let without_app = mouse.settings(None);

        stop();
        sleep(Duration::from_secs(1));
        let _ = helper.kill();
        // Whatever happened, leave the mouse as it was found.
        for cmd in before.commands() {
            let _ = mouse.apply(&cmd);
        }
        println!("{}", std::fs::read_to_string(home.join("helper.log")).unwrap_or_default());
        let _ = std::fs::remove_dir_all(&home);

        assert_eq!(with_app.expect("mouse fell asleep"), alt, "the rule's profile was not applied");
        assert_eq!(without_app.expect("mouse fell asleep"), before, "the fallback profile was not applied");
        assert_eq!(mouse.settings(None).unwrap(), before, "original settings were not restored");
    }
}
