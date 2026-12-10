//! Raw declarations for the QNX 8.0 kernel calls and structures this crate
//! uses, written from the SDP 8.0 headers (`sys/neutrino.h`, `sys/iomsg.h`,
//! `sys/pathmgr.h`, `sys/dispatch.h`, `sys/siginfo.h`).
//!
//! We declare these ourselves instead of using the `libc` crate's copies
//! because on QNX 8.0 a receive ID (`rcvid_t`) is 64 bits wide, while `libc`
//! 0.2.x still declares it as `c_int` for `MsgReply`, `MsgRead`, `MsgError`
//! and friends (see rust-lang/libc#5571). Passing a truncated rcvid replies to
//! the wrong client or fails with ESRCH, so every function here that takes a
//! receive ID takes an `i64`.
//!
//! The `tests/layout` program in this repository checks every struct below
//! against the C compiler's view of the same struct on a real QNX target.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

#[allow(unused_imports)]
use core::ffi::{c_char, c_int, c_long, c_uint, c_void};

pub type rcvid_t = i64;

/// `struct _msg_info64` (`_msg_info` on 64-bit targets).
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct msg_info {
    pub nd: u32,
    pub srcnd: u32,
    pub pid: i32,
    pub tid: i32,
    pub chid: i32,
    pub scoid: i32,
    pub coid: i32,
    pub priority: i16,
    pub flags: i16,
    pub msglen: isize,
    pub srcmsglen: isize,
    pub dstmsglen: isize,
    pub type_id: u32,
    pub reserved: u32,
}

/// `struct _pulse`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct pulse {
    pub type_: u16,
    pub subtype: u16,
    pub code: i8,
    pub zero: [u8; 3],
    pub value: usize, // union sigval (int or pointer); 8 bytes on 64-bit
    pub scoid: i32,
}

/// `struct sigevent`, laid out so SIGEV_PULSE can be built from Rust (the
/// `libc` crate keeps `sigev_code`/`sigev_priority` private).
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct sigevent {
    pub sigev_notify: c_int,
    pub _pad0: c_int,
    /// First union: the connection ID for SIGEV_PULSE. The union holds a
    /// pointer, so it starts at offset 8 and is 8 bytes wide.
    pub sigev_coid: c_int,
    pub _pad1: c_int,
    pub sigev_value: usize,
    pub sigev_code: i16,
    pub sigev_priority: i16,
    pub _pad2: c_int,
}

/// `name_attach_t`.
#[repr(C)]
pub struct name_attach_t {
    pub dpp: *mut c_void,
    pub chid: c_int,
    pub mntid: c_int,
    pub zero: [c_int; 2],
}

/// `struct _io_connect` (fixed part; the path follows).
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_connect {
    pub type_: u16,
    pub subtype: u16,
    pub file_type: u32,
    pub reply_max: u16,
    pub entry_max: u16,
    pub reserved: u32,
    pub handle: u32,
    pub ioflag: u32,
    pub mode: u32,
    pub sflag: u16,
    pub access: u16,
    pub dirfd: u16,
    pub path_len: u16,
    pub eflag: u8,
    pub extra_type: u8,
    pub extra_len: u16,
}

/// `struct _io_read` / `_io_write` (same header layout; write data follows).
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_rw {
    pub type_: u16,
    pub combine_len: u16,
    pub nbytes: u32,
    pub xtype: u32,
    pub nbytes_hi: u32,
}

/// `struct _io_devctl`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_devctl {
    pub type_: u16,
    pub combine_len: u16,
    pub dcmd: i32,
    pub nbytes: u32,
    pub zero: i32,
}

/// `struct _io_devctl_reply`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_devctl_reply {
    pub zero: u32,
    pub ret_val: i32,
    pub nbytes: u32,
    pub zero2: i32,
}

/// `struct _io_lseek`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_lseek {
    pub type_: u16,
    pub combine_len: u16,
    pub whence: i16,
    pub flags: u16,
    pub offset: u64,
}

/// `struct _io_combine`: the common header of every I/O message.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_combine {
    pub type_: u16,
    pub combine_len: u16,
}

// Message types (sys/iomsg.h, enum _io__Uint16types).
pub const _IO_BASE: u16 = 0x100;
pub const _IO_MAX: u16 = 0x1FF;
pub const _IO_CONNECT: u16 = 0x100;
pub const _IO_READ: u16 = 0x101;
pub const _IO_WRITE: u16 = 0x102;
pub const _IO_STAT: u16 = 0x104;
pub const _IO_NOTIFY: u16 = 0x105;
pub const _IO_DEVCTL: u16 = 0x106;
pub const _IO_PATHCONF: u16 = 0x108;
pub const _IO_LSEEK: u16 = 0x109;
pub const _IO_CHMOD: u16 = 0x10A;
pub const _IO_CHOWN: u16 = 0x10B;
pub const _IO_UTIME: u16 = 0x10C;
pub const _IO_OPENFD: u16 = 0x10D;
pub const _IO_FDINFO: u16 = 0x10E;
pub const _IO_LOCK: u16 = 0x10F;
pub const _IO_SPACE: u16 = 0x110;
pub const _IO_SHUTDOWN: u16 = 0x111;
pub const _IO_MMAP: u16 = 0x112;
pub const _IO_MSG: u16 = 0x113;
pub const _IO_DUP: u16 = 0x115;
pub const _IO_CLOSE: u16 = 0x116;
pub const _IO_SYNC: u16 = 0x119;
pub const _IO_POWER: u16 = 0x11A;
pub const _IO_ACL: u16 = 0x11B;
pub const _IO_READ64: u16 = 0x11E;
pub const _IO_WRITE64: u16 = 0x11F;
pub const _IO_UTIME64: u16 = 0x121;

// _io_connect subtypes.
pub const _IO_CONNECT_COMBINE: u16 = 0;
pub const _IO_CONNECT_COMBINE_CLOSE: u16 = 1;
pub const _IO_CONNECT_OPEN: u16 = 2;
pub const _IO_CONNECT_UNLINK: u16 = 3;

pub const _IO_XTYPE_NONE: u32 = 0;
pub const _IO_XTYPE_OFFSET: u32 = 5;
pub const _IO_XTYPE_MASK: u32 = 0xff;

// Pulses.
pub const _PULSE_TYPE: u16 = 0;
pub const _PULSE_CODE_UNBLOCK: i8 = -32;
pub const _PULSE_CODE_DISCONNECT: i8 = -33;
pub const _PULSE_CODE_THREADDEATH: i8 = -34;
pub const _PULSE_CODE_COIDDEATH: i8 = -35;
pub const _PULSE_CODE_MINAVAIL: i8 = 0;
pub const _PULSE_CODE_MAXAVAIL: i8 = 127;

// Channel flags.
pub const _NTO_CHF_FIXED_PRIORITY: c_uint = 0x0001;
pub const _NTO_CHF_UNBLOCK: c_uint = 0x0002;
pub const _NTO_CHF_THREAD_DEATH: c_uint = 0x0004;
pub const _NTO_CHF_DISCONNECT: c_uint = 0x0008;
pub const _NTO_CHF_COID_DISCONNECT: c_uint = 0x0040;
pub const _NTO_CHF_PRIVATE: c_uint = 0x1000;

pub const _NTO_SIDE_CHANNEL: c_int = 0x4000_0000;
pub const _NTO_COF_CLOEXEC: c_int = 0x0001;
pub const ND_LOCAL_NODE: u32 = 0;

pub const SIGEV_PULSE: c_int = 4;
pub const SIGEV_PULSE_PRIO_INHERIT: i16 = -1;

// sys/ftype.h
pub const _FTYPE_ANY: c_uint = 0;
pub const _FTYPE_FILE: c_uint = 1;

// sys/pathmgr.h
pub const PATHMGR_FLAG_BEFORE: c_uint = 0x0001;
pub const PATHMGR_FLAG_AFTER: c_uint = 0x0002;
pub const PATHMGR_FLAG_OPAQUE: c_uint = 0x0004;
pub const PATHMGR_FLAG_FTYPEONLY: c_uint = 0x0008;
pub const PATHMGR_FLAG_DIR: c_uint = 0x0100;
pub const PATHMGR_FLAG_SELF: c_uint = 0x0200;

pub const NAME_FLAG_ATTACH_GLOBAL: c_uint = 0x0002;

// ThreadCtl
pub const _NTO_TCTL_IO: c_int = 14;
pub const _NTO_TCTL_RUNMASK: c_int = 4;

#[cfg(target_os = "qnx")]
extern "C" {
    // The *_r variants return -errno instead of setting errno.
    pub fn ChannelCreate_r(flags: c_uint) -> c_int;
    pub fn ChannelDestroy_r(chid: c_int) -> c_int;
    pub fn ConnectAttach_r(nd: u32, pid: i32, chid: c_int, index: c_uint, flags: c_int) -> c_int;
    pub fn ConnectDetach_r(coid: c_int) -> c_int;
    pub fn MsgSend_r(coid: c_int, smsg: *const c_void, sbytes: usize, rmsg: *mut c_void, rbytes: usize) -> c_long;
    pub fn MsgSendv_r(
        coid: c_int,
        siov: *const libc::iovec,
        sparts: usize,
        riov: *const libc::iovec,
        rparts: usize,
    ) -> c_long;
    pub fn MsgReceive_r(chid: c_int, msg: *mut c_void, bytes: usize, info: *mut msg_info) -> rcvid_t;
    pub fn MsgReply_r(rcvid: rcvid_t, status: c_long, msg: *const c_void, bytes: usize) -> c_int;
    pub fn MsgReplyv_r(rcvid: rcvid_t, status: c_long, iov: *const libc::iovec, parts: usize) -> c_int;
    pub fn MsgError_r(rcvid: rcvid_t, err: c_int) -> c_int;
    pub fn MsgRead_r(rcvid: rcvid_t, msg: *mut c_void, bytes: usize, offset: usize) -> isize;
    pub fn MsgWrite_r(rcvid: rcvid_t, msg: *const c_void, bytes: usize, offset: usize) -> isize;
    pub fn MsgSendPulse_r(coid: c_int, priority: c_int, code: c_int, value: c_long) -> c_int;
    pub fn MsgDeliverEvent_r(rcvid: rcvid_t, event: *const sigevent) -> c_int;
    pub fn MsgRegisterEvent(event: *mut sigevent, coid: c_int) -> c_int;

    pub fn pathmgr_link(
        path: *const c_char,
        nd: u32,
        pid: i32,
        chid: c_int,
        handle: c_uint,
        file_type: c_uint,
        flags: c_uint,
    ) -> c_int;
    pub fn name_attach(dpp: *mut c_void, path: *const c_char, flags: c_uint) -> *mut name_attach_t;
    pub fn name_detach(attach: *mut name_attach_t, flags: c_uint) -> c_int;
    pub fn name_open(name: *const c_char, flags: c_int) -> c_int;
    pub fn name_close(coid: c_int) -> c_int;

    pub fn timer_create(clock_id: libc::clockid_t, evp: *const sigevent, timerid: *mut libc::timer_t) -> c_int;
    pub fn ThreadCtl(cmd: c_int, data: *mut c_void) -> c_int;
}

/// `struct __stat_t64_2008`: what a 64-bit client's `stat()` expects back.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct stat_t64_2008 {
    pub st_ino: u64,
    pub st_size: i64,
    pub st_dev: u32,
    pub st_rdev: u32,
    pub st_uid: i32,
    pub st_gid: i32,
    pub old_st_mtime: i32,
    pub old_st_atime: i32,
    pub old_st_ctime: i32,
    pub st_mode: u32,
    pub st_nlink: u32,
    pub st_blocksize: i32,
    pub st_nblocks: i32,
    pub st_blksize: i32,
    pub st_blocks: i64,
    pub st_mtim: [i64; 2],
    pub st_atim: [i64; 2],
    pub st_ctim: [i64; 2],
}

/// `struct _io_stat` request.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_stat {
    pub type_: u16,
    pub combine_len: u16,
    pub format: u32,
}

pub const _STAT_FORM_UNSET: u32 = 0;
pub const _STAT_FORM_T64_2008: u32 = 3;

/// `struct _io_dup`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct io_dup {
    pub type_: u16,
    pub combine_len: u16,
    pub info: msg_info_hdr,
    pub handle: u64,
}

pub const _NTO_DUPFD_VERIFY: c_int = 5;

/// `struct _client_able`: one ability to test in `ConnectClientInfoExtraArgs`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct client_able {
    pub ability: u32,
    pub flags: u32,
    pub range_lo: u64,
    pub range_hi: u64,
}

#[cfg(target_os = "qnx")]
extern "C" {
    pub fn ConnectClientInfoAble(
        scoid: c_int,
        info_pp: *mut *mut c_void,
        flags: c_int,
        abilities: *mut client_able,
        nable: c_int,
    ) -> c_int;
    pub fn procmgr_ability_lookup(name: *const c_char) -> c_int;
    pub fn ConnectDupFd_r(op: c_int, dstpid: *mut u64, handle: *mut u64, srvpid: *mut i32, info: *mut msg_info_hdr) -> c_int;
}

/// `struct _msg_info_hdr`.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct msg_info_hdr {
    pub nd: u32,
    pub srcnd: u32,
    pub pid: i32,
    pub tid: i32,
    pub chid: i32,
    pub scoid: i32,
    pub coid: i32,
}

pub const S_IFCHR: u32 = 0o020000;
pub const S_IFREG: u32 = 0o100000;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct itimerspec {
    pub it_interval: libc::timespec,
    pub it_value: libc::timespec,
}

#[cfg(target_os = "qnx")]
extern "C" {
    pub fn timer_settime(id: libc::timer_t, flags: core::ffi::c_int, value: *const itimerspec, old: *mut itimerspec) -> core::ffi::c_int;
    pub fn timer_delete(id: libc::timer_t) -> core::ffi::c_int;
}
