#![cfg_attr(not(test), windows_subsystem = "windows")]

mod bt;
mod protocol;

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MessageBoxW, SW_SHOW, SetForegroundWindow, ShowWindow};
use windows::core::w;

use bt::{Cmd, Handle, Shared};
use protocol::*;

// ------------------------------------------------------------------ icon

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

// ------------------------------------------------------------------ tray (lives on the UI thread)

struct Tray {
    icon: TrayIcon,
    anc: Vec<(u8, CheckMenuItem)>,
    open_id: tray_icon::menu::MenuId,
    quit_id: tray_icon::menu::MenuId,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

static HWND_VAL: AtomicIsize = AtomicIsize::new(0);

fn show_window(ctx: &egui::Context) {
    let h = HWND_VAL.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let hwnd = HWND(h as *mut _);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
    }
    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    ctx.request_repaint();
}

fn sync_tray(state: &BudsState) {
    TRAY.with(|t| {
        if let Some(t) = t.borrow().as_ref() {
            let tip = if state.authenticated {
                format!("{} - {}", state.name, state.battery_text())
            } else {
                "Redmi Buds - not connected".to_string()
            };
            let _ = t.icon.set_tooltip(Some(tip));
            for (code, item) in &t.anc {
                item.set_checked(state.anc_mode == Some(*code));
                item.set_enabled(state.authenticated);
            }
        }
    });
}

fn build_tray(ctx: egui::Context, state: Shared, buds: Handle) {
    let menu = Menu::new();
    let open = MenuItem::new("Open", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let anc: Vec<(u8, CheckMenuItem)> =
        ANC_MODES.iter().map(|(n, c)| (*c, CheckMenuItem::new(*n, true, false, None))).collect();
    let _ = menu.append(&open);
    let _ = menu.append(&PredefinedMenuItem::separator());
    for (_, item) in &anc {
        let _ = menu.append(item);
    }
    let _ = menu.append(&PredefinedMenuItem::separator());
    let _ = menu.append(&quit);

    let icon = tray_icon::Icon::from_rgba(icon_rgba(32), 32, 32).expect("icon");
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Redmi Buds")
        .with_icon(icon)
        .with_menu_on_left_click(false)
        .build()
        .expect("tray icon");

    TRAY.with(|t| {
        *t.borrow_mut() = Some(Tray { icon: tray, anc, open_id: open.id().clone(), quit_id: quit.id().clone() })
    });

    // Both handlers run on the UI thread (the tray's window procedure), even while the window is hidden.
    {
        let ctx = ctx.clone();
        let state = state.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            sync_tray(&state.lock().unwrap()); // refresh check marks before the menu opens
            match e {
                TrayIconEvent::DoubleClick { .. }
                | TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } => {
                    show_window(&ctx)
                }
                _ => {}
            }
        }));
    }
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        let action = TRAY.with(|t| {
            let t = t.borrow();
            let t = t.as_ref()?;
            if e.id == t.open_id {
                return Some(-1);
            }
            if e.id == t.quit_id {
                return Some(-2);
            }
            t.anc.iter().find(|(_, i)| *i.id() == e.id).map(|(c, _)| *c as i32)
        });
        match action {
            Some(-1) => show_window(&ctx),
            Some(-2) => {
                buds.send(Cmd::Quit);
                std::thread::sleep(Duration::from_millis(200));
                std::process::exit(0);
            }
            Some(code) => {
                buds.send(Cmd::Anc(code as u8));
                let mut s = state.lock().unwrap().clone();
                s.anc_mode = Some(code as u8);
                sync_tray(&s);
            }
            None => {}
        }
    })));
}

// ------------------------------------------------------------------ app

struct App {
    state: Shared,
    buds: Handle,
    eq: Vec<i8>,
    eq_loaded: bool,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, state: Shared, buds: Handle) -> Self {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(h) = cc.window_handle() {
            if let RawWindowHandle::Win32(w) = h.as_raw() {
                HWND_VAL.store(w.hwnd.get(), Ordering::Relaxed);
            }
        }
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.text_styles.iter_mut().for_each(|(_, f)| f.size *= 1.1);
        });

        build_tray(cc.egui_ctx.clone(), state.clone(), buds.clone());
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
        let ctx = &root.ctx().clone();
        // closing the window hides it to the tray
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }

        let s = self.state.lock().unwrap().clone();
        sync_tray(&s);
        if !self.eq_loaded && s.eq_curve.len() == EQ_BAND_FREQS.len() {
            self.eq = s.eq_curve.clone();
            self.eq_loaded = true;
        }
        let connected = s.authenticated;

        egui::CentralPanel::default().show(root, |ui| {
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
                                ui.spacing_mut().slider_width = 120.0;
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
        // keep the tray / status fresh even without input
        ctx.request_repaint_after(Duration::from_secs(2));
    }
}

// ------------------------------------------------------------------ CLI

/// `redmibuds.exe status | anc off|on|transparency | eq <preset>` - prints to the calling console.
fn run_cli(args: &[String]) -> i32 {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    let state: Shared = Arc::new(Mutex::new(BudsState::default()));
    let buds = bt::start(state.clone(), Arc::new(|| {}));
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        {
            let s = state.lock().unwrap();
            if s.authenticated && !s.firmware.is_empty() && s.eq_preset.is_some() {
                break;
            }
        }
        if Instant::now() > deadline {
            println!("Error: {}", state.lock().unwrap().status);
            return 1;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let arg = args.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
    match args[0].as_str() {
        "anc" => match ANC_MODES.iter().find(|(n, _)| n.to_lowercase().starts_with(&arg) && !arg.is_empty()) {
            Some((n, c)) => {
                buds.send(Cmd::Anc(*c));
                println!("ANC set to {n}");
            }
            None => println!("usage: anc off|noise|transparency"),
        },
        "eq" => match EQ_PRESETS.iter().find(|(n, _)| n.to_lowercase() == arg) {
            Some((n, c)) => {
                buds.send(Cmd::EqPreset(*c));
                println!("EQ preset set to {n}");
            }
            None => println!("usage: eq standard|voice|bass|treble|volume|balanced"),
        },
        _ => {
            let s = state.lock().unwrap();
            println!("Device    : {}", s.name);
            println!("Firmware  : {}", s.firmware);
            println!("Battery   : {}", s.battery_text());
            println!("ANC mode  : {}", s.anc_mode.map(anc_name).unwrap_or_default());
            println!("EQ preset : {}", s.eq_preset.map(eq_name).unwrap_or_default());
            println!("EQ curve  : {:?}", s.eq_curve);
        }
    }
    std::thread::sleep(Duration::from_millis(400)); // let the command go out
    buds.send(Cmd::Quit);
    std::thread::sleep(Duration::from_millis(200));
    0
}

// ------------------------------------------------------------------ main

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        std::process::exit(run_cli(&args));
    }

    unsafe {
        let _ = CreateMutexW(None, false, w!("RedmiBudsControlPanel"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            MessageBoxW(None, w!("Redmi Buds is already running - check the system tray."), w!("Redmi Buds"), MB_ICONINFORMATION);
            return;
        }
    }

    let state: Shared = Arc::new(Mutex::new(BudsState::default()));
    let ctx_slot: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));
    let notify = {
        let slot = ctx_slot.clone();
        Arc::new(move || {
            if let Some(c) = slot.lock().unwrap().as_ref() {
                c.request_repaint();
            }
        })
    };
    let buds = bt::start(state.clone(), notify);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Redmi Buds")
            .with_inner_size([560.0, 600.0])
            .with_resizable(false)
            .with_icon(Arc::new(egui::IconData { rgba: icon_rgba(64), width: 64, height: 64 })),
        ..Default::default()
    };
    let _ = eframe::run_native(
        "Redmi Buds",
        options,
        Box::new(move |cc| {
            *ctx_slot.lock().unwrap() = Some(cc.egui_ctx.clone());
            Ok(Box::new(App::new(cc, state, buds)))
        }),
    );
    std::process::exit(0);
}
