//! Tray icon (StatusNotifierItem).

use std::sync::mpsc::Sender;

use ksni::blocking::{Handle, TrayMethods};
use ksni::menu::{CheckmarkItem, StandardItem};
use ksni::{Icon, MenuItem, ToolTip};

use crate::UiMsg;
use crate::bt::{self, Cmd};
use crate::protocol::*;

pub struct Tray {
    pub state: BudsState,
    buds: bt::Handle,
    ui: Sender<UiMsg>,
}

impl ksni::Tray for Tray {
    fn id(&self) -> String {
        "redmibuds".into()
    }

    fn title(&self) -> String {
        "Redmi Buds".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        [22, 32, 48]
            .map(|n| {
                let mut data = crate::icon_rgba(n);
                data.chunks_exact_mut(4).for_each(|p| p.rotate_right(1)); // RGBA to ARGB
                Icon { width: n as i32, height: n as i32, data }
            })
            .into()
    }

    fn tool_tip(&self) -> ToolTip {
        let s = &self.state;
        let description = if s.authenticated { s.battery_text() } else { s.status.clone() };
        ToolTip { title: "Redmi Buds".into(), description, ..Default::default() }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.ui.send(UiMsg::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let on = self.state.authenticated;
        let mut m: Vec<MenuItem<Self>> = vec![
            StandardItem {
                label: if on { self.state.battery_text() } else { "Not connected".into() },
                enabled: false,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Open".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.ui.send(UiMsg::Open);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
        ];
        m.extend(ANC_MODES.iter().map(|&(name, code)| {
            CheckmarkItem {
                label: name.into(),
                enabled: on,
                checked: self.state.anc_mode == Some(code),
                activate: Box::new(move |t: &mut Self| t.buds.send(Cmd::Anc(code))),
                ..Default::default()
            }
            .into()
        }));
        m.push(MenuItem::Separator);
        m.push(
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.ui.send(UiMsg::Quit);
                }),
                ..Default::default()
            }
            .into(),
        );
        m
    }
}

pub fn start(buds: bt::Handle, ui: Sender<UiMsg>) -> Result<Handle<Tray>, ksni::Error> {
    Tray { state: BudsState::default(), buds, ui }.spawn()
}
