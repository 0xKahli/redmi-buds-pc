//! Bluetooth connection worker: WinRT RFCOMM socket, handshake, commands, auto-reconnect.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::Devices::Bluetooth::Rfcomm::RfcommServiceId;
use windows::Devices::Bluetooth::{BluetoothCacheMode, BluetoothDevice};
use windows::Devices::Enumeration::DeviceInformation;
use windows::Networking::Sockets::StreamSocket;
use windows::Storage::Streams::{DataReader, DataWriter, InputStreamOptions};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

use crate::protocol::*;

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
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        Worker { state, notify, tx, rx, session: 0 }.run();
    });
    h
}

type Res<T> = Result<T, String>;

fn werr(e: windows::core::Error) -> String {
    e.message().to_string()
}

struct Link {
    socket: StreamSocket,
    writer: DataWriter,
}

impl Link {
    fn write(&self, data: &[u8]) -> Res<()> {
        self.writer.WriteBytes(data).map_err(werr)?;
        self.writer.StoreAsync().map_err(werr)?.join().map_err(werr)?;
        Ok(())
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.socket.Close();
    }
}

fn find_buds() -> Res<(String, BluetoothDevice)> {
    let sel = BluetoothDevice::GetDeviceSelectorFromPairingState(true).map_err(werr)?;
    let infos = DeviceInformation::FindAllAsyncAqsFilter(&sel).map_err(werr)?.join().map_err(werr)?;
    for info in infos {
        let name = info.Name().map_err(werr)?.to_string();
        if name.to_lowercase().contains(NAME_FILTER) {
            let dev = BluetoothDevice::FromIdAsync(&info.Id().map_err(werr)?).map_err(werr)?.join().map_err(werr)?;
            return Ok((name, dev));
        }
    }
    Err("No paired Redmi Buds found. Pair them in Windows Bluetooth settings.".into())
}

fn open_link(dev: &BluetoothDevice, session: u64, tx: Sender<Ev>) -> Res<Link> {
    let sid = RfcommServiceId::FromShortId(SERVICE_SHORT_ID).map_err(werr)?;
    let mut svc = None;
    for mode in [BluetoothCacheMode::Uncached, BluetoothCacheMode::Cached] {
        if let Ok(op) = dev.GetRfcommServicesForIdWithCacheModeAsync(&sid, mode) {
            if let Ok(res) = op.join() {
                if let Ok(list) = res.Services() {
                    if list.Size().unwrap_or(0) > 0 {
                        svc = list.GetAt(0).ok();
                        break;
                    }
                }
            }
        }
    }
    let svc = svc.ok_or("Buds not reachable (are they out of the case?)")?;

    let socket = StreamSocket::new().map_err(werr)?;
    socket
        .ConnectAsync(&svc.ConnectionHostName().map_err(werr)?, &svc.ConnectionServiceName().map_err(werr)?)
        .map_err(werr)?
        .join()
        .map_err(werr)?;
    let reader = DataReader::CreateDataReader(&socket.InputStream().map_err(werr)?).map_err(werr)?;
    reader.SetInputStreamOptions(InputStreamOptions::Partial).map_err(werr)?;
    let writer = DataWriter::CreateDataWriter(&socket.OutputStream().map_err(werr)?).map_err(werr)?;

    thread::spawn(move || {
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
        }
        loop {
            let n = match reader.LoadAsync(1024).and_then(|op| op.join()) {
                Ok(n) if n > 0 => n as usize,
                _ => break,
            };
            let mut buf = vec![0u8; n];
            if reader.ReadBytes(&mut buf).is_err() {
                break;
            }
            if tx.send(Ev::Data(session, buf)).is_err() {
                return;
            }
        }
        let _ = tx.send(Ev::Closed(session));
    });

    Ok(Link { socket, writer })
}

fn random_challenge() -> [u8; 16] {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut out = [0u8; 16];
    for chunk in out.chunks_mut(8) {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(Instant::now().elapsed().as_nanos() ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        chunk.copy_from_slice(&h.finish().to_le_bytes()[..chunk.len()]);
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
                s.authenticated = false;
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
        let (name, dev) = match find_buds() {
            Ok(v) => v,
            Err(e) => return End::Lost(e),
        };
        self.update(|s| s.name = name);
        let link = match open_link(&dev, self.session, self.tx.clone()) {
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
