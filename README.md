# OpenDriver

A small, vendor-free settings app for input devices on Windows. The first
supported device is the **Razer Pro Click V2** (2.4 GHz dongle or cable).

One window, no account, no telemetry, no installer. Device settings and button
binds are written into the device's own memory. Nothing runs in the background
unless you switch the helper on.

## What it does

- **Settings**: DPI (with separate X/Y), DPI stages, polling rate, sleep
  timer, low-battery level, lighting.
- **Buttons**: rebind all nine inputs on two layers (normal and shift) to
  mouse functions, key combinations, media keys, DPI functions, DPI clutch,
  rapid fire, double click or a macro. A blueprint model of the mouse is
  linked to the list.
- **Profiles**: named sets of everything above, kept per device.
- **Macros**: key sequences, text snippets, or "open a program/file/URL".
- **Per-app profiles**: switch profile when a given app comes to the front.

Macros and per-app profiles need the optional background helper
(`opendriver.exe --background`). It is off until you allow it in the app, and
it sleeps until a macro button is pressed or another app comes to the front.

## Build and run

Needs Rust (stable, MSVC toolchain).

```
cargo build --release
target\release\opendriver.exe
```

`opendriver.exe --demo` shows the interface with sample data and touches no
hardware, files or helper.

## Tests

```
cargo test
```

Two more tests talk to a real, awake mouse. They change settings and put them
back, also when they fail:

```
set OPENDRIVER_EXE=target\release\opendriver.exe
cargo test -- --ignored --test-threads=1
```

## Where things are

| File | What |
|---|---|
| `src/hid.rs` | Windows HID access (feature reports) |
| `src/razer.rs` | Razer's configuration protocol, settings, binds, device worker |
| `src/devices.rs` | Catalogue of supported devices |
| `src/profiles.rs`, `src/config.rs` | Profile and app configuration files |
| `src/background.rs`, `src/apps.rs` | The optional helper and foreground-app detection |
| `src/model.rs` | The blueprint mouse model |
| `src/page.rs`, `src/pages.rs`, `src/ui.rs`, `src/main.rs` | The window |
| `tools/razerctl.py` | The original command-line probe (Python, no packages) |

Configuration lives in `%APPDATA%\OpenDriver`; set `OPENDRIVER_HOME` to keep it
elsewhere.

## Status

- Reading and writing settings and binds is verified on a real Pro Click V2 by
  reading every value back.
- What each bind does when the button is pressed has not been verified: the
  bind encodings follow the protocol as understood from the OpenRazer project
  and from probing the device, not a published specification.
- The mouse model is drawn from the published dimensions and product photos,
  not from the maker's CAD data.

Not affiliated with Razer. Protocol knowledge comes from the
[OpenRazer](https://github.com/openrazer/openrazer) project.
