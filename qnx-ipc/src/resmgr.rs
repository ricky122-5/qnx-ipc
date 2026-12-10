//! Resource managers: serve a path such as `/dev/sensor` so that ordinary
//! programs can `open`, `read`, `write`, `devctl`, `stat` and `close` it, the
//! way QNX drivers and services work.
//!
//! This is a pure-Rust implementation of the resource-manager side of the
//! QNX I/O protocol (`sys/iomsg.h`) on top of [`Channel`]. You implement
//! [`Handler`]; the [`ResourceManager`] registers the path with the process
//! manager (`pathmgr_link`), receives every message, checks its length
//! before touching it, keeps per-open state (the "OCB"), tracks file
//! offsets, and always replies, even when your code returns an error.

use crate::error::{Errno, Result};
use crate::proto::{combine_offset, connect_path, decode_at};
use crate::msg::{Channel, Connection, MsgInfo, Pulse, Received, Request};
use crate::sys;
use std::collections::HashMap;
use std::ffi::CString;

/// What a client asked for when it opened the path.
#[derive(Debug)]
pub struct Open<'a> {
    /// Path below the registered one ("" for the path itself).
    pub path: &'a str,
    /// `O_*` flags, with the access mode turned into `_IO_FLAG_RD|_IO_FLAG_WR`.
    pub ioflag: u32,
    pub client: MsgInfo,
}

impl Open<'_> {
    pub fn wants_read(&self) -> bool {
        self.ioflag & 1 != 0
    }
    pub fn wants_write(&self) -> bool {
        self.ioflag & 2 != 0
    }
}

/// File attributes reported by `stat()`/`ls -l`.
#[derive(Debug, Clone, Copy)]
pub struct Stat {
    pub size: u64,
    /// Permission bits, such as 0o644.
    pub perms: u32,
    pub uid: i32,
    pub gid: i32,
}

impl Default for Stat {
    fn default() -> Self {
        Stat { size: 0, perms: 0o644, uid: 0, gid: 0 }
    }
}

/// Your device. `Handle` is the state kept for each open file descriptor.
///
/// Every method has a default, so a handler implements only what it serves.
/// Returning `Err(errno)` makes the client's call fail with that errno.
pub trait Handler {
    type Handle;

    fn open(&mut self, open: &Open) -> Result<Self::Handle>;

    /// Fill `buf` with data starting at `offset`; return how many bytes.
    /// Returning 0 means end of file.
    fn read(&mut self, _h: &mut Self::Handle, _offset: u64, _buf: &mut [u8]) -> Result<usize> {
        Err(Errno::ENOSYS)
    }

    /// Consume `data` written at `offset`; return how many bytes were taken.
    fn write(&mut self, _h: &mut Self::Handle, _offset: u64, _data: &[u8]) -> Result<usize> {
        Err(Errno::ENOSYS)
    }

    /// Device control. `input` holds the bytes the client sent (for
    /// "to device" commands); push reply bytes into `output` (for "from
    /// device" commands). The `i32` is the client's `dev_info` result.
    fn devctl(&mut self, _h: &mut Self::Handle, _dcmd: u32, _input: &[u8], _output: &mut Vec<u8>) -> Result<i32> {
        Err(Errno::ENOTTY)
    }

    /// Messages that are not I/O messages (first `u16` outside
    /// 0x100-0x1FF), sent with `MsgSend` on the open file descriptor. This is
    /// the zero-copy fast path next to the POSIX one. The default refuses.
    fn message(&mut self, _h: &mut Self::Handle, req: Request) -> Result<()> {
        req.fail(Errno::ENOSYS)
    }

    fn stat(&mut self, _h: &Self::Handle) -> Stat {
        Stat::default()
    }

    fn close(&mut self, _h: Self::Handle) {}

    /// Pulses with a user code (0-127), for example from a [`crate::rt::PulseTimer`].
    fn pulse(&mut self, _pulse: Pulse) {}
}

struct Ocb<H> {
    handle: H,
    offset: u64,
    ioflag: u32,
}

/// Open control blocks, keyed by the client connection they arrived on.
/// `dup()` makes two connections share one OCB (and so one file offset),
/// which is why entries are reference counted.
struct OcbTable<H> {
    by_conn: HashMap<(i32, i32), u64>,
    slots: HashMap<u64, (Ocb<H>, usize)>,
    next: u64,
}

impl<H> OcbTable<H> {
    fn new() -> Self {
        OcbTable { by_conn: HashMap::new(), slots: HashMap::new(), next: 1 }
    }
    fn len(&self) -> usize {
        self.slots.len()
    }
    fn get_mut(&mut self, key: &(i32, i32)) -> Option<&mut Ocb<H>> {
        let id = self.by_conn.get(key)?;
        self.slots.get_mut(id).map(|s| &mut s.0)
    }
    /// Attach a new OCB to `key`. Returns the handle it replaced, if that
    /// was the last reference to it.
    fn insert(&mut self, key: (i32, i32), ocb: Ocb<H>) -> Option<H> {
        let old = self.remove(&key);
        let id = self.next;
        self.next += 1;
        self.slots.insert(id, (ocb, 1));
        self.by_conn.insert(key, id);
        old
    }
    /// Make `to` share the OCB of `from`. Returns any handle `to` dropped.
    fn share(&mut self, from: &(i32, i32), to: (i32, i32)) -> core::result::Result<Option<H>, Errno> {
        let id = *self.by_conn.get(from).ok_or(Errno::EBADF)?;
        if from == &to {
            return Ok(None);
        }
        let old = self.remove(&to);
        if let Some(slot) = self.slots.get_mut(&id) {
            slot.1 += 1;
            self.by_conn.insert(to, id);
            Ok(old)
        } else {
            Err(Errno::EBADF)
        }
    }
    /// Detach `key`. Returns the handle if this was its last reference.
    fn remove(&mut self, key: &(i32, i32)) -> Option<H> {
        let id = self.by_conn.remove(key)?;
        let slot = self.slots.get_mut(&id)?;
        slot.1 -= 1;
        if slot.1 == 0 {
            self.slots.remove(&id).map(|(o, _)| o.handle)
        } else {
            None
        }
    }
    fn keys_of_scoid(&self, scoid: i32) -> Vec<(i32, i32)> {
        self.by_conn.keys().filter(|k| k.0 == scoid).copied().collect()
    }
}

/// How a registered path resolves (`PATHMGR_FLAG_*`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PathFlags(u32);

impl PathFlags {
    /// Let this process open its own path. By default the process manager
    /// never resolves a name to the process that registered it, so a server
    /// that opens its own device gets ENOENT. Tests that serve and open a
    /// path in one process need this.
    pub fn allow_self(mut self) -> Self {
        self.0 |= sys::PATHMGR_FLAG_SELF;
        self
    }
    /// Resolve before other servers registered at the same path.
    pub fn before(mut self) -> Self {
        self.0 |= sys::PATHMGR_FLAG_BEFORE;
        self
    }
    /// Resolve after other servers registered at the same path.
    pub fn after(mut self) -> Self {
        self.0 |= sys::PATHMGR_FLAG_AFTER;
        self
    }
}

/// Size of the receive buffer: enough for any connect message with a path,
/// and for small writes and devctls to arrive in one piece.
const RECV_BUF: usize = 8 * 1024;

pub struct ResourceManager<H: Handler> {
    handler: H,
    channel: Channel,
    path: String,
    ocbs: OcbTable<H::Handle>,
    max_write: usize,
    scratch: Vec<u8>,
    stats: Counters,
    trace: bool,
}

/// Message counters, for observability.
#[derive(Debug, Default, Clone, Copy)]
pub struct Counters {
    pub opens: u64,
    pub reads: u64,
    pub writes: u64,
    pub devctls: u64,
    pub messages: u64,
    pub rejected: u64,
    pub open_handles: usize,
}

impl<H: Handler> ResourceManager<H> {
    /// Register `path` (such as "/dev/sensor") and serve it with `handler`.
    /// Needs the `PROCMGR_AID_PATHSPACE` ability (root has it).
    pub fn new(path: &str, handler: H) -> Result<Self> {
        Self::with_path_flags(path, handler, PathFlags::default())
    }

    /// Like [`new`](Self::new), with options for how the path resolves.
    pub fn with_path_flags(path: &str, handler: H, flags: PathFlags) -> Result<Self> {
        let channel = Channel::new()?;
        let c = CString::new(path).map_err(|_| Errno::EINVAL)?;
        let pid = unsafe { libc::getpid() };
        let r = unsafe { sys::pathmgr_link(c.as_ptr(), sys::ND_LOCAL_NODE, pid, channel.id(), 0, sys::_FTYPE_ANY, flags.0) };
        if r == -1 {
            return Err(Errno::last());
        }
        Ok(ResourceManager {
            handler,
            channel,
            path: path.to_string(),
            ocbs: OcbTable::new(),
            max_write: 64 * 1024,
            scratch: vec![0; 64 * 1024],
            stats: Counters::default(),
            trace: std::env::var_os("QNX_IPC_TRACE").is_some(),
        })
    }

    /// Largest single write accepted (default 64 KiB); bigger ones fail with EFBIG.
    pub fn max_write(mut self, bytes: usize) -> Self {
        self.max_write = bytes;
        self
    }

    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn handler(&self) -> &H {
        &self.handler
    }
    pub fn handler_mut(&mut self) -> &mut H {
        &mut self.handler
    }
    pub fn counters(&self) -> Counters {
        Counters { open_handles: self.ocbs.len(), ..self.stats }
    }

    /// A connection to this manager's own channel, for timers that should
    /// pulse it.
    pub fn connect_self(&self) -> Result<Connection> {
        self.channel.connect()
    }

    /// Serve forever.
    pub fn run(mut self) -> Result<()> {
        loop {
            self.serve_one()?;
        }
    }

    /// Receive and fully handle one message or pulse.
    pub fn serve_one(&mut self) -> Result<()> {
        let mut buf = [0u8; RECV_BUF];
        let received = self.channel.receive(&mut buf)?;
        match received {
            Received::Pulse(p) => {
                if p.is_disconnect() {
                    self.drop_scoid(p.scoid);
                } else if p.code >= 0 {
                    self.handler.pulse(p);
                }
                Ok(())
            }
            Received::Message(req) => {
                if let Err(e) = self.dispatch(req) {
                    // dispatch always replies; this is only a failed reply
                    // (the client died meanwhile), which is not our error.
                    if e != Errno::ESRCH {
                        return Err(e);
                    }
                }
                Ok(())
            }
        }
    }

    fn drop_scoid(&mut self, scoid: i32) {
        for k in self.ocbs.keys_of_scoid(scoid) {
            if let Some(h) = self.ocbs.remove(&k) {
                self.handler.close(h);
            }
        }
    }

    fn dispatch(&mut self, req: Request) -> Result<()> {
        let key = (req.info().scoid, req.info().coid);
        let Some(ty) = req.msg_type() else {
            self.stats.rejected += 1;
            return req.fail(Errno::EBADMSG);
        };
        if ty == sys::_IO_CONNECT {
            return self.connect(req, key);
        }
        if !(sys::_IO_BASE..=sys::_IO_MAX).contains(&ty) {
            self.stats.messages += 1;
            let Some(ocb) = self.ocbs.get_mut(&key) else {
                return req.fail(Errno::EBADF);
            };
            return match self.handler.message(&mut ocb.handle, req) {
                Ok(()) => Ok(()),
                // The handler consumed the request, so it was answered.
                Err(_) => Ok(()),
            };
        }
        let data = req.data();
        let reply = self.io(ty, data, 0, key, &req);
        self.finish(req, reply)
    }

    /// Handle an _IO_CONNECT: an open, or an open combined with one I/O
    /// message (how `stat()` on a path arrives).
    fn connect(&mut self, req: Request, key: (i32, i32)) -> Result<()> {
        let data = req.data();
        let hdr: sys::io_connect = match decode_at(data, 0) {
            Ok(h) => h,
            Err(e) => return self.reject(req, e),
        };
        let path = match connect_path(data, &hdr) {
            Ok(p) => p,
            Err(e) => return self.reject(req, e),
        };
        if self.trace {
            eprintln!("qnx-ipc: {}: connect subtype={} ioflag=0x{:x} path={path:?}", self.path, hdr.subtype, hdr.ioflag);
        }
        match hdr.subtype {
            sys::_IO_CONNECT_OPEN | sys::_IO_CONNECT_COMBINE | sys::_IO_CONNECT_COMBINE_CLOSE => {}
            _ => return req.fail(Errno::ENOSYS),
        }
        if !path.is_empty() {
            // We serve one node, not a directory.
            return req.fail(Errno::ENOENT);
        }
        let open = Open { path, ioflag: hdr.ioflag, client: *req.info() };
        let handle = match self.handler.open(&open) {
            Ok(h) => h,
            Err(e) => return req.fail(e),
        };
        self.stats.opens += 1;
        if let Some(old) = self.ocbs.insert(key, Ocb { handle, offset: 0, ioflag: hdr.ioflag }) {
            self.handler.close(old);
        }
        if hdr.subtype == sys::_IO_CONNECT_OPEN {
            return req.reply(0, &[]);
        }
        // Combined message: the I/O message follows the path, 8-aligned.
        let off = combine_offset(&hdr);
        let reply = match data.get(off..off + 2) {
            Some(t) => {
                let ty = u16::from_ne_bytes([t[0], t[1]]);
                self.io(ty, data, off, key, &req)
            }
            None => Err(Errno::EBADMSG),
        };
        if hdr.subtype == sys::_IO_CONNECT_COMBINE_CLOSE {
            if let Some(h) = self.ocbs.remove(&key) {
                self.handler.close(h);
            }
        }
        self.finish(req, reply)
    }

    fn reject(&mut self, req: Request, e: Errno) -> Result<()> {
        self.stats.rejected += 1;
        req.fail(e)
    }

    fn finish(&mut self, req: Request, reply: Result<Reply>) -> Result<()> {
        match reply {
            Ok(Reply::Status(s)) => req.reply(s, &[]),
            Ok(Reply::Data(s, n)) => req.reply(s, &self.scratch[..n]),
            Ok(Reply::Parts(s, head, n)) => req.reply_parts(s, &[&head, &self.scratch[..n]]),
            Err(e) => {
                if e == Errno::EBADMSG {
                    self.stats.rejected += 1;
                }
                req.fail(e)
            }
        }
    }

    /// Handle one I/O message found at `off` in `data`.
    fn io(&mut self, ty: u16, data: &[u8], off: usize, key: (i32, i32), req: &Request) -> Result<Reply> {
        if self.trace {
            eprintln!("qnx-ipc: {}: io 0x{ty:03x} from scoid={} coid={}", self.path, key.0, key.1);
        }
        if ty == sys::_IO_DUP {
            return self.dup(data, off, key, req);
        }
        let ocb = self.ocbs.get_mut(&key).ok_or(Errno::EBADF)?;
        match ty {
            sys::_IO_READ | sys::_IO_READ64 => {
                let m: sys::io_rw = decode_at(data, off)?;
                if m.xtype & sys::_IO_XTYPE_MASK != sys::_IO_XTYPE_NONE
                    && m.xtype & sys::_IO_XTYPE_MASK != sys::_IO_XTYPE_OFFSET
                {
                    return Err(Errno::ENOSYS);
                }
                if ocb.ioflag & 1 == 0 {
                    return Err(Errno::EBADF);
                }
                let want = read_len(&m, ty).min(self.scratch.len()).min(req.info().dstmsglen);
                let (pos, explicit) = if m.xtype & sys::_IO_XTYPE_MASK == sys::_IO_XTYPE_OFFSET {
                    (decode_at::<u64>(data, off + core::mem::size_of::<sys::io_rw>())?, true)
                } else {
                    (ocb.offset, false)
                };
                let n = self.handler.read(&mut ocb.handle, pos, &mut self.scratch[..want])?.min(want);
                if !explicit {
                    ocb.offset += n as u64;
                }
                self.stats.reads += 1;
                Ok(Reply::Data(n as i64, n))
            }
            sys::_IO_WRITE | sys::_IO_WRITE64 => {
                let m: sys::io_rw = decode_at(data, off)?;
                if m.xtype & sys::_IO_XTYPE_MASK != sys::_IO_XTYPE_NONE {
                    return Err(Errno::ENOSYS);
                }
                if ocb.ioflag & 2 == 0 {
                    return Err(Errno::EBADF);
                }
                let len = read_len(&m, ty);
                if len > self.max_write {
                    return Err(Errno(libc::EFBIG));
                }
                let start = off + core::mem::size_of::<sys::io_rw>();
                // Bytes past the receive buffer are still in the client:
                // fetch them with MsgRead, bounded by what it really sent.
                if start + len > req.info().srcmsglen {
                    return Err(Errno::EBADMSG);
                }
                let mut owned;
                let payload: &[u8] = if start + len <= data.len() {
                    &data[start..start + len]
                } else {
                    owned = vec![0u8; len];
                    let got = req.read_at(start, &mut owned)?;
                    owned.truncate(got);
                    &owned
                };
                let pos = if ocb.ioflag & libc::O_APPEND as u32 != 0 {
                    self.handler.stat(&ocb.handle).size
                } else {
                    ocb.offset
                };
                let n = self.handler.write(&mut ocb.handle, pos, payload)?.min(payload.len());
                ocb.offset = pos + n as u64;
                self.stats.writes += 1;
                Ok(Reply::Status(n as i64))
            }
            sys::_IO_DEVCTL => {
                let m: sys::io_devctl = decode_at(data, off)?;
                let start = off + core::mem::size_of::<sys::io_devctl>();
                let to_dev = (m.dcmd as u32) & DEVDIR_TO != 0;
                let nbytes = m.nbytes as usize;
                let mut input = Vec::new();
                if to_dev && nbytes > 0 {
                    if start + nbytes > req.info().srcmsglen || nbytes > self.max_write {
                        return Err(Errno::EBADMSG);
                    }
                    input.resize(nbytes, 0);
                    if start + nbytes <= data.len() {
                        input.copy_from_slice(&data[start..start + nbytes]);
                    } else {
                        let got = req.read_at(start, &mut input)?;
                        input.truncate(got);
                    }
                }
                let mut output = Vec::new();
                let ret = self.handler.devctl(&mut ocb.handle, m.dcmd as u32, &input, &mut output)?;
                self.stats.devctls += 1;
                let room = req.info().dstmsglen.saturating_sub(core::mem::size_of::<sys::io_devctl_reply>());
                output.truncate(room.min(self.scratch.len()));
                let n = output.len();
                self.scratch[..n].copy_from_slice(&output);
                let head = sys::io_devctl_reply { zero: 0, ret_val: ret, nbytes: n as u32, zero2: 0 };
                Ok(Reply::Parts(0, bytemuck::bytes_of(&head).to_vec(), n))
            }
            sys::_IO_STAT => {
                let m: sys::io_stat = decode_at(data, off)?;
                if m.format != sys::_STAT_FORM_UNSET && m.format != sys::_STAT_FORM_T64_2008 {
                    return Err(Errno::ENOTSUP);
                }
                let s = self.handler.stat(&ocb.handle);
                let st = make_stat(&s);
                let bytes = bytemuck::bytes_of(&st);
                self.scratch[..bytes.len()].copy_from_slice(bytes);
                Ok(Reply::Data(0, bytes.len()))
            }
            sys::_IO_LSEEK => {
                let m: sys::io_lseek = decode_at(data, off)?;
                let size = self.handler.stat(&ocb.handle).size;
                let base = match m.whence as i32 {
                    libc::SEEK_SET => 0i128,
                    libc::SEEK_CUR => ocb.offset as i128,
                    libc::SEEK_END => size as i128,
                    _ => return Err(Errno::EINVAL),
                };
                let new = base + (m.offset as i64) as i128;
                if new < 0 || new > i64::MAX as i128 {
                    return Err(Errno::EINVAL);
                }
                ocb.offset = new as u64;
                self.scratch[..8].copy_from_slice(&(new as u64).to_ne_bytes());
                Ok(Reply::Data(0, 8))
            }
            sys::_IO_CLOSE => {
                if let Some(h) = self.ocbs.remove(&key) {
                    self.handler.close(h);
                }
                Ok(Reply::Status(0))
            }
            _ => {
                if self.trace {
                    eprintln!("qnx-ipc: {}: unhandled I/O message 0x{ty:03x}, replying ENOSYS", self.path);
                }
                Err(Errno::ENOSYS)
            }
        }
    }
}

impl<H: Handler> ResourceManager<H> {
    /// `_IO_DUP`: a client duplicated a file descriptor (`dup2()`, shell
    /// redirection, or a child inheriting it on `spawn`). The new connection
    /// shares the original's OCB.
    fn dup(&mut self, data: &[u8], off: usize, key: (i32, i32), req: &Request) -> Result<Reply> {
        let m: sys::io_dup = decode_at(data, off)?;
        let from = (m.info.scoid, m.info.coid);
        let allowed = dup_allowed(&m, req.info());
        if self.trace {
            eprintln!(
                "qnx-ipc: {}: dup of pid {} scoid {} coid {} by pid {}: {:?}",
                self.path, m.info.pid, m.info.scoid, m.info.coid, req.info().pid, allowed
            );
        }
        if allowed.is_none() {
            return Err(Errno::EBADF);
        }
        if let Some(h) = self.ocbs.share(&from, key)? {
            self.handler.close(h);
        }
        Ok(Reply::Status(0))
    }
}

/// Why a dup was allowed. The rules are the ones the QNX resource-manager
/// library applies: without them any client could name another client's
/// connection in a forged `_IO_DUP` and take over its open file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DupGrant {
    /// The requester opened the original descriptor itself (`dup2`, shell
    /// redirection).
    SameProcess,
    /// The kernel confirms the original owner registered this transfer
    /// (`dupfd_register`).
    Handle,
    /// The requester holds the `iofunc/dup` ability (root does by default;
    /// this is how a spawned child inherits its parent's descriptors).
    Ability,
}

fn dup_allowed(m: &sys::io_dup, client: &MsgInfo) -> Option<DupGrant> {
    if m.info.pid == client.pid && m.info.scoid == client.scoid {
        return Some(DupGrant::SameProcess);
    }
    if m.handle != 0 {
        let mut dstpid: u64 = client.pid as u64;
        let mut handle = m.handle;
        let mut srvpid: i32 = 0;
        let mut info = m.info;
        // Unlike most *_r calls, this one returns a positive errno.
        if unsafe { sys::ConnectDupFd_r(sys::_NTO_DUPFD_VERIFY, &mut dstpid, &mut handle, &mut srvpid, &mut info) } == 0 {
            return Some(DupGrant::Handle);
        }
    }
    if client_has_ability(client.scoid, c"iofunc/dup") {
        return Some(DupGrant::Ability);
    }
    None
}

/// Does the client on `scoid` hold the named (custom) procmgr ability?
fn client_has_ability(scoid: i32, name: &core::ffi::CStr) -> bool {
    let id = unsafe { sys::procmgr_ability_lookup(name.as_ptr()) };
    if id < 0 {
        return false;
    }
    let mut able = sys::client_able { ability: id as u32, flags: 0, range_lo: 0, range_hi: 0 };
    let r = unsafe { sys::ConnectClientInfoAble(scoid, core::ptr::null_mut(), 0, &mut able, 1) };
    // The kernel sets `flags` to 1 if the client has the ability.
    r == 0 && able.flags == 1
}

enum Reply {
    Status(i64),
    /// Status and the first n scratch bytes.
    Data(i64, usize),
    /// Status, a header, then n scratch bytes.
    Parts(i64, Vec<u8>, usize),
}

fn read_len(m: &sys::io_rw, ty: u16) -> usize {
    if ty == sys::_IO_READ64 || ty == sys::_IO_WRITE64 {
        ((m.nbytes_hi as u64) << 32 | m.nbytes as u64) as usize
    } else {
        m.nbytes as usize
    }
}

fn make_stat(s: &Stat) -> sys::stat_t64_2008 {
    let now = {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) };
        [ts.tv_sec as i64, ts.tv_nsec as i64]
    };
    sys::stat_t64_2008 {
        st_ino: 1,
        st_size: s.size as i64,
        st_dev: 0,
        st_rdev: 0,
        st_uid: s.uid,
        st_gid: s.gid,
        old_st_mtime: now[0] as i32,
        old_st_atime: now[0] as i32,
        old_st_ctime: now[0] as i32,
        st_mode: sys::S_IFCHR | (s.perms & 0o7777),
        st_nlink: 1,
        st_blocksize: 512,
        st_nblocks: s.size.div_ceil(512) as i32,
        st_blksize: 4096,
        st_blocks: s.size.div_ceil(512) as i64,
        st_mtim: now,
        st_atim: now,
        st_ctim: now,
    }
}


pub use crate::proto::{dcmd_from, dcmd_to, dcmd_tofrom, DCMD_MISC, DEVDIR_FROM, DEVDIR_NONE, DEVDIR_TO, DEVDIR_TOFROM};
