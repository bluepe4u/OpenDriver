# OpenDriver

A small, vendor-free settings app for Razer mice on Windows.

One window, no account, no telemetry, no installer. Device settings and button
binds are written into the device's own memory. Nothing runs in the background
unless you switch the helper on.

## What it does

- **Settings**: DPI (with separate X/Y), DPI stages, polling rate, sleep
  timer, low-battery level, lighting. What a given mouse lacks is left out.
- **Buttons** (Pro Click V2): rebind all nine inputs on two layers (normal and
  shift) to mouse functions, key combinations, media keys, DPI functions, DPI
  clutch, rapid fire, double click or a macro.
- **Profiles**: named sets of everything above, kept per device.
- **Undo, redo, revert**: every change made in the window can be stepped back
  (Ctrl+Z / Ctrl+Y), and Revert puts the device back to how it was found.
- **Share codes**: a profile as one line of text to send to someone, and a
  field to import one.
- **Command line**: the same settings for scripts and macro pads (see below).
- **Macros**: key sequences, text snippets, or "open a program/file/URL".
- **Per-app profiles**: switch profile when a given app comes to the front.

Macros and per-app profiles need the optional background helper
(`opendriver.exe --background`). It is off until you allow it in the app, and
it sleeps until a macro button is pressed or another app comes to the front.

## Supported devices

| Device | Status |
|---|---|
| Razer Pro Click V2 | Tested on hardware, including button binds |
| Razer DeathAdder V3 Pro, Viper V3 Pro, Viper V2 Pro, Basilisk V3, Basilisk V3 Pro, DeathAdder V2, DeathAdder Essential (2021), Viper Ultimate, Viper Mini, Cobra Pro | Untested: settings only |

The untested entries use the USB ids and DPI limits published by the
[OpenRazer](https://github.com/openrazer/openrazer) project. Everything else
(protocol variant, battery, sleep timer, DPI stages, lighting zones) is asked
of the device when it connects, and the code paths are exercised against a
simulated mouse in the tests. Nobody has run them on the real hardware yet.
Button binds stay off for these models: the bind commands are not in
OpenRazer's data and a wrong one could leave a mouse without its left click.

Polling rates above 1000 Hz and Bluetooth are not supported.

## Command line

```
opendriver list                      connected devices
opendriver get                       current settings
opendriver set dpi 1600              sensitivity (add a second number for Y)
opendriver set stage 2               switch to DPI stage 2
opendriver set stages 400 800 1600   replace the DPI stages (400 or 400x300 each)
opendriver set poll 1000             polling rate
opendriver set sleep 300             sleep timer in seconds
opendriver set low-battery 20        low-battery level in percent
opendriver set brightness 40         lighting brightness
opendriver set light static ff8800   off | static | breathe | spectrum | wave
opendriver profiles                  saved profiles
opendriver profile Work              apply a saved profile
```

Add `--device <name>` when several devices are connected. Exit code 0 means
done, 1 that the device could not do it (asleep, unplugged, unsupported), 2
that the command was not understood.

## Build and run

Needs Rust (stable, MSVC toolchain).

```
cargo build --release
target\release\opendriver.exe
```

`opendriver.exe --demo` shows the interface with two sample devices and
touches no hardware, files or helper. `--bench` (with `--demo`) draws every
page flat out and writes the frame time per page to the error stream.

## Tests

```
cargo test
```

These run without hardware; the device layer is tested against a simulated
mouse that checks every packet's checksum and protocol variant.

Two more tests talk to a real, awake Pro Click V2. They change settings and
put them back, also when they fail:

```
set OPENDRIVER_EXE=target\release\opendriver.exe
cargo test -- --ignored --test-threads=1
```

## Where things are

| File | What |
|---|---|
| `src/hid.rs` | Windows HID access (feature reports) |
| `src/razer.rs` | Razer's configuration protocol, the device worker, the simulated mouse |
| `src/devices.rs` | Catalogue of supported devices |
| `src/profiles.rs`, `src/config.rs` | Profiles, share codes and app configuration files |
| `src/cli.rs` | The command line |
| `src/background.rs`, `src/apps.rs` | The optional helper and foreground-app detection |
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

Not affiliated with Razer. Protocol knowledge comes from the
[OpenRazer](https://github.com/openrazer/openrazer) project.

## Licence

MIT, see [LICENSE](LICENSE).
