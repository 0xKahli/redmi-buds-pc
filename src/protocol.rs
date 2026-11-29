//! Redmi Buds wire protocol: framing, SAFER+ style authentication, message parsing.
//! Ported from Gadgetbridge (AGPL-3.0), service/devices/redmibuds/*.

pub const SERVICE_SHORT_ID: u32 = 0xFD2D;

const HEADER: [u8; 3] = [0xFE, 0xDC, 0xBA];
const TRAILER: u8 = 0xEF;

// message types
pub const PHONE_REQUEST: u8 = 0xC4;
pub const RESPONSE: u8 = 0x04;

// opcodes
pub const OP_GET_DEVICE_INFO: u8 = 0x02;
pub const OP_ANC: u8 = 0x08;
pub const OP_GET_DEVICE_RUN_INFO: u8 = 0x09;
pub const OP_REPORT_STATUS: u8 = 0x0E;
pub const OP_AUTH_CHALLENGE: u8 = 0x50;
pub const OP_AUTH_CONFIRM: u8 = 0x51;
pub const OP_SET_CONFIG: u8 = 0xF2;
pub const OP_GET_CONFIG: u8 = 0xF3;
pub const OP_NOTIFY_CONFIG: u8 = 0xF4;

// config ids
pub const CFG_AUTO_ANSWER: u8 = 0x03;
pub const CFG_EQ_PRESET: u8 = 0x07;
pub const CFG_FIND: u8 = 0x09;
pub const CFG_EQ_CURVE: u8 = 0x37;

pub const ANC_MODES: [(&str, u8); 3] = [("Off", 0x00), ("Noise cancelling", 0x01), ("Transparency", 0x02)];

pub const EQ_PRESETS: [(&str, u8); 7] = [
    ("Standard", 0x00),
    ("Voice", 0x01),
    ("Bass", 0x05),
    ("Treble", 0x06),
    ("Volume", 0x07),
    ("Balanced", 0x15),
    ("Custom", 0x0A),
];

pub const EQ_BAND_FREQS: [u16; 10] = [62, 125, 250, 500, 1000, 2016, 4000, 8000, 12000, 16000];

pub fn anc_name(code: u8) -> String {
    ANC_MODES.iter().find(|(_, c)| *c == code).map(|(n, _)| n.to_string()).unwrap_or(format!("0x{code:02X}"))
}

pub fn eq_name(code: u8) -> String {
    EQ_PRESETS.iter().find(|(_, c)| *c == code).map(|(n, _)| n.to_string()).unwrap_or(format!("0x{code:02X}"))
}

// --------------------------------------------------------------------------- framing

fn is_request(t: u8) -> bool {
    t & 0x40 != 0
}

pub fn encode(msg_type: u8, opcode: u8, seq: u8, payload: &[u8]) -> Vec<u8> {
    let req = is_request(msg_type);
    let len = payload.len() + if req { 1 } else { 2 };
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.extend_from_slice(&HEADER);
    out.extend_from_slice(&[msg_type, opcode, (len >> 8) as u8, len as u8]);
    if !req {
        out.push(0x00);
    }
    out.push(seq);
    out.extend_from_slice(payload);
    out.push(TRAILER);
    out
}

#[derive(Debug, Clone)]
pub struct Message {
    pub msg_type: u8,
    pub opcode: u8,
    pub seq: u8,
    pub payload: Vec<u8>,
}

impl Message {
    pub fn is_response(&self) -> bool {
        !is_request(self.msg_type)
    }
}

fn decode(frame: &[u8]) -> Option<Message> {
    let msg_type = frame[3];
    let opcode = frame[4];
    let off = 3 + if is_request(msg_type) { 5 } else { 6 };
    if frame.len() < off + 1 {
        return None;
    }
    Some(Message { msg_type, opcode, seq: frame[off - 1], payload: frame[off..frame.len() - 1].to_vec() })
}

/// Reassembles frames from the RFCOMM byte stream.
#[derive(Default)]
pub struct FrameBuffer {
    buf: Vec<u8>,
}

impl FrameBuffer {
    pub fn feed(&mut self, data: &[u8]) -> Vec<Message> {
        self.buf.extend_from_slice(data);
        let mut out = Vec::new();
        loop {
            let Some(start) = self.buf.windows(3).position(|w| w == HEADER) else {
                let keep = self.buf.len().min(2);
                self.buf.drain(..self.buf.len() - keep);
                return out;
            };
            self.buf.drain(..start);
            if self.buf.len() < 7 {
                return out;
            }
            let total = 7 + ((self.buf[5] as usize) << 8 | self.buf[6] as usize) + 1;
            if self.buf.len() < total {
                return out;
            }
            let frame: Vec<u8> = self.buf.drain(..total).collect();
            if frame[total - 1] != TRAILER {
                continue;
            }
            if let Some(m) = decode(&frame) {
                out.push(m);
            }
        }
    }
}

// --------------------------------------------------------------------------- auth

const AUTH_SEQ: [u8; 16] = [0x11, 0x22, 0x33, 0x33, 0x22, 0x11, 0x11, 0x22, 0x33, 0x33, 0x22, 0x11, 0x11, 0x22, 0x33, 0x33];
const PATTERN: u32 = 0x9999;
const COEFF: [[u8; 16]; 16] = [
    [2, 1, 1, 1, 4, 2, 1, 1, 2, 2, 4, 2, 4, 4, 16, 8],
    [2, 1, 1, 1, 4, 2, 1, 1, 1, 1, 2, 1, 2, 2, 8, 4],
    [1, 1, 4, 2, 2, 2, 4, 2, 16, 8, 4, 4, 2, 1, 1, 1],
    [1, 1, 4, 2, 1, 1, 2, 1, 8, 4, 2, 2, 2, 1, 1, 1],
    [16, 8, 2, 2, 4, 2, 4, 4, 1, 1, 4, 2, 1, 1, 2, 1],
    [8, 4, 1, 1, 2, 1, 2, 2, 1, 1, 4, 2, 1, 1, 2, 1],
    [2, 2, 4, 2, 4, 4, 16, 8, 2, 1, 1, 1, 4, 2, 1, 1],
    [1, 1, 2, 1, 2, 2, 8, 4, 2, 1, 1, 1, 4, 2, 1, 1],
    [4, 2, 4, 4, 16, 8, 2, 2, 1, 1, 2, 1, 1, 1, 4, 2],
    [2, 1, 2, 2, 8, 4, 1, 1, 1, 1, 2, 1, 1, 1, 4, 2],
    [4, 4, 16, 8, 1, 1, 2, 1, 4, 2, 1, 1, 4, 2, 2, 2],
    [2, 2, 8, 4, 1, 1, 2, 1, 4, 2, 1, 1, 2, 1, 1, 1],
    [1, 1, 2, 1, 1, 1, 4, 2, 4, 4, 16, 8, 2, 2, 4, 2],
    [1, 1, 2, 1, 1, 1, 4, 2, 2, 2, 8, 4, 1, 1, 2, 1],
    [4, 2, 1, 1, 2, 1, 1, 1, 4, 2, 2, 2, 16, 8, 4, 4],
    [4, 2, 1, 1, 2, 1, 1, 1, 2, 1, 1, 1, 8, 4, 2, 2],
];

fn pow_mod(base: u64, mut exp: u64, m: u64) -> u64 {
    let (mut r, mut b) = (1u64, base % m);
    while exp > 0 {
        if exp & 1 == 1 {
            r = r * b % m;
        }
        b = b * b % m;
        exp >>= 1;
    }
    r
}

struct Tables {
    exp: [u8; 256],
    log: [u8; 256],
    bias: [[u8; 16]; 16],
}

fn tables() -> Tables {
    let mut exp = [0u8; 256];
    let mut log = [0u8; 256];
    for i in 0..256u64 {
        exp[i as usize] = if i == 128 { 0 } else { pow_mod(45, i, 257) as u8 };
    }
    log[0] = 128;
    for i in 1..256u64 {
        let v = pow_mod(45, i, 257);
        if v != 256 {
            log[v as usize] = i as u8;
        }
    }
    let mut bias = [[0u8; 16]; 16];
    for (i, row) in bias.iter_mut().enumerate() {
        for (j, b) in row.iter_mut().enumerate() {
            let e = (17 * (i + 2) + (j + 1)) as u64;
            let v = pow_mod(45, pow_mod(45, e, 257), 257);
            *b = if v == 256 { 0 } else { v as u8 };
        }
    }
    Tables { exp, log, bias }
}

fn xor_pos(i: usize) -> bool {
    (1u32 << i) & PATTERN != 0
}

pub fn compute_challenge_response(challenge: &[u8; 16]) -> [u8; 16] {
    let t = tables();

    // key schedule
    let mut k0 = *challenge;
    k0[15] ^= 6;
    let mut reg = [0u8; 17];
    reg[..16].copy_from_slice(&k0);
    reg[16] = k0.iter().fold(0, |a, b| a ^ b);
    let mut keys = [[0u8; 16]; 17];
    keys[0] = k0;
    for idx in 1..17 {
        for r in reg.iter_mut() {
            *r = r.rotate_left(3);
        }
        for i in 0..16 {
            keys[idx][i] = reg[(idx + i) % 17].wrapping_add(t.bias[idx - 1][i]);
        }
    }

    // encrypt the constant block
    let pt = AUTH_SEQ;
    let mut ct = pt;
    for round in 0..8 {
        if round == 2 {
            for i in 0..16 {
                ct[i] = if xor_pos(i) { ct[i] ^ pt[i] } else { ct[i].wrapping_add(pt[i]) };
            }
        }
        let k = keys[round * 2];
        for i in 0..16 {
            ct[i] = if xor_pos(i) { ct[i] ^ k[i] } else { ct[i].wrapping_add(k[i]) };
        }
        for i in 0..16 {
            ct[i] = if xor_pos(i) { t.exp[ct[i] as usize] } else { t.log[ct[i] as usize] };
        }
        let k = keys[round * 2 + 1];
        for i in 0..16 {
            ct[i] = if xor_pos(i) { k[i].wrapping_add(ct[i]) } else { k[i] ^ ct[i] };
        }
        let copy = ct;
        for i in 0..16 {
            ct[i] = (0..16).fold(0u8, |acc, j| acc.wrapping_add(COEFF[i][j].wrapping_mul(copy[j])));
        }
    }
    let k = keys[16];
    for i in 0..16 {
        ct[i] = if xor_pos(i) { k[i] ^ ct[i] } else { k[i].wrapping_add(ct[i]) };
    }
    ct
}

// --------------------------------------------------------------------------- state

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Battery {
    pub level: Option<u8>,
    pub charging: bool,
}

impl Battery {
    fn from_byte(b: u8) -> Self {
        if b == 0xFF { Battery::default() } else { Battery { level: Some(b & 0x7F), charging: b & 0x80 != 0 } }
    }
}

#[derive(Debug, Clone, Default)]
pub struct BudsState {
    pub name: String,
    pub status: String,
    pub authenticated: bool,
    pub left: Battery,
    pub right: Battery,
    pub case: Battery,
    pub anc_mode: Option<u8>,
    pub eq_preset: Option<u8>,
    pub eq_curve: Vec<i8>,
    pub firmware: String,
}

impl BudsState {
    pub fn battery_text(&self) -> String {
        let one = |l: &str, b: &Battery| match b.level {
            None => format!("{l}: --"),
            Some(v) => format!("{l}: {v}%{}", if b.charging { " (charging)" } else { "" }),
        };
        format!("{}, {}, {}", one("L", &self.left), one("R", &self.right), one("Case", &self.case))
    }

    fn set_battery(&mut self, d: &[u8]) {
        let g = |i: usize| d.get(i).copied().map(Battery::from_byte).unwrap_or_default();
        self.left = g(0);
        self.right = g(1);
        self.case = g(2);
    }

    /// Update the state from an incoming message (handshake handled elsewhere).
    pub fn apply(&mut self, m: &Message) {
        let p = &m.payload;
        match m.opcode {
            OP_GET_DEVICE_INFO => for_each_tlv(p, |idx, d| match idx {
                0x01 => {
                    self.firmware = d
                        .chunks_exact(2)
                        .map(|c| format!("{}.{}.{}.{}", c[0] >> 4, c[0] & 0xF, c[1] >> 4, c[1] & 0xF))
                        .collect::<Vec<_>>()
                        .join(" / ")
                }
                0x07 => self.set_battery(d),
                _ => {}
            }),
            OP_GET_DEVICE_RUN_INFO => for_each_tlv(p, |idx, d| {
                if idx == 0x09 {
                    self.anc_mode = Some(d[0]);
                }
            }),
            OP_REPORT_STATUS => for_each_tlv(p, |idx, d| match idx {
                0x00 => self.set_battery(d),
                0x04 => self.anc_mode = Some(d[0]),
                _ => {}
            }),
            OP_GET_CONFIG if p.len() >= 4 => match p[2] {
                CFG_EQ_PRESET => self.eq_preset = Some(p[3]),
                CFG_EQ_CURVE => {
                    self.eq_curve = (0..EQ_BAND_FREQS.len())
                        .map(|k| 12 + 3 * k)
                        .take_while(|&i| i < p.len())
                        .map(|i| level_from_code(p[i]))
                        .collect()
                }
                _ => {}
            },
            OP_NOTIFY_CONFIG => {
                let mut i = 0;
                while i + 3 < p.len() {
                    if p[i + 2] == 0x0B {
                        self.anc_mode = Some(p[i + 3]);
                    }
                    i += p[i] as usize + 1;
                }
            }
            _ => {}
        }
    }
}

fn for_each_tlv(p: &[u8], mut f: impl FnMut(u8, &[u8])) {
    let mut i = 0;
    while i + 1 < p.len() {
        let len = p[i] as usize;
        let end = (i + 1 + len).min(p.len());
        if i + 2 < end {
            f(p[i + 1], &p[i + 2..end]);
        }
        i += len + 1;
    }
}

pub fn level_to_code(db: i8) -> u8 {
    let db = db.clamp(-6, 6);
    if db < 0 { 0x80 | (-db) as u8 } else { db as u8 }
}

pub fn level_from_code(c: u8) -> i8 {
    if c & 0x80 != 0 { -((c & 0x7F) as i8) } else { c as i8 }
}

// --------------------------------------------------------------------------- command payloads

pub fn anc_payload(mode: u8) -> Vec<u8> {
    vec![0x02, 0x04, mode]
}

pub fn eq_preset_payload(code: u8) -> Vec<u8> {
    vec![0x03, 0x00, CFG_EQ_PRESET, code]
}

pub fn custom_eq_payload(levels: &[i8]) -> Vec<u8> {
    let mut p = vec![0x24, 0x00, CFG_EQ_CURVE, 0x05, 0x01, 0x01, EQ_BAND_FREQS.len() as u8];
    for (f, l) in EQ_BAND_FREQS.iter().zip(levels) {
        p.extend_from_slice(&f.to_be_bytes());
        p.push(level_to_code(*l));
    }
    p
}

pub fn find_payloads(target: Option<u8>) -> Vec<Vec<u8>> {
    let mut v = vec![vec![0x04, 0x00, CFG_FIND, 0x00, 0x03]];
    if let Some(t) = target {
        v.push(vec![0x04, 0x00, CFG_FIND, 0x01, t]);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let f = encode(PHONE_REQUEST, OP_GET_DEVICE_INFO, 5, &[0xFF; 4]);
        assert_eq!(f, [0xFE, 0xDC, 0xBA, 0xC4, 0x02, 0x00, 0x05, 0x05, 0xFF, 0xFF, 0xFF, 0xFF, 0xEF]);
        let mut fb = FrameBuffer::default();
        let msgs = fb.feed(&f);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].payload, vec![0xFF; 4]);
    }

    /// Vector captured from the real Redmi Buds 6 Lite with the (working) Python port.
    #[test]
    fn auth_matches_device() {
        let challenge = [0x77, 0x8d, 0xff, 0x24, 0xdb, 0x83, 0x23, 0x89, 0x97, 0x1c, 0x7b, 0x34, 0xb0, 0x6e, 0xb5, 0x12];
        let expected = [0xc9, 0x51, 0x96, 0x0d, 0x40, 0xbe, 0x3e, 0x53, 0xde, 0xe3, 0x1d, 0x7a, 0x7d, 0x25, 0x94, 0x7c];
        assert_eq!(compute_challenge_response(&challenge), expected);
    }
}
