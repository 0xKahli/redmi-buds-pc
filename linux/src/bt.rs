//! Bluetooth connection worker: BlueZ lookup, RFCOMM socket, handshake, commands, auto-reconnect.

use std::fs::File;
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use zbus::blocking::{Connection, fdo::ObjectManagerProxy};

use crate::protocol::*;
use crate::sock;

const NAME_FILTER: &str = "redmi buds";
const RECONNECT_DELAY: Duration = Duration::from_secs(5);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone)]
pub enum Cmd {
    Anc(u8),
    EqPreset(u8),
    CustomEq(Vec<i8>),
    /// None = stop ringing, Some(1|2|3) = left/right/both
    Find(Option<u8>),
    Quit,
}

enum Ev {
    Cmd(Cmd),
    Data(u64, Vec<u8>),
    Closed(u64),
}

pub type Shared = Arc<Mutex<BudsState>>;
pub type Notify = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct Handle {
    tx: Sender<Ev>,
}

impl Handle {
    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(Ev::Cmd(c));
    }
}

pub fn start(state: Shared, notify: Notify) -> Handle {
    let (tx, rx) = channel();
    let h = Handle { tx: tx.clone() };
    thread::spawn(move || {
        Worker { state, notify, tx, rx, session: 0 }.run();
    });
    h
}

type Res<T> = Result<T, String>;

struct Link(File);

impl Link {
    fn write(&self, data: &[u8]) -> Res<()> {
        (&self.0).write_all(data).map_err(|e| e.to_string())
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        sock::shutdown(&self.0); // also wakes the reader thread
    }
}

struct Device {
    name: String,
    addr: String,
    connected: bool,
}

/// Find the paired buds through BlueZ, preferring a connected pair.
fn find_buds() -> Res<Device> {
    let err = |e: zbus::Error| format!("Bluetooth service not available ({e})");
    let bus = Connection::system().map_err(err)?;
    let objects = ObjectManagerProxy::new(&bus, "org.bluez", "/")
        .map_err(err)?
        .get_managed_objects()
        .map_err(|e| err(e.into()))?;
    let mut found: Option<Device> = None;
    for ifaces in objects.values() {
        let Some((_, p)) = ifaces.iter().find(|(n, _)| n.as_str() == "org.bluez.Device1") else { continue };
        let text = |k: &str| p.get(k).and_then(|v| v.downcast_ref::<&str>().ok()).unwrap_or_default().to_string();
        let flag = |k: &str| p.get(k).and_then(|v| v.downcast_ref::<bool>().ok()).unwrap_or(false);
        let d = Device { name: text("Name"), addr: text("Address"), connected: flag("Connected") };
        let better = found.as_ref().is_none_or(|f| d.connected && !f.connected);
        if d.name.to_lowercase().contains(NAME_FILTER) && flag("Paired") && better {
            found = Some(d);
        }
    }
    found.ok_or("no paired Redmi Buds found; pair them in your Bluetooth settings".into())
}

fn open_link(addr: &str, session: u64, tx: Sender<Ev>) -> Res<Link> {
    let bdaddr = sock::parse_addr(addr).ok_or("bad Bluetooth address")?;
    let channel = sock::find_channel(bdaddr, SERVICE_SHORT_ID as u16)
        .map_err(|e| format!("buds not reachable ({e})"))?
        .ok_or("the buds do not offer the control service")?;
    let file = sock::rfcomm_connect(bdaddr, channel).map_err(|e| format!("control channel refused ({e})"))?;
    let mut reader = file.try_clone().map_err(|e| e.to_string())?;
    thread::spawn(move || {
        let mut buf = [0u8; 1024];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 || tx.send(Ev::Data(session, buf[..n].to_vec())).is_err() {
                break;
            }
        }
        let _ = tx.send(Ev::Closed(session));
    });
    Ok(Link(file))
}

fn random_challenge() -> [u8; 16] {
    let mut out = [0u8; 16];
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(&mut out);
    }
    out
}

struct Worker {
    state: Shared,
    notify: Notify,
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
    session: u64,
}

enum End {
    Quit,
    Lost(String),
}

impl Worker {
    fn update(&self, f: impl FnOnce(&mut BudsState)) {
        f(&mut self.state.lock().unwrap());
        (self.notify)();
    }

    fn run(mut self) {
        loop {
            self.session += 1;
            self.update(|s| s.status = "Connecting...".into());
            let end = self.session_loop();
            self.update(|s| {
                // drop old readings: they are stale once the link is gone
                *s = BudsState { name: std::mem::take(&mut s.name), ..Default::default() };
                s.status = match &end {
                    End::Quit => "Closed".into(),
                    End::Lost(msg) => format!("Not connected: {msg}"),
                };
            });
            if let End::Quit = end {
                return;
            }
            // wait before reconnecting, but stay responsive to Quit
            let until = Instant::now() + RECONNECT_DELAY;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match self.rx.recv_timeout(left) {
                    Ok(Ev::Cmd(Cmd::Quit)) | Err(RecvTimeoutError::Disconnected) => return,
                    _ => {}
                }
            }
        }
    }

    fn session_loop(&mut self) -> End {
        let dev = match find_buds() {
            Ok(v) => v,
            Err(e) => return End::Lost(e),
        };
        self.update(|s| s.name = dev.name);
        // Never pull the buds away from a phone: only talk to them once they are connected here.
        if !dev.connected {
            return End::Lost("the buds are not connected to this computer".into());
        }
        let link = match open_link(&dev.addr, self.session, self.tx.clone()) {
            Ok(l) => l,
            Err(e) => return End::Lost(e),
        };
        let mut seq: u8 = 0;
        let mut next = || {
            let s = seq;
            seq = seq.wrapping_add(1);
            s
        };

        let mut challenge = vec![0x01];
        challenge.extend_from_slice(&random_challenge());
        if let Err(e) = link.write(&encode(PHONE_REQUEST, OP_AUTH_CHALLENGE, next(), &challenge)) {
            return End::Lost(e);
        }

        let started = Instant::now();
        let mut frames = FrameBuffer::default();
        loop {
            let authed = self.state.lock().unwrap().authenticated;
            if !authed && started.elapsed() > HANDSHAKE_TIMEOUT {
                return End::Lost("handshake timed out".into());
            }
            let ev = match self.rx.recv_timeout(Duration::from_millis(500)) {
                Ok(ev) => ev,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return End::Quit,
            };
            let result: Res<()> = match ev {
                Ev::Closed(s) if s == self.session => return End::Lost("connection closed".into()),
                Ev::Data(s, bytes) if s == self.session => {
                    let mut r = Ok(());
                    for m in frames.feed(&bytes) {
                        if let Err(e) = self.handle(&link, &m, &mut next) {
                            r = Err(e);
                            break;
                        }
                    }
                    r
                }
                Ev::Cmd(Cmd::Quit) => return End::Quit,
                Ev::Cmd(c) => {
                    if authed {
                        self.command(&link, c, &mut next)
                    } else {
                        Ok(())
                    }
                }
                // leftovers from an earlier connection
                Ev::Data(..) | Ev::Closed(_) => Ok(()),
            };
            if let Err(e) = result {
                return End::Lost(e);
            }
        }
    }

    fn handle(&self, link: &Link, m: &Message, next: &mut impl FnMut() -> u8) -> Res<()> {
        match m.opcode {
            OP_AUTH_CHALLENGE if m.is_response() => {
                link.write(&encode(PHONE_REQUEST, OP_AUTH_CONFIRM, next(), &[0x01, 0x00]))?;
            }
            OP_AUTH_CHALLENGE => {
                let mut ch = [0u8; 16];
                if m.payload.len() >= 17 {
                    ch.copy_from_slice(&m.payload[1..17]);
                }
                let mut p = vec![0x01];
                p.extend_from_slice(&compute_challenge_response(&ch));
                link.write(&encode(RESPONSE, OP_AUTH_CHALLENGE, m.seq, &p))?;
            }
            OP_AUTH_CONFIRM if !m.is_response() => {
                link.write(&encode(RESPONSE, OP_AUTH_CONFIRM, m.seq, &[0x01]))?;
                self.update(|s| {
                    s.authenticated = true;
                    s.status = "Connected".into();
                });
                link.write(&encode(PHONE_REQUEST, OP_GET_DEVICE_INFO, next(), &[0xFF; 4]))?;
                link.write(&encode(PHONE_REQUEST, OP_GET_DEVICE_RUN_INFO, next(), &[0xFF; 4]))?;
                for cfg in [CFG_EQ_PRESET, CFG_EQ_CURVE, CFG_AUTO_ANSWER] {
                    link.write(&encode(PHONE_REQUEST, OP_GET_CONFIG, next(), &[0x00, cfg]))?;
                }
            }
            OP_REPORT_STATUS | OP_NOTIFY_CONFIG if !m.is_response() => {
                self.update(|s| s.apply(m));
                link.write(&encode(RESPONSE, m.opcode, m.seq, &[]))?;
            }
            _ => self.update(|s| s.apply(m)),
        }
        Ok(())
    }

    fn command(&self, link: &Link, c: Cmd, next: &mut impl FnMut() -> u8) -> Res<()> {
        match c {
            Cmd::Anc(mode) => {
                link.write(&encode(PHONE_REQUEST, OP_ANC, next(), &anc_payload(mode)))?;
                self.update(|s| s.anc_mode = Some(mode));
            }
            Cmd::EqPreset(code) => {
                link.write(&encode(PHONE_REQUEST, OP_SET_CONFIG, next(), &eq_preset_payload(code)))?;
                self.update(|s| s.eq_preset = Some(code));
            }
            Cmd::CustomEq(levels) => {
                link.write(&encode(PHONE_REQUEST, OP_SET_CONFIG, next(), &custom_eq_payload(&levels)))?;
                self.update(|s| s.eq_curve = levels);
            }
            Cmd::Find(target) => {
                for p in find_payloads(target) {
                    link.write(&encode(PHONE_REQUEST, OP_SET_CONFIG, next(), &p))?;
                }
            }
            Cmd::Quit => {}
        }
        Ok(())
    }
}
