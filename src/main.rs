//! OpenDriver - a small, vendor-free settings app for input devices.
//!
//! One window, no account, no telemetry. Device settings and button binds are
//! written straight into the device's own memory. Nothing runs in the
//! background unless the user switches the helper on (see `background.rs`).
//!
//! The same program is also the command line (`opendriver get`, see `cli.rs`)
//! and the optional helper (`opendriver --background`).

#![windows_subsystem = "windows"]

mod apps;
mod background;
mod cli;
mod config;
mod devices;
mod hid;
mod keys;
mod page;
mod pages;
mod profiles;
mod razer;
mod ui;

use std::time::Instant;

use eframe::egui::{
    self, Align2, CursorIcon, PointerButton, Rect, ResizeDirection, Sense, Stroke, StrokeKind, UiBuilder,
    ViewportCommand, pos2, vec2,
};

use page::{Device, Source};
use pages::Shared;
use razer::Link;
use ui::{Palette, mono, regular};

const HEADER_HEIGHT: f32 = 54.0;
const SIDEBAR_WIDTH: f32 = 232.0;
const WINDOW_BUTTON: f32 = 46.0;
/// Widest the page content gets, however wide the window is.
const CONTENT_MAX: f32 = 1160.0;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    // The helper is this same program without a window.
    if flag("--background") {
        background::run();
        return Ok(());
    }
    // So is the command line: it answers on the console it was started from.
    if args.first().is_some_and(|word| cli::COMMANDS.contains(&word.as_str())) {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        let (text, code) = cli::run(&args);
        print!("{text}");
        std::process::exit(code);
    }

    // `--demo` shows sample data without touching hardware, files or the helper.
    let demo = flag("--demo");
    // `--bench` draws a few hundred frames flat out and reports how long one takes.
    let bench = flag("--bench").then(Bench::default);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenDriver")
            .with_inner_size([1080.0, 700.0])
            .with_min_inner_size([900.0, 540.0])
            .with_decorations(false)
            .with_icon(ui::icon()),
        ..Default::default()
    };
    eframe::run_native("OpenDriver", options, Box::new(move |cc| Ok(Box::new(App::new(cc, demo, bench)))))
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Device(usize),
    Macros,
    Background,
}

/// Frame timing for `--bench`.
#[derive(Default)]
struct Bench {
    frames: u32,
    /// Seconds spent building and painting, per page.
    spent: [f32; 4],
    counted: [u32; 4],
    started: Option<Instant>,
}

struct App {
    devices: Vec<Device>,
    shared: Shared,
    page: Page,
    rounded: bool,
    /// Whether the window had the focus on the previous frame.
    focused: bool,
    bench: Option<Bench>,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, demo: bool, bench: Option<Bench>) -> Self {
        let ctx = &cc.egui_ctx;
        ui::install(ctx);
        // The app follows the system theme; these force one for testing.
        if std::env::args().any(|a| a == "--light") {
            ctx.set_theme(egui::Theme::Light);
        } else if std::env::args().any(|a| a == "--dark") {
            ctx.set_theme(egui::Theme::Dark);
        }
        let devices = if demo {
            // Two sample devices: the tested wireless one and an untested wired
            // one. `--none` shows the window with nothing plugged in.
            let none = std::env::args().any(|a| a == "--none");
            let shown = if none { [""; 2] } else { ["razer-pro-click-v2", "razer-deathadder-essential"] };
            devices::MODELS
                .iter()
                .enumerate()
                .map(|(i, model)| {
                    Device::new(model, i, if shown.contains(&model.id) { Source::Demo } else { Source::Absent })
                })
                .collect()
        } else {
            let repaint = ctx.clone();
            let hub = razer::spawn(devices::MODELS, move || repaint.request_repaint());
            devices::MODELS
                .iter()
                .enumerate()
                .map(|(i, model)| Device::new(model, i, Source::Live(hub.clone())))
                .collect()
        };
        App { devices, shared: Shared::new(demo), page: Page::Device(0), rounded: false, focused: true, bench }
    }

    /// Keep the page on a device that is actually there.
    fn follow_devices(&mut self) {
        if let Page::Device(i) = self.page
            && !self.devices[i].present()
            && let Some(first) = self.devices.iter().position(Device::present)
        {
            self.page = Page::Device(first);
        }
    }

    fn any_device(&self) -> bool {
        self.devices.iter().any(Device::present)
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if !self.rounded {
            round_corners(frame);
            self.rounded = true;
        }
        let p = ui::palette(ui.visuals().dark_mode);
        let pointer_down = ui.input(|i| i.pointer.any_down());
        // Coming back to the window: the helper may have switched profiles
        // meanwhile, so read the devices again.
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
        if focused && !self.focused {
            self.devices.iter_mut().for_each(Device::reload);
        }
        self.focused = focused;
        for device in &mut self.devices {
            device.sync(pointer_down);
        }
        self.follow_devices();
        self.shared.tick();
        self.run_bench(ui.ctx(), frame);

        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.bg)).show(ui, |ui| {
            // The sidebar runs the full height; the header belongs to the page.
            let full = ui.max_rect();
            let (side, rest) = full.split_left_right_at_x(full.left() + SIDEBAR_WIDTH);
            let (header, main) = rest.split_top_bottom_at_y(rest.top() + HEADER_HEIGHT);
            ui.painter().rect_filled(side, 0, p.card);
            ui.painter().line_segment([side.right_top(), side.right_bottom()], Stroke::new(1.0, p.line));
            ui.painter().line_segment([header.left_bottom(), header.right_bottom()], Stroke::new(1.0, p.line));

            self.header(ui, &p, full, header);
            let list = Rect::from_min_max(side.min + vec2(12.0, HEADER_HEIGHT), side.max - vec2(12.0, 0.0));
            ui.scope_builder(UiBuilder::new().max_rect(list), |ui| self.sidebar(ui, &p));

            let content = Rect::from_min_max(main.min + vec2(22.0, 1.0), main.max - vec2(8.0, 0.0));
            ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    // Room for the scroll bar, so cards keep an even margin,
                    // and a limit, so nothing stretches thin on a very wide window.
                    ui.set_max_width((ui.available_width() - 14.0).min(CONTENT_MAX));
                    match self.page {
                        Page::Device(_) if !self.any_device() => no_device(ui, &p),
                        Page::Device(i) => self.devices[i].page(ui, &p, &mut self.shared),
                        Page::Macros => pages::macros_page(ui, &p, &mut self.shared),
                        Page::Background => pages::background_page(ui, &p, &mut self.shared),
                    }
                    ui.add_space(8.0);
                });
            });

            resize_handles(ui, full);
        });

        pages::background_dialog(ui.ctx(), &p, &mut self.shared);
        for device in &mut self.devices {
            device.flush(ui.ctx());
        }
    }
}

impl App {
    /// `--bench`: draw each page flat out for a while, then write the average
    /// frame time per page to the error stream and close.
    fn run_bench(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        const WARM_UP: u32 = 30;
        const PER_PAGE: u32 = 150;
        let Some(bench) = &mut self.bench else { return };
        let start = *bench.started.get_or_insert_with(Instant::now);
        let stage = (bench.frames.saturating_sub(WARM_UP) / PER_PAGE) as usize;
        if bench.frames >= WARM_UP
            && stage < 4
            && let Some(cost) = frame.info().cpu_usage
        {
            bench.spent[stage] += cost;
            bench.counted[stage] += 1;
        }
        bench.frames += 1;
        match stage {
            0 => self.page = Page::Device(0),
            1 => {
                self.page = Page::Device(0);
                self.devices[0].show_tab(1);
            }
            2 => self.page = Page::Macros,
            3 => self.page = Page::Background,
            _ => {
                let names = ["settings", "buttons", "macros", "background"];
                let mut report = format!("startup to first frame: {:.0} ms\n", 0.0);
                report.clear();
                for (k, name) in names.iter().enumerate() {
                    let average = bench.spent[k] / bench.counted[k].max(1) as f32 * 1000.0;
                    report += &format!("{name}: {average:.2} ms per frame over {} frames\n", bench.counted[k]);
                }
                report += &format!("whole run: {:.1} s for {} frames\n", start.elapsed().as_secs_f32(), bench.frames);
                eprint!("{report}");
                ctx.send_viewport_cmd(ViewportCommand::Close);
                self.bench = None;
                return;
            }
        }
        ctx.request_repaint();
    }

    /// The top strip of the window: it is the title bar (drag, window
    /// buttons) and the page's own header (title, status) at once.
    fn header(&mut self, ui: &mut egui::Ui, p: &Palette, full: Rect, header: Rect) {
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let ctx = ui.ctx().clone();
        let buttons_left = full.right() - WINDOW_BUTTON * 3.0;
        let y = header.center().y;

        let drag = Rect::from_min_max(full.min, pos2(buttons_left, header.bottom()));
        let resp = ui.interact(drag, ui.make_persistent_id("title-bar"), Sense::click_and_drag());
        if resp.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if resp.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        // Brand, above the sidebar.
        ui::logo(ui.painter(), pos2(full.left() + 28.0, y), p);
        ui::paint_caps(ui.painter(), pos2(full.left() + 46.0, y), Align2::LEFT_CENTER, "OpenDriver", 12.0, p.text);

        // Page title.
        let no_device = !self.any_device();
        let title = match self.page {
            Page::Device(_) if no_device => "Devices".to_owned(),
            Page::Device(i) => self.devices[i].title(),
            Page::Macros => "Macros".to_owned(),
            Page::Background => "Background".to_owned(),
        };
        ui.painter().text(pos2(header.left() + 22.0, y - 1.0), Align2::LEFT_CENTER, title, ui::title(22.0), p.text);

        // Page status, read right to left up to the window buttons.
        let painter = ui.painter();
        let mut x = buttons_left - 14.0;
        let (dot, status) = match self.page {
            Page::Device(_) if no_device => (Some(p.muted), "None connected".to_owned()),
            Page::Device(i) => {
                let device = &self.devices[i];
                if device.snap.link == Link::Online
                    && let Some((level, charging)) = device.snap.battery
                {
                    let glyph = Rect::from_min_size(pos2(x - 27.0, y - 6.5), vec2(27.0, 13.0));
                    ui::paint_battery(painter, glyph, p, level, charging);
                    let label = format!("{level}%");
                    let drawn =
                        painter.text(pos2(glyph.left() - 8.0, y), Align2::RIGHT_CENTER, label, mono(12.5), p.text);
                    x = drawn.left() - 18.0;
                }
                let (color, words) = device.link_status(p);
                (Some(color), words.to_owned())
            }
            Page::Macros => (None, format!("{} of {} slots", self.shared.config.macros.len(), config::MAX_MACROS)),
            Page::Background => match (self.shared.config.background, self.shared.helper_running) {
                (false, _) => (Some(p.muted), "Off".to_owned()),
                (true, true) => (Some(p.ok), "Running".to_owned()),
                (true, false) => (Some(p.warn), "Not running".to_owned()),
            },
        };
        let drawn = ui::paint_caps(painter, pos2(x, y), Align2::RIGHT_CENTER, &status, 11.0, p.muted);
        if let Some(color) = dot {
            painter.circle_filled(pos2(drawn.left() - 10.0, y), 3.5, color);
        }

        for (i, kind) in ["minimize", "maximize", "close"].into_iter().enumerate() {
            let button = Rect::from_min_size(
                pos2(buttons_left + WINDOW_BUTTON * i as f32, full.top()),
                vec2(WINDOW_BUTTON, HEADER_HEIGHT),
            );
            let resp = ui.interact(button, ui.make_persistent_id(("window-button", i)), Sense::click());
            let closing = kind == "close";
            let mut ink = p.muted;
            if resp.hovered() {
                ui.painter().rect_filled(button.shrink2(vec2(4.0, 11.0)), 8, if closing { p.danger } else { p.raised });
                ink = if closing { egui::Color32::WHITE } else { p.text };
            }
            let c = button.center();
            let stroke = Stroke::new(1.1, ink);
            let painter = ui.painter();
            match kind {
                "minimize" => {
                    painter.line_segment([c + vec2(-5.0, 0.5), c + vec2(5.0, 0.5)], stroke);
                }
                "maximize" if maximized => {
                    let front = Rect::from_min_size(c + vec2(-5.0, -3.0), vec2(8.0, 8.0));
                    painter.rect_stroke(front.translate(vec2(2.0, -2.0)), 1, stroke, StrokeKind::Middle);
                    painter.rect_filled(front, 1, if resp.hovered() { p.raised } else { p.bg });
                    painter.rect_stroke(front, 1, stroke, StrokeKind::Middle);
                }
                "maximize" => {
                    painter.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0)), 1, stroke, StrokeKind::Middle);
                }
                _ => {
                    painter.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], stroke);
                    painter.line_segment([c + vec2(5.0, -5.0), c + vec2(-5.0, 5.0)], stroke);
                }
            }
            if resp.clicked() {
                ctx.send_viewport_cmd(match kind {
                    "minimize" => ViewportCommand::Minimized(true),
                    "maximize" => ViewportCommand::Maximized(!maximized),
                    _ => ViewportCommand::Close,
                });
            }
        }
    }

    /// The devices that are plugged in, then the app-wide pages.
    fn sidebar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let bottom = ui.max_rect().bottom();
        let heading = |ui: &mut egui::Ui, label: &str| {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui::caps(ui, label, p.muted);
            });
            ui.add_space(2.0);
        };

        ui.add_space(6.0);
        heading(ui, "Devices");
        let mut any = false;
        for (i, device) in self.devices.iter().enumerate().filter(|(_, device)| device.present()) {
            any = true;
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            if self.page == Page::Device(i) {
                ui.painter().rect_filled(rect, 10, p.raised);
            } else if resp.hovered() {
                ui.painter().rect_filled(rect, 10, p.well);
            }
            let online = device.snap.link == Link::Online;
            let y = rect.center().y;
            ui::mouse_glyph(ui.painter(), pos2(rect.left() + 22.0, y), if online { p.text } else { p.muted });
            let painter = ui.painter();
            painter.text(
                pos2(rect.left() + 44.0, y - 9.0),
                Align2::LEFT_CENTER,
                device.model.name,
                regular(15.0),
                p.text,
            );
            painter.text(pos2(rect.left() + 44.0, y + 10.0), Align2::LEFT_CENTER, device.status(), mono(11.0), p.muted);
            let dot = if online { p.ok } else { p.warn };
            painter.circle_filled(pos2(rect.right() - 14.0, y), 3.5, dot);
            if resp.clicked() {
                self.page = Page::Device(i);
            }
        }
        if !any {
            let on_devices = matches!(self.page, Page::Device(_));
            if ui::nav_item(ui, p, "None connected", on_devices, None) {
                self.page = Page::Device(0);
            }
        }

        ui.add_space(18.0);
        heading(ui, "App");
        ui.spacing_mut().item_spacing.y = 2.0;
        if ui::nav_item(ui, p, "Macros", self.page == Page::Macros, None) {
            self.page = Page::Macros;
        }
        // The dot shows at a glance whether anything is running in the background.
        let badge = match (self.shared.config.background, self.shared.helper_running) {
            (false, _) => None,
            (true, true) => Some(p.ok),
            (true, false) => Some(p.warn),
        };
        if ui::nav_item(ui, p, "Background", self.page == Page::Background, badge) {
            self.page = Page::Background;
        }

        let version = concat!("v", env!("CARGO_PKG_VERSION"));
        ui::paint_caps(
            ui.painter(),
            pos2(ui.max_rect().left() + 10.0, bottom - 18.0),
            Align2::LEFT_CENTER,
            version,
            10.5,
            p.muted,
        );
    }
}

/// What the device page shows while nothing is plugged in: what to do, and
/// which devices are known.
fn no_device(ui: &mut egui::Ui, p: &Palette) {
    ui.add_space(16.0);
    ui::text(
        ui,
        "Plug in a supported mouse by its USB dongle or cable. It appears here by itself.",
        regular(14.0),
        p.muted,
    );
    ui.add_space(6.0);
    ui::card(ui, p, "Supported devices", |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for model in devices::MODELS {
            let note = if model.tested { "Tested on hardware" } else { "From OpenRazer's data, untested" };
            ui::row(ui, p, &format!("{} {}", model.maker, model.name), note);
        }
        ui.add_space(4.0);
    });
}

/// Edges and corners that resize the window, since it has no native frame.
fn resize_handles(ui: &mut egui::Ui, full: Rect) {
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    use CursorIcon as C;
    use ResizeDirection as D;
    const EDGE: f32 = 4.0;
    const CORNER: f32 = 10.0;
    let (l, r, t, b) = (full.left(), full.right(), full.top(), full.bottom());
    let zones = [
        (D::North, C::ResizeVertical, Rect::from_min_max(pos2(l, t), pos2(r, t + EDGE))),
        (D::South, C::ResizeVertical, Rect::from_min_max(pos2(l, b - EDGE), pos2(r, b))),
        (D::West, C::ResizeHorizontal, Rect::from_min_max(pos2(l, t), pos2(l + EDGE, b))),
        (D::East, C::ResizeHorizontal, Rect::from_min_max(pos2(r - EDGE, t), pos2(r, b))),
        (D::NorthWest, C::ResizeNwSe, Rect::from_min_max(pos2(l, t), pos2(l + CORNER, t + CORNER))),
        (D::NorthEast, C::ResizeNeSw, Rect::from_min_max(pos2(r - CORNER, t), pos2(r, t + CORNER))),
        (D::SouthWest, C::ResizeNeSw, Rect::from_min_max(pos2(l, b - CORNER), pos2(l + CORNER, b))),
        (D::SouthEast, C::ResizeNwSe, Rect::from_min_max(pos2(r - CORNER, b - CORNER), pos2(r, b))),
    ];
    let pressed = ui.input(|i| i.pointer.primary_pressed());
    for (i, (direction, cursor, rect)) in zones.into_iter().enumerate() {
        let resp = ui.interact(rect, ui.make_persistent_id(("resize", i)), Sense::drag()).on_hover_cursor(cursor);
        if resp.hovered() && pressed {
            ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}

/// Ask Windows 11 for rounded window corners, which borderless windows do
/// not get by default.
fn round_corners(frame: &eframe::Frame) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    let Ok(handle) = frame.window_handle() else { return };
    if let RawWindowHandle::Win32(window) = handle.as_raw() {
        let preference = DWMWCP_ROUND;
        unsafe {
            DwmSetWindowAttribute(
                window.hwnd.get() as _,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &preference as *const _ as *const _,
                size_of_val(&preference) as u32,
            );
        }
    }
}
