//! Redmi Buds control panel for Linux: window, tray, command line.

mod bt;
// shared with the Windows app
#[path = "../../src/protocol.rs"]
mod protocol;
mod service;
mod sock;
mod tray;

use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

use bt::{Cmd, Handle, Shared};
use protocol::*;

const USAGE: &str = "Redmi Buds control panel

Usage:
  redmibuds                 open the window (and tray icon)
  redmibuds --tray          start in the tray only
  redmibuds status [--json]
  redmibuds anc off|noise|transparency
  redmibuds eq standard|voice|bass|treble|volume|balanced|custom
  redmibuds find left|right|both|stop";

/// Requests from the tray and D-Bus to the main thread.
pub enum UiMsg {
    Open,
    Quit,
}

fn icon_rgba(size: u32) -> Vec<u8> {
    let mut px = vec![0u8; (size * size * 4) as usize];
    let s = size as f32 / 64.0;
    let blue = [0x3b, 0x82, 0xf6, 0xff];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 / s, y as f32 / s);
            let bud = |cx: f32| {
                let in_head = (fx - cx).powi(2) + (fy - 25.0).powi(2) <= 11.0f32.powi(2);
                let in_stem = (fx - cx).abs() <= 3.5 && (30.0..=56.0).contains(&fy);
                in_head || in_stem
            };
            if bud(17.0) || bud(47.0) {
                let i = ((y * size + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&blue);
            }
        }
    }
    px
}

// ------------------------------------------------------------------ window

struct App {
    state: Shared,
    buds: Handle,
    eq: Vec<i8>,
    eq_loaded: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, state: Shared, buds: Handle) -> Self {
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.text_styles.iter_mut().for_each(|(_, f)| f.size *= 1.1);
        });
        App { state, buds, eq: vec![0; EQ_BAND_FREQS.len()], eq_loaded: false }
    }
}

fn battery_cell(ui: &mut egui::Ui, label: &str, b: &Battery) {
    ui.vertical_centered(|ui| {
        ui.label(label);
        let frac = b.level.map(|l| l as f32 / 100.0).unwrap_or(0.0);
        let color = match b.level {
            Some(l) if l <= 20 => egui::Color32::from_rgb(0xdc, 0x26, 0x26),
            Some(_) => egui::Color32::from_rgb(0x22, 0xa0, 0x4b),
            None => egui::Color32::TRANSPARENT,
        };
        ui.add(egui::ProgressBar::new(frac).fill(color).desired_width(120.0));
        let text = match b.level {
            None => "--".to_string(),
            Some(l) => format!("{l}%{}", if b.charging { " ⚡" } else { "" }),
        };
        ui.label(text);
    });
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let s = self.state.lock().unwrap().clone();
        if !self.eq_loaded && s.eq_curve.len() == EQ_BAND_FREQS.len() {
            self.eq = s.eq_curve.clone();
            self.eq_loaded = true;
        }
        let connected = s.authenticated;

        egui::CentralPanel::default().show(root, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.heading(if s.name.is_empty() { "Redmi Buds" } else { &s.name });
            let mut status = s.status.clone();
            if connected && !s.firmware.is_empty() {
                status = format!("{status}  ·  firmware {}", s.firmware);
            }
            ui.weak(status);
            ui.add_space(6.0);

            ui.group(|ui| {
                ui.strong("Battery");
                ui.columns(3, |c| {
                    battery_cell(&mut c[0], "Left", &s.left);
                    battery_cell(&mut c[1], "Right", &s.right);
                    battery_cell(&mut c[2], "Case", &s.case);
                });
            });

            ui.add_enabled_ui(connected, |ui| {
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("Noise control");
                    ui.horizontal(|ui| {
                        for (name, code) in ANC_MODES {
                            if ui.radio(s.anc_mode == Some(code), name).clicked() {
                                self.buds.send(Cmd::Anc(code));
                            }
                        }
                    });
                });

                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("Equalizer");
                    ui.horizontal(|ui| {
                        ui.label("Preset");
                        let current = s.eq_preset.map(eq_name).unwrap_or_else(|| "?".into());
                        egui::ComboBox::from_id_salt("eq").selected_text(current).show_ui(ui, |ui| {
                            for (name, code) in EQ_PRESETS {
                                if ui.selectable_label(s.eq_preset == Some(code), name).clicked() {
                                    self.buds.send(Cmd::EqPreset(code));
                                }
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.columns(EQ_BAND_FREQS.len(), |cols| {
                        for (i, col) in cols.iter_mut().enumerate() {
                            col.vertical_centered(|ui| {
                                ui.spacing_mut().slider_width = 72.0;
                                ui.add(egui::Slider::new(&mut self.eq[i], -6..=6).vertical().show_value(true));
                                let f = EQ_BAND_FREQS[i];
                                ui.label(if f >= 1000 { format!("{}k", f / 1000) } else { f.to_string() });
                            });
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Apply custom EQ").clicked() {
                            self.buds.send(Cmd::CustomEq(self.eq.clone()));
                            self.buds.send(Cmd::EqPreset(0x0A));
                        }
                        if ui.button("Flat").clicked() {
                            self.eq.iter_mut().for_each(|v| *v = 0);
                        }
                    });
                });

                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    ui.strong("Find my buds");
                    ui.horizontal(|ui| {
                        for (label, t) in [("Ring both", Some(3)), ("Left", Some(1)), ("Right", Some(2)), ("Stop", None)] {
                            if ui.button(label).clicked() {
                                self.buds.send(Cmd::Find(t));
                            }
                        }
                    });
                });
            });
        });
            });
    }
}

/// Show the window until it is closed. Wayland cannot hide a window, so closing
/// to the tray really closes it and the tray opens a new one.
fn show_window(state: &Shared, buds: &Handle, slot: &CtxSlot) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Redmi Buds")
            .with_app_id("redmibuds")
            .with_inner_size([560.0, 530.0])
            .with_resizable(false)
            .with_icon(Arc::new(egui::IconData { rgba: icon_rgba(64), width: 64, height: 64 })),
        ..Default::default()
    };
    let (state, buds, ctx) = (state.clone(), buds.clone(), slot.clone());
    let result = eframe::run_native(
        "redmibuds",
        options,
        Box::new(move |cc| {
            *ctx.lock().unwrap() = Some(cc.egui_ctx.clone());
            Ok(Box::new(App::new(cc, state, buds)))
        }),
    );
    *slot.lock().unwrap() = None;
    result
}

type CtxSlot = Arc<Mutex<Option<egui::Context>>>;

// ------------------------------------------------------------------ CLI

fn print_status(json: &str) {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let text = |k: &str| v[k].as_str().unwrap_or("--").to_string();
    let bat = |k: &str| match v[k]["level"].as_u64() {
        Some(l) => format!("{l}%{}", if v[k]["charging"] == true { " (charging)" } else { "" }),
        None => "--".into(),
    };
    println!("Device    : {}", text("name"));
    println!("Status    : {}", text("status"));
    if v["connected"] == true {
        println!("Firmware  : {}", text("firmware"));
        println!("Battery   : L {}, R {}, case {}", bat("left"), bat("right"), bat("case"));
        println!("ANC mode  : {}", text("anc"));
        println!("EQ preset : {}", text("eq"));
        println!("EQ curve  : {}", v["eq_curve"]);
    }
}

fn run_cli(args: &[&str]) -> Result<(), String> {
    let status = args[0] == "status";
    let cmd = if status { None } else { Some(service::parse(args)?) };
    let show = |json: String| if args.contains(&"--json") { println!("{json}") } else { print_status(&json) };

    // The buds accept one control connection, so go through the running app if there is one.
    if let Some(app) = service::running() {
        return if status {
            app.call::<_, _, String>("Status", &()).map(show).map_err(|e| e.to_string())
        } else {
            app.call::<_, _, ()>("Run", &(args,)).map_err(|e| match e {
                zbus::Error::MethodError(_, Some(msg), _) => msg,
                e => e.to_string(),
            })
        };
    }

    let state = Shared::default();
    let buds = bt::start(state.clone(), Arc::new(|| {}));
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut basics_at = None;
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let s = state.lock().unwrap();
        let mut ready = s.authenticated;
        if status && ready {
            // the EQ curve arrives last, and some models may never send it
            ready = !s.firmware.is_empty() && s.eq_preset.is_some() && {
                let since = *basics_at.get_or_insert_with(Instant::now);
                !s.eq_curve.is_empty() || since.elapsed() > Duration::from_secs(2)
            };
        }
        if ready {
            break;
        }
        if s.status.starts_with("Not connected") || Instant::now() > deadline {
            if status && args.contains(&"--json") {
                println!("{}", service::status_json(&s));
            }
            return Err(s.status.clone());
        }
    }
    match cmd {
        Some(c) => buds.send(c),
        None => show(service::status_json(&state.lock().unwrap())),
    }
    std::thread::sleep(Duration::from_millis(400)); // let the command go out
    buds.send(Cmd::Quit);
    std::thread::sleep(Duration::from_millis(100));
    Ok(())
}

// ------------------------------------------------------------------ main

fn run_app(tray_only: bool) -> Result<(), String> {
    if let Some(app) = service::running() {
        return if tray_only { Ok(()) } else { app.call("Open", &()).map_err(|e| e.to_string()) };
    }

    let (ui_tx, ui_rx) = channel();
    let state = Shared::default();
    let slot = CtxSlot::default();
    let tray_slot: Arc<Mutex<Option<ksni::blocking::Handle<tray::Tray>>>> = Arc::default();
    let (changed_tx, changed_rx) = channel::<()>();
    let buds = bt::start(state.clone(), {
        let slot = slot.clone();
        let changed_tx = Mutex::new(changed_tx);
        Arc::new(move || {
            let _ = changed_tx.lock().unwrap().send(());
            if let Some(c) = slot.lock().unwrap().as_ref() {
                c.request_repaint();
            }
        })
    });
    let _bus = service::serve(service::Service { state: state.clone(), buds: buds.clone(), ui: ui_tx.clone() })
        .map_err(|e| format!("could not start the D-Bus service: {e}"))?;

    match tray::start(buds.clone(), ui_tx.clone()) {
        Ok(h) => *tray_slot.lock().unwrap() = Some(h),
        Err(e) => eprintln!("No tray icon ({e}); closing the window will quit."),
    }
    let has_tray = tray_slot.lock().unwrap().is_some();

    // Tray updates get their own thread so they never hold up Bluetooth.
    {
        let state = state.clone();
        std::thread::spawn(move || {
            while changed_rx.recv().is_ok() {
                while changed_rx.try_recv().is_ok() {}
                let s = state.lock().unwrap().clone();
                if let Some(h) = tray_slot.lock().unwrap().as_ref() {
                    h.update(|t| t.state = s);
                }
            }
        });
    }

    // The main thread is busy while a window is open, so requests are handled here.
    let (open_tx, open_rx) = channel::<()>();
    {
        let (slot, buds) = (slot.clone(), buds.clone());
        std::thread::spawn(move || {
            for msg in ui_rx {
                match msg {
                    UiMsg::Open => match slot.lock().unwrap().as_ref() {
                        Some(c) => c.send_viewport_cmd(egui::ViewportCommand::Focus),
                        None => {
                            let _ = open_tx.send(());
                        }
                    },
                    UiMsg::Quit => {
                        buds.send(Cmd::Quit);
                        std::thread::sleep(Duration::from_millis(200));
                        std::process::exit(0);
                    }
                }
            }
        });
    }

    if !tray_only || !has_tray {
        show_window(&state, &buds, &slot).map_err(|e| e.to_string())?;
    }
    while has_tray && open_rx.recv().is_ok() {
        while open_rx.try_recv().is_ok() {} // several clicks open one window
        show_window(&state, &buds, &slot).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args.first().copied() {
        None => run_app(false),
        Some("--tray") => run_app(true),
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}");
            Ok(())
        }
        Some("status" | "anc" | "eq" | "find") => run_cli(&args),
        Some(other) => Err(format!("unknown command: {other}\n\n{USAGE}")),
    };
    if let Err(e) = result {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
