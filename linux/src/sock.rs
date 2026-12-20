//! Raw Linux Bluetooth sockets: an SDP lookup for the RFCOMM channel, then RFCOMM itself.
//! Needs no root and no BlueZ profile registration.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::time::Duration;

const BTPROTO_L2CAP: libc::c_int = 0;
const BTPROTO_RFCOMM: libc::c_int = 3;
const PSM_SDP: u16 = 1;

#[repr(C)]
struct SockaddrL2 {
    family: u16,
    psm: u16,
    bdaddr: [u8; 6],
    cid: u16,
    bdaddr_type: u8,
}

#[repr(C)]
struct SockaddrRc {
    family: u16,
    bdaddr: [u8; 6],
    channel: u8,
}

/// "AA:BB:CC:DD:EE:FF" to the kernel's little-endian byte order.
pub fn parse_addr(s: &str) -> Option<[u8; 6]> {
    let mut out = [0u8; 6];
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    for (o, p) in out.iter_mut().rev().zip(parts) {
        *o = u8::from_str_radix(p, 16).ok()?;
    }
    Some(out)
}

fn socket(kind: libc::c_int, proto: libc::c_int) -> io::Result<File> {
    // SAFETY: plain syscall; the descriptor is checked and then owned by the File.
    unsafe {
        let fd = libc::socket(libc::AF_BLUETOOTH, kind | libc::SOCK_CLOEXEC, proto);
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(File::from_raw_fd(fd)) }
    }
}

fn set_timeout(f: &File, opt: libc::c_int, t: Duration) -> io::Result<()> {
    let tv = libc::timeval { tv_sec: t.as_secs() as _, tv_usec: 0 };
    // SAFETY: tv outlives the call and its size is passed correctly.
    let r = unsafe {
        libc::setsockopt(f.as_raw_fd(), libc::SOL_SOCKET, opt, (&raw const tv).cast(), size_of::<libc::timeval>() as _)
    };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn connect<T>(f: &File, addr: &T) -> io::Result<()> {
    // SAFETY: T is one of the repr(C) sockaddr structs above, passed with its own size.
    let r = unsafe { libc::connect(f.as_raw_fd(), (addr as *const T).cast(), size_of::<T>() as _) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

pub fn shutdown(f: &File) {
    // SAFETY: plain syscall on a descriptor we own.
    unsafe {
        libc::shutdown(f.as_raw_fd(), libc::SHUT_RDWR);
    }
}

pub fn rfcomm_connect(bdaddr: [u8; 6], channel: u8) -> io::Result<File> {
    let f = socket(libc::SOCK_STREAM, BTPROTO_RFCOMM)?;
    set_timeout(&f, libc::SO_SNDTIMEO, Duration::from_secs(10))?;
    connect(&f, &SockaddrRc { family: libc::AF_BLUETOOTH as u16, bdaddr, channel })?;
    Ok(f)
}

/// Ask the device which RFCOMM channel serves a 16-bit service UUID.
pub fn find_channel(bdaddr: [u8; 6], uuid: u16) -> io::Result<Option<u8>> {
    let mut f = socket(libc::SOCK_SEQPACKET, BTPROTO_L2CAP)?;
    set_timeout(&f, libc::SO_SNDTIMEO, Duration::from_secs(10))?;
    set_timeout(&f, libc::SO_RCVTIMEO, Duration::from_secs(5))?;
    let addr = SockaddrL2 { family: libc::AF_BLUETOOTH as u16, psm: PSM_SDP.to_le(), bdaddr, cid: 0, bdaddr_type: 0 };
    connect(&f, &addr)?;

    let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad SDP reply");
    let mut attrs = Vec::new();
    let mut cont = vec![0u8];
    for tid in 1..=32u16 {
        f.write_all(&sdp_request(tid, uuid, &cont))?;
        let mut buf = [0u8; 4096];
        let n = f.read(&mut buf)?;
        let (part, next) = sdp_reply(&buf[..n], tid).ok_or_else(bad)?;
        attrs.extend_from_slice(part);
        if next == [0] {
            return Ok(rfcomm_channel(&attrs));
        }
        cont = next.to_vec();
    }
    Err(bad())
}

/// ServiceSearchAttributeRequest for ProtocolDescriptorList (attribute 4).
fn sdp_request(tid: u16, uuid: u16, cont: &[u8]) -> Vec<u8> {
    let [uh, ul] = uuid.to_be_bytes();
    let mut p = vec![0x35, 0x03, 0x19, uh, ul, 0x04, 0x00, 0x35, 0x03, 0x09, 0x00, 0x04];
    p.extend_from_slice(cont);
    let mut out = vec![0x06];
    out.extend_from_slice(&tid.to_be_bytes());
    out.extend_from_slice(&(p.len() as u16).to_be_bytes());
    out.extend(p);
    out
}

/// Split a reply into its attribute bytes and its continuation state.
fn sdp_reply(r: &[u8], tid: u16) -> Option<(&[u8], &[u8])> {
    if *r.first()? != 0x07 || r.get(1..3)? != tid.to_be_bytes() {
        return None;
    }
    let n = u16::from_be_bytes([*r.get(5)?, *r.get(6)?]) as usize;
    let part = r.get(7..7 + n)?;
    let cont = r.get(7 + n..)?;
    let len = *cont.first()? as usize;
    Some((part, cont.get(..1 + len)?))
}

#[derive(Debug, PartialEq)]
enum Item {
    Uuid(u32),
    U8(u8),
    Other,
}

/// Flatten nested SDP data elements into a list, in order.
fn flatten(mut d: &[u8], depth: u8, out: &mut Vec<Item>) -> Option<()> {
    while let Some((&h, rest)) = d.split_first() {
        let (kind, size) = (h >> 3, h & 7);
        let (len, rest) = match size {
            0 if kind == 0 => (0, rest),
            0..=4 => (1usize << size, rest),
            _ => {
                let w = 1usize << (size - 5);
                let len = rest.get(..w)?.iter().fold(0usize, |a, b| a << 8 | *b as usize);
                (len, &rest[w..])
            }
        };
        let body = rest.get(..len)?;
        match kind {
            6 | 7 if depth < 8 => flatten(body, depth + 1, out)?,
            3 if len >= 2 => {
                // 16-bit as is; 32- and 128-bit UUIDs carry the short id in their first 4 bytes
                let short = if len == 2 { body } else { &body[..4] };
                out.push(Item::Uuid(short.iter().fold(0, |a, b| a << 8 | *b as u32)));
            }
            1 if len == 1 => out.push(Item::U8(body[0])),
            _ => out.push(Item::Other),
        }
        d = &rest[len..];
    }
    Some(())
}

fn rfcomm_channel(attrs: &[u8]) -> Option<u8> {
    let mut items = Vec::new();
    flatten(attrs, 0, &mut items)?;
    items.windows(2).find_map(|w| match w {
        [Item::Uuid(3), Item::U8(ch)] if (1..=30).contains(ch) => Some(*ch),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: [u8; 21] = [
        0x35, 0x13, 0x35, 0x11, 0x09, 0x00, 0x04, 0x35, 0x0C, 0x35, 0x03, 0x19, 0x01, 0x00, 0x35, 0x05, 0x19, 0x00, 0x03,
        0x08, 0x0B,
    ];

    #[test]
    fn address_is_reversed() {
        assert_eq!(parse_addr("01:02:03:04:05:AF"), Some([0xAF, 5, 4, 3, 2, 1]));
        assert_eq!(parse_addr("01:02"), None);
    }

    #[test]
    fn sizes_match_kernel() {
        assert_eq!((size_of::<SockaddrL2>(), size_of::<SockaddrRc>()), (14, 10));
    }

    #[test]
    fn finds_channel() {
        assert_eq!(rfcomm_channel(&LIST), Some(11));
        assert_eq!(rfcomm_channel(&[0x35, 0x00]), None);
        // truncated or hostile input must not panic
        for n in 0..LIST.len() {
            let _ = rfcomm_channel(&LIST[..n]);
        }
        assert_eq!(rfcomm_channel(&[0x37, 0xFF, 0xFF, 0xFF, 0xFF]), None);
    }

    #[test]
    fn splits_reply() {
        let r = [0x07, 0, 1, 0, 7, 0, 2, 0xAA, 0xBB, 2, 9, 8];
        assert_eq!(sdp_reply(&r, 1), Some((&[0xAA, 0xBB][..], &[2, 9, 8][..])));
        assert_eq!(sdp_reply(&r, 2), None);
        assert_eq!(sdp_reply(&r[..8], 1), None);
    }
}
