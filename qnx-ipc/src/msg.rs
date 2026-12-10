//! Channels, connections, and the send / receive / reply rendezvous.
//!
//! The rule that makes QNX message passing safe to use is that every message
//! a server receives must be answered exactly once: the client stays
//! REPLY-blocked until it is. [`Request`] encodes that rule in the type
//! system. Replying consumes it, and a `Request` dropped without a reply (an
//! early `?`, a panic in a handler) answers the client with `EIO` instead of
//! leaving it blocked forever.

use crate::error::{Errno, Result};
use crate::sys;
use crate::proto::decode_at;
use bytemuck::Pod;
use core::ffi::c_void;
use std::ffi::CString;

/// Who sent a message and how big it was, from `struct _msg_info`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MsgInfo {
    pub pid: i32,
    pub tid: i32,
    pub chid: i32,
    pub scoid: i32,
    pub coid: i32,
    /// The sending thread's priority. With priority inheritance (the default)
    /// the receiving thread is now running at this priority.
    pub priority: i16,
    /// Bytes copied into the receive buffer.
    pub msglen: usize,
    /// Bytes the client sent in total; more than `msglen` if it did not fit.
    pub srcmsglen: usize,
    /// Bytes of reply space the client provided.
    pub dstmsglen: usize,
}

impl From<&sys::msg_info> for MsgInfo {
    fn from(i: &sys::msg_info) -> Self {
        MsgInfo {
            pid: i.pid,
            tid: i.tid,
            chid: i.chid,
            scoid: i.scoid,
            coid: i.coid,
            priority: i.priority,
            msglen: i.msglen.max(0) as usize,
            srcmsglen: i.srcmsglen.max(0) as usize,
            dstmsglen: i.dstmsglen.max(0) as usize,
        }
    }
}

/// A pulse: a small, non-blocking notification (an 8-bit code and a value).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pulse {
    pub code: i8,
    pub value: usize,
    pub scoid: i32,
}

impl Pulse {
    /// The kernel's notice that a client connection went away (the client
    /// closed it or died). Only sent on channels created with
    /// [`ChannelFlags::disconnect`].
    pub fn is_disconnect(&self) -> bool {
        self.code == sys::_PULSE_CODE_DISCONNECT
    }
    /// A REPLY-blocked client wants to unblock (a signal or a timeout).
    /// `value` is the rcvid. Only sent with [`ChannelFlags::unblock`].
    pub fn is_unblock(&self) -> bool {
        self.code == sys::_PULSE_CODE_UNBLOCK
    }
}

/// Options for [`Channel::with_flags`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ChannelFlags(u32);

impl ChannelFlags {
    pub fn new() -> Self {
        Self(sys::_NTO_CHF_PRIVATE)
    }
    /// Get a pulse when a client connection is detached or its process dies.
    pub fn disconnect(mut self) -> Self {
        self.0 |= sys::_NTO_CHF_DISCONNECT;
        self
    }
    /// Get a pulse instead of an immediate unblock when a REPLY-blocked client
    /// is signalled, so the server can clean up first.
    pub fn unblock(mut self) -> Self {
        self.0 |= sys::_NTO_CHF_UNBLOCK;
        self
    }
    /// Turn off priority inheritance: receiving threads keep their own
    /// priority instead of taking on the sender's. Mostly useful for showing
    /// why you want inheritance.
    pub fn fixed_priority(mut self) -> Self {
        self.0 |= sys::_NTO_CHF_FIXED_PRIORITY;
        self
    }
    /// Let other processes connect (a private channel only accepts
    /// connections from its own process).
    pub fn public(mut self) -> Self {
        self.0 &= !sys::_NTO_CHF_PRIVATE;
        self
    }
    pub fn bits(&self) -> u32 {
        self.0
    }
}

/// A channel that servers receive messages on (`ChannelCreate`).
#[derive(Debug)]
pub struct Channel {
    chid: i32,
    owned: bool,
}

/// What [`Channel::receive`] got.
#[derive(Debug)]
pub enum Received<'b> {
    Message(Request<'b>),
    Pulse(Pulse),
}

impl Channel {
    /// A public channel with disconnect and unblock notification on.
    pub fn new() -> Result<Channel> {
        Self::with_flags(ChannelFlags::new().public().disconnect().unblock())
    }

    pub fn with_flags(flags: ChannelFlags) -> Result<Channel> {
        let chid = Errno::check_r(unsafe { sys::ChannelCreate_r(flags.bits()) })?;
        Ok(Channel { chid, owned: true })
    }

    /// Wrap a channel ID created elsewhere (for example by `name_attach`)
    /// without taking ownership of it.
    pub(crate) fn borrowed(chid: i32) -> Channel {
        Channel { chid, owned: false }
    }

    pub fn id(&self) -> i32 {
        self.chid
    }

    /// Connect to this channel from the same process.
    pub fn connect(&self) -> Result<Connection> {
        Connection::attach(unsafe { libc::getpid() }, self.chid)
    }

    /// Block until a message or pulse arrives. The message's first
    /// `buf.len()` bytes are copied into `buf`; read the rest with
    /// [`Request::read_at`].
    pub fn receive<'b>(&self, buf: &'b mut [u8]) -> Result<Received<'b>> {
        let mut info = sys::msg_info::default();
        let rcvid = loop {
            let r = unsafe { sys::MsgReceive_r(self.chid, buf.as_mut_ptr() as *mut c_void, buf.len(), &mut info) };
            if r == -(libc::EINTR as i64) {
                continue;
            }
            break Errno::check_r(r)?;
        };
        if rcvid == 0 {
            let mut p = sys::pulse::default();
            let n = core::mem::size_of::<sys::pulse>().min(buf.len());
            // SAFETY: pulse is plain old data and n <= its size.
            unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr(), &mut p as *mut _ as *mut u8, n) };
            return Ok(Received::Pulse(Pulse { code: p.code, value: p.value, scoid: p.scoid }));
        }
        let info = MsgInfo::from(&info);
        let len = info.msglen.min(buf.len());
        Ok(Received::Message(Request { rcvid, info, data: &buf[..len], done: false }))
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        if self.owned {
            unsafe { sys::ChannelDestroy_r(self.chid) };
        }
    }
}

/// A received message that has not been answered yet.
///
/// Answer it with [`reply`](Request::reply), [`reply_pod`](Request::reply_pod)
/// or [`fail`](Request::fail), or keep the client waiting with
/// [`defer`](Request::defer). Dropping it unanswered replies `EIO`.
#[must_use = "a received message must be replied to, or its client stays blocked"]
#[derive(Debug)]
pub struct Request<'b> {
    rcvid: sys::rcvid_t,
    info: MsgInfo,
    data: &'b [u8],
    done: bool,
}

impl<'b> Request<'b> {
    pub fn info(&self) -> &MsgInfo {
        &self.info
    }

    pub fn rcvid(&self) -> i64 {
        self.rcvid
    }

    /// The part of the message that fit in the receive buffer.
    pub fn data(&self) -> &'b [u8] {
        self.data
    }

    /// The first two bytes of the message, which by convention give its type.
    pub fn msg_type(&self) -> Option<u16> {
        (self.data.len() >= 2).then(|| u16::from_ne_bytes([self.data[0], self.data[1]]))
    }

    /// Copy the message's start into a `T`, checking that the client sent
    /// enough bytes for one.
    pub fn decode<T: Pod>(&self) -> Result<T> {
        decode_at(self.data, 0)
    }

    /// Read message bytes from `offset` directly out of the client's address
    /// space (`MsgRead`), for messages bigger than the receive buffer.
    pub fn read_at(&self, offset: usize, buf: &mut [u8]) -> Result<usize> {
        msg_read(self.rcvid, offset, buf)
    }

    /// Write into the client's reply buffer at `offset` without unblocking it
    /// (`MsgWrite`); finish with a reply.
    pub fn write_at(&self, offset: usize, data: &[u8]) -> Result<usize> {
        let n = unsafe { sys::MsgWrite_r(self.rcvid, data.as_ptr() as *const c_void, data.len(), offset) };
        Errno::check_r(n as i64).map(|n| n as usize)
    }

    /// Reply with a status (what the client's `MsgSend` returns) and data.
    pub fn reply(mut self, status: i64, data: &[u8]) -> Result<()> {
        self.done = true;
        reply(self.rcvid, status, data)
    }

    /// Reply with a status and several buffers, gathered without copying.
    pub fn reply_parts(mut self, status: i64, parts: &[&[u8]]) -> Result<()> {
        self.done = true;
        reply_parts(self.rcvid, status, parts)
    }

    /// Reply with status 0 and a plain-data value.
    pub fn reply_pod<T: Pod>(self, value: &T) -> Result<()> {
        self.reply(0, bytemuck::bytes_of(value))
    }

    /// Fail the client's `MsgSend` with an errno (`MsgError`).
    pub fn fail(mut self, err: Errno) -> Result<()> {
        self.done = true;
        msg_error(self.rcvid, err)
    }

    /// Keep the client blocked and answer later, from anywhere, through the
    /// returned [`Pending`]. This is how a server waits for hardware or
    /// another client without holding up its receive loop.
    pub fn defer(mut self) -> Pending {
        self.done = true;
        Pending { rcvid: self.rcvid, info: self.info, done: false }
    }
}

impl Drop for Request<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = msg_error(self.rcvid, Errno::EIO);
        }
    }
}

/// A deferred reply. Same contract as [`Request`]: dropping it unanswered
/// replies `EIO`.
#[must_use = "a deferred client stays blocked until it gets a reply"]
#[derive(Debug)]
pub struct Pending {
    rcvid: sys::rcvid_t,
    info: MsgInfo,
    done: bool,
}

impl Pending {
    pub fn info(&self) -> &MsgInfo {
        &self.info
    }
    pub fn rcvid(&self) -> i64 {
        self.rcvid
    }
    pub fn read_at(&self, offset: usize, buf: &mut [u8]) -> Result<usize> {
        msg_read(self.rcvid, offset, buf)
    }
    pub fn reply(mut self, status: i64, data: &[u8]) -> Result<()> {
        self.done = true;
        reply(self.rcvid, status, data)
    }
    pub fn reply_pod<T: Pod>(self, value: &T) -> Result<()> {
        self.reply(0, bytemuck::bytes_of(value))
    }
    pub fn fail(mut self, err: Errno) -> Result<()> {
        self.done = true;
        msg_error(self.rcvid, err)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.done {
            let _ = msg_error(self.rcvid, Errno::EIO);
        }
    }
}

fn reply(rcvid: i64, status: i64, data: &[u8]) -> Result<()> {
    let r = unsafe { sys::MsgReply_r(rcvid, status as _, data.as_ptr() as *const c_void, data.len()) };
    Errno::check_r(r).map(|_| ())
}

fn reply_parts(rcvid: i64, status: i64, parts: &[&[u8]]) -> Result<()> {
    let iov: Vec<libc::iovec> = parts
        .iter()
        .map(|p| libc::iovec { iov_base: p.as_ptr() as *mut c_void, iov_len: p.len() })
        .collect();
    let r = unsafe { sys::MsgReplyv_r(rcvid, status as _, iov.as_ptr(), iov.len()) };
    Errno::check_r(r).map(|_| ())
}

fn msg_error(rcvid: i64, err: Errno) -> Result<()> {
    Errno::check_r(unsafe { sys::MsgError_r(rcvid, err.0) }).map(|_| ())
}

fn msg_read(rcvid: i64, offset: usize, buf: &mut [u8]) -> Result<usize> {
    let n = unsafe { sys::MsgRead_r(rcvid, buf.as_mut_ptr() as *mut c_void, buf.len(), offset) };
    Errno::check_r(n as i64).map(|n| n as usize)
}

/// A client connection to a channel (`ConnectAttach`), detached on drop.
#[derive(Debug)]
pub struct Connection {
    coid: i32,
}

impl Connection {
    /// Connect to channel `chid` of process `pid` on this node.
    pub fn attach(pid: i32, chid: i32) -> Result<Connection> {
        let coid = Errno::check_r(unsafe {
            sys::ConnectAttach_r(sys::ND_LOCAL_NODE, pid, chid, sys::_NTO_SIDE_CHANNEL as u32, sys::_NTO_COF_CLOEXEC)
        })?;
        Ok(Connection { coid })
    }

    /// Connect to a server registered with [`crate::NamedServer`] (`name_open`).
    pub fn open_name(name: &str) -> Result<Connection> {
        let c = CString::new(name).map_err(|_| Errno::EINVAL)?;
        let coid = unsafe { sys::name_open(c.as_ptr(), 0) };
        if coid < 0 {
            return Err(Errno::last());
        }
        Ok(Connection { coid })
    }

    pub fn id(&self) -> i32 {
        self.coid
    }

    /// Send `msg` and block until the server replies into `reply`. Returns
    /// the status the server replied with.
    pub fn send(&self, msg: &[u8], reply: &mut [u8]) -> Result<i64> {
        let r = unsafe {
            sys::MsgSend_r(self.coid, msg.as_ptr() as *const c_void, msg.len(), reply.as_mut_ptr() as *mut c_void, reply.len())
        };
        Errno::check_r(r as i64)
    }

    /// Gather-send several buffers and scatter the reply, without copying.
    pub fn send_parts(&self, parts: &[&[u8]], reply: &mut [&mut [u8]]) -> Result<i64> {
        let siov: Vec<libc::iovec> = parts
            .iter()
            .map(|p| libc::iovec { iov_base: p.as_ptr() as *mut c_void, iov_len: p.len() })
            .collect();
        let riov: Vec<libc::iovec> = reply
            .iter_mut()
            .map(|p| libc::iovec { iov_base: p.as_mut_ptr() as *mut c_void, iov_len: p.len() })
            .collect();
        let r = unsafe { sys::MsgSendv_r(self.coid, siov.as_ptr(), siov.len(), riov.as_ptr(), riov.len()) };
        Errno::check_r(r as i64)
    }

    /// Typed request/response: send a `Q`, get an `R` back.
    pub fn call<Q: Pod, R: Pod>(&self, request: &Q) -> Result<R> {
        let mut out = R::zeroed();
        self.send(bytemuck::bytes_of(request), bytemuck::bytes_of_mut(&mut out))?;
        Ok(out)
    }

    /// Send a pulse at the calling thread's priority.
    pub fn pulse(&self, code: i8, value: i32) -> Result<()> {
        if !(sys::_PULSE_CODE_MINAVAIL..=sys::_PULSE_CODE_MAXAVAIL).contains(&code) {
            return Err(Errno::EINVAL);
        }
        let prio = crate::rt::current_priority().unwrap_or(10);
        Errno::check_r(unsafe { sys::MsgSendPulse_r(self.coid, prio, code as i32, value as _) }).map(|_| ())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        unsafe { sys::ConnectDetach_r(self.coid) };
    }
}

/// A server reachable by name under `/dev/name/local/<name>` (`name_attach`).
///
/// Clients find it with [`Connection::open_name`]. The kernel's connect and
/// disconnect traffic that `name_open`/`name_close` generate is answered for
/// you by [`NamedServer::receive`].
pub struct NamedServer {
    attach: *mut sys::name_attach_t,
    channel: Channel,
}

impl NamedServer {
    pub fn attach(name: &str) -> Result<NamedServer> {
        let c = CString::new(name).map_err(|_| Errno::EINVAL)?;
        let attach = unsafe { sys::name_attach(core::ptr::null_mut(), c.as_ptr(), 0) };
        if attach.is_null() {
            return Err(Errno::last());
        }
        let chid = unsafe { (*attach).chid };
        Ok(NamedServer { attach, channel: Channel::borrowed(chid) })
    }

    pub fn channel(&self) -> &Channel {
        &self.channel
    }

    /// Like [`Channel::receive`], but answers `name_open`'s connect message
    /// and swallows the kernel's disconnect pulses, so the caller sees only
    /// its own messages and pulses.
    pub fn receive<'b>(&self, buf: &'b mut [u8]) -> Result<Received<'b>> {
        loop {
            // SAFETY: each iteration's borrow of `buf` ends before the next
            // one starts unless it is returned, which ends the loop. Today's
            // borrow checker can't see that for a conditional return (the
            // known NLL "problem case #3" that Polonius accepts).
            let buf2: &'b mut [u8] = unsafe { &mut *(buf as *mut [u8]) };
            match self.channel.receive(buf2)? {
                Received::Message(req) if req.msg_type() == Some(sys::_IO_CONNECT) => {
                    req.reply(0, &[])?;
                }
                Received::Pulse(p) if p.code < 0 => {}
                other => return Ok(other),
            }
        }
    }
}

impl Drop for NamedServer {
    fn drop(&mut self) {
        unsafe { sys::name_detach(self.attach, 0) };
    }
}

// SAFETY: the name_attach_t is only touched by name_detach in Drop.
unsafe impl Send for NamedServer {}
