//! Client side helpers for file descriptors opened on a resource manager.
//! On QNX a file descriptor *is* a connection ID, so a client can mix POSIX
//! calls and raw message passing on the same `File`.

use crate::error::{Errno, Result};
use crate::sys;
use bytemuck::Pod;
use core::ffi::c_void;
use std::os::fd::AsRawFd;

extern "C" {
    fn devctl(fd: i32, dcmd: i32, data: *mut c_void, nbytes: usize, info: *mut i32) -> i32;
}

/// `devctl()` with a typed argument: sends `data` to the device for "to"
/// commands and overwrites it with the device's reply for "from" commands.
/// Returns the handler's `dev_info` value.
pub fn devctl_pod<T: Pod>(fd: &impl AsRawFd, dcmd: u32, data: &mut T) -> Result<i32> {
    let mut info = 0;
    let r = unsafe {
        devctl(
            fd.as_raw_fd(),
            dcmd as i32,
            data as *mut T as *mut c_void,
            core::mem::size_of::<T>(),
            &mut info,
        )
    };
    if r != 0 {
        return Err(Errno(r));
    }
    Ok(info)
}

/// `MsgSend` on an open file descriptor, reaching
/// [`crate::Handler::message`] in the resource manager.
pub fn send(fd: &impl AsRawFd, msg: &[u8], reply: &mut [u8]) -> Result<i64> {
    let r = unsafe {
        sys::MsgSend_r(fd.as_raw_fd(), msg.as_ptr() as *const c_void, msg.len(), reply.as_mut_ptr() as *mut c_void, reply.len())
    };
    Errno::check_r(r as i64)
}

/// Typed [`send`]: a `Q` in, an `R` back.
pub fn call<Q: Pod, R: Pod>(fd: &impl AsRawFd, request: &Q) -> Result<R> {
    let mut out = R::zeroed();
    send(fd, bytemuck::bytes_of(request), bytemuck::bytes_of_mut(&mut out))?;
    Ok(out)
}
