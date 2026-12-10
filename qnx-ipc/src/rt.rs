//! Real-time helpers: thread priorities, a monotonic clock, periodic timers
//! that deliver pulses, and a latency histogram.

use crate::error::{Errno, Result};
use crate::msg::Connection;
use crate::sys;
use std::time::Duration;

/// Scheduling policy for [`set_priority`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Fifo,
    RoundRobin,
    Other,
}

/// Set the calling thread's priority (1-255 on QNX; 10 is the default for
/// user threads, above 63 needs the `PROCMGR_AID_PRIORITY` ability).
pub fn set_priority(priority: i32, policy: Policy) -> Result<()> {
    let pol = match policy {
        Policy::Fifo => libc::SCHED_FIFO,
        Policy::RoundRobin => libc::SCHED_RR,
        Policy::Other => libc::SCHED_OTHER,
    };
    let mut param: libc::sched_param = unsafe { core::mem::zeroed() };
    param.sched_priority = priority;
    let r = unsafe { libc::pthread_setschedparam(libc::pthread_self(), pol, &param) };
    if r != 0 {
        return Err(Errno(r));
    }
    Ok(())
}

/// The calling thread's current priority. While a server thread handles a
/// message this is the client's priority (priority inheritance).
pub fn current_priority() -> Result<i32> {
    let mut pol = 0;
    let mut param: libc::sched_param = unsafe { core::mem::zeroed() };
    let r = unsafe { libc::pthread_getschedparam(libc::pthread_self(), &mut pol, &mut param) };
    if r != 0 {
        return Err(Errno(r));
    }
    Ok(param.sched_priority)
}

/// Lock all current and future pages in memory so page faults can't add
/// latency.
pub fn lock_memory() -> Result<()> {
    if unsafe { libc::mlockall(libc::MCL_CURRENT | libc::MCL_FUTURE) } != 0 {
        return Err(Errno::last());
    }
    Ok(())
}

/// Keep the calling thread on one CPU (`ThreadCtl(_NTO_TCTL_RUNMASK)`).
/// Useful for making scheduling effects visible on a multicore machine.
pub fn pin_to_cpu(cpu: u32) -> Result<()> {
    let mask = 1usize << cpu;
    if unsafe { sys::ThreadCtl(sys::_NTO_TCTL_RUNMASK, mask as *mut core::ffi::c_void) } == -1 {
        return Err(Errno::last());
    }
    Ok(())
}

/// Burn CPU for `d` without yielding: stands in for real work in demos.
pub fn spin_for(d: Duration) {
    let end = now_ns() + d.as_nanos() as u64;
    while now_ns() < end {
        core::hint::spin_loop();
    }
}

/// Nanoseconds on CLOCK_MONOTONIC.
pub fn now_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// A POSIX timer that delivers a pulse to a channel each period
/// (`timer_create` with a `SIGEV_PULSE` event). Deleted on drop.
pub struct PulseTimer {
    id: libc::timer_t,
}

impl PulseTimer {
    /// Every `period`, send pulse `code` (0-127) through `conn`. The pulse
    /// carries priority `priority`, so the receiving thread runs at it.
    pub fn periodic(conn: &Connection, code: i8, priority: i16, period: Duration) -> Result<PulseTimer> {
        if !(sys::_PULSE_CODE_MINAVAIL..=sys::_PULSE_CODE_MAXAVAIL).contains(&code) {
            return Err(Errno::EINVAL);
        }
        let mut ev = sys::sigevent {
            sigev_notify: sys::SIGEV_PULSE,
            sigev_coid: conn.id(),
            sigev_code: code as i16,
            sigev_priority: priority,
            ..Default::default()
        };
        // QNX 8 requires events delivered by the kernel on our behalf to be
        // registered first (otherwise timer_create fails with EINVAL/EPERM
        // under the default security policy).
        unsafe { sys::MsgRegisterEvent(&mut ev, conn.id()) };
        let mut id: libc::timer_t = unsafe { core::mem::zeroed() };
        if unsafe { sys::timer_create(libc::CLOCK_MONOTONIC, &ev, &mut id) } != 0 {
            return Err(Errno::last());
        }
        let ts = libc::timespec { tv_sec: period.as_secs() as _, tv_nsec: period.subsec_nanos() as _ };
        let spec = sys::itimerspec { it_value: ts, it_interval: ts };
        if unsafe { sys::timer_settime(id, 0, &spec, core::ptr::null_mut()) } != 0 {
            let e = Errno::last();
            unsafe { sys::timer_delete(id) };
            return Err(e);
        }
        Ok(PulseTimer { id })
    }
}

impl Drop for PulseTimer {
    fn drop(&mut self) {
        unsafe { sys::timer_delete(self.id) };
    }
}

pub use crate::stats::Histogram;
