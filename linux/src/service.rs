//! Session D-Bus service. Keeps the app single-instance and lets the command line
//! (or a bar widget) use the connection the running app already holds.

use std::sync::mpsc::Sender;

use zbus::blocking::{Connection, Proxy, connection, fdo::DBusProxy};
use zbus::fdo;

use crate::bt::{Cmd, Handle, Shared};
use crate::protocol::*;
use crate::UiMsg;

pub const NAME: &str = "io.github._0xKahli.RedmiBuds";
pub const PATH: &str = "/io/github/_0xKahli/RedmiBuds";

pub struct Service {
    pub state: Shared,
    pub buds: Handle,
    pub ui: Sender<UiMsg>,
}

/// Turn command words into a command for the buds.
pub fn parse(args: &[&str]) -> Result<Cmd, String> {
    let arg = args.get(1).map(|s| s.to_lowercase()).unwrap_or_default();
    match args.first().copied().unwrap_or_default() {
        "anc" => ANC_MODES
            .iter()
            .find(|(n, _)| !arg.is_empty() && n.to_lowercase().starts_with(&arg))
            .map(|(_, c)| Cmd::Anc(*c))
            .ok_or("usage: redmibuds anc off|noise|transparency".into()),
        "eq" => EQ_PRESETS
            .iter()
            .find(|(n, _)| n.to_lowercase() == arg)
            .map(|(_, c)| Cmd::EqPreset(*c))
            .ok_or("usage: redmibuds eq standard|voice|bass|treble|volume|balanced|custom".into()),
        "find" => match arg.as_str() {
            "left" => Ok(Cmd::Find(Some(1))),
            "right" => Ok(Cmd::Find(Some(2))),
            "both" => Ok(Cmd::Find(Some(3))),
            "stop" => Ok(Cmd::Find(None)),
            _ => Err("usage: redmibuds find left|right|both|stop".into()),
        },
        other => Err(format!("unknown command: {other}")),
    }
}

pub fn status_json(s: &BudsState) -> String {
    let bat = |b: &Battery| serde_json::json!({ "level": b.level, "charging": b.charging });
    serde_json::json!({
        "connected": s.authenticated,
        "name": s.name,
        "status": s.status,
        "firmware": s.firmware,
        "left": bat(&s.left),
        "right": bat(&s.right),
        "case": bat(&s.case),
        "anc": s.anc_mode.map(anc_name),
        "eq": s.eq_preset.map(eq_name),
        "eq_curve": s.eq_curve,
    })
    .to_string()
}

#[zbus::interface(name = "io.github._0xKahli.RedmiBuds")]
impl Service {
    fn status(&self) -> String {
        status_json(&self.state.lock().unwrap())
    }

    fn run(&self, args: Vec<String>) -> fdo::Result<()> {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let cmd = parse(&words).map_err(fdo::Error::InvalidArgs)?;
        let s = self.state.lock().unwrap();
        if !s.authenticated {
            return Err(fdo::Error::Failed(s.status.clone()));
        }
        drop(s);
        self.buds.send(cmd);
        Ok(())
    }

    fn open(&self) {
        let _ = self.ui.send(UiMsg::Open);
    }
}

pub fn serve(s: Service) -> zbus::Result<Connection> {
    connection::Builder::session()?.serve_at(PATH, s)?.name(NAME)?.build()
}

/// A proxy to the running app, if there is one.
pub fn running() -> Option<Proxy<'static>> {
    let bus = Connection::session().ok()?;
    let owned = DBusProxy::new(&bus).ok()?.name_has_owner(NAME.try_into().ok()?).ok()?;
    if owned { Proxy::new(&bus, NAME, PATH, NAME).ok() } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        assert!(matches!(parse(&["anc", "off"]), Ok(Cmd::Anc(0))));
        assert!(matches!(parse(&["anc", "noise"]), Ok(Cmd::Anc(1))));
        assert!(matches!(parse(&["eq", "Bass"]), Ok(Cmd::EqPreset(5))));
        assert!(matches!(parse(&["find", "stop"]), Ok(Cmd::Find(None))));
        for bad in [&["anc"][..], &["anc", ""], &["eq", "x"], &["find"], &["nope"], &[]] {
            assert!(parse(bad).is_err());
        }
    }
}
