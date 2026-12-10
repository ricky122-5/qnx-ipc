//! Parsing of QNX I/O protocol messages. Pure Rust with no kernel calls, so
//! it builds and is tested on any host.

use crate::error::{Errno, Result};
use crate::sys;
use bytemuck::Pod;

/// Copy a `T` out of `data` at `offset`, failing with EBADMSG instead of
/// reading past the end. Every message field the crate looks at goes
/// through here.
pub fn decode_at<T: Pod>(data: &[u8], offset: usize) -> Result<T> {
    let size = core::mem::size_of::<T>();
    let end = offset.checked_add(size).ok_or(Errno::EBADMSG)?;
    let bytes = data.get(offset..end).ok_or(Errno::EBADMSG)?;
    Ok(bytemuck::pod_read_unaligned(bytes))
}

/// The path in a connect message, checked against the message's length.
pub fn connect_path<'a>(data: &'a [u8], hdr: &sys::io_connect) -> Result<&'a str> {
    let start = core::mem::size_of::<sys::io_connect>();
    let len = hdr.path_len as usize; // includes the NUL
    if len == 0 {
        return Err(Errno::EBADMSG);
    }
    let bytes = data.get(start..start + len).ok_or(Errno::EBADMSG)?;
    let (nul, path) = bytes.split_last().ok_or(Errno::EBADMSG)?;
    if *nul != 0 {
        return Err(Errno::EBADMSG);
    }
    core::str::from_utf8(path).map_err(|_| Errno::EBADMSG)
}

pub fn combine_offset(hdr: &sys::io_connect) -> usize {
    let end = core::mem::size_of::<sys::io_connect>() + hdr.path_len as usize;
    (end + 7) & !7
}

// --- devctl command encoding (sys/dcmd_misc.h, devctl.h) -------------------

pub const DEVDIR_NONE: u32 = 0;
pub const DEVDIR_TO: u32 = 0x8000_0000;
pub const DEVDIR_FROM: u32 = 0x4000_0000;
pub const DEVDIR_TOFROM: u32 = DEVDIR_TO | DEVDIR_FROM;

/// `__DIOF(class, cmd, T)`: a command that reads a `T` from the device.
pub const fn dcmd_from<T>(class: u32, cmd: u32) -> u32 {
    DEVDIR_FROM | ((core::mem::size_of::<T>() as u32 & 0x3fff) << 16) | (class << 8) | cmd
}
/// `__DIOT(class, cmd, T)`: a command that sends a `T` to the device.
pub const fn dcmd_to<T>(class: u32, cmd: u32) -> u32 {
    DEVDIR_TO | ((core::mem::size_of::<T>() as u32 & 0x3fff) << 16) | (class << 8) | cmd
}
/// `__DIOTF(class, cmd, T)`.
pub const fn dcmd_tofrom<T>(class: u32, cmd: u32) -> u32 {
    DEVDIR_TOFROM | ((core::mem::size_of::<T>() as u32 & 0x3fff) << 16) | (class << 8) | cmd
}

/// `_DCMD_MISC`, the class for application-defined commands.
pub const DCMD_MISC: u32 = 0x05;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys;

    fn connect_msg(path: &str, subtype: u16, tail: &[u8]) -> Vec<u8> {
        let hdr = sys::io_connect {
            type_: sys::_IO_CONNECT,
            subtype,
            path_len: path.len() as u16 + 1,
            ioflag: 1,
            ..Default::default()
        };
        let mut v = bytemuck::bytes_of(&hdr).to_vec();
        v.extend_from_slice(path.as_bytes());
        v.push(0);
        while v.len() % 8 != 0 {
            v.push(0);
        }
        v.extend_from_slice(tail);
        v
    }

    #[test]
    fn parses_connect_path_and_combine() {
        let stat = sys::io_stat { type_: sys::_IO_STAT, combine_len: 8, format: 0 };
        let m = connect_msg("abc", sys::_IO_CONNECT_COMBINE_CLOSE, bytemuck::bytes_of(&stat));
        let hdr: sys::io_connect = decode_at(&m, 0).unwrap();
        assert_eq!(connect_path(&m, &hdr).unwrap(), "abc");
        let off = combine_offset(&hdr);
        assert_eq!(off % 8, 0);
        let s: sys::io_stat = decode_at(&m, off).unwrap();
        assert_eq!(s.type_, sys::_IO_STAT);
    }

    #[test]
    fn rejects_lying_path_len() {
        let mut m = connect_msg("abc", sys::_IO_CONNECT_OPEN, &[]);
        // Claim a 4000-byte path in a 40-byte message.
        let mut hdr: sys::io_connect = decode_at(&m, 0).unwrap();
        hdr.path_len = 4000;
        m[..core::mem::size_of::<sys::io_connect>()].copy_from_slice(bytemuck::bytes_of(&hdr));
        assert_eq!(connect_path(&m, &hdr), Err(Errno::EBADMSG));
    }

    #[test]
    fn rejects_unterminated_path() {
        let mut m = connect_msg("abc", sys::_IO_CONNECT_OPEN, &[]);
        let at = core::mem::size_of::<sys::io_connect>() + 3;
        m[at] = b'x';
        let hdr: sys::io_connect = decode_at(&m, 0).unwrap();
        assert_eq!(connect_path(&m, &hdr), Err(Errno::EBADMSG));
    }

    #[test]
    fn truncated_messages_never_decode() {
        let m = connect_msg("", sys::_IO_CONNECT_OPEN, &[]);
        for cut in 0..core::mem::size_of::<sys::io_connect>() {
            assert!(decode_at::<sys::io_connect>(&m[..cut], 0).is_err());
        }
        assert!(decode_at::<sys::io_rw>(&[0u8; 15], 0).is_err());
        assert!(decode_at::<sys::io_rw>(&[0u8; 16], usize::MAX - 3).is_err());
    }

    #[test]
    fn dcmd_encoding_matches_c_macros() {
        // __DIOF(_DCMD_MISC, 1, uint32_t) == 0x40040501
        assert_eq!(dcmd_from::<u32>(DCMD_MISC, 1), 0x4004_0501);
        // __DIOT(_DCMD_MISC, 2, uint64_t) == 0x80080502
        assert_eq!(dcmd_to::<u64>(DCMD_MISC, 2), 0x8008_0502);
    }
}
