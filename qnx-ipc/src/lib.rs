//! # qnx-ipc
//!
//! Safe Rust for the parts of QNX 8.0 that make it QNX: synchronous message
//! passing, pulses, priority inheritance, timers that deliver pulses, and
//! resource managers.
//!
//! ```ignore
//! use qnx_ipc::{Channel, Received};
//!
//! let chan = Channel::new()?;
//! let mut buf = [0u8; 256];
//! loop {
//!     match chan.receive(&mut buf)? {
//!         Received::Message(req) => {
//!             let n = req.data().len() as i64;
//!             req.reply(n, b"ok")?;        // consumes the request
//!         }
//!         Received::Pulse(p) => println!("pulse {}", p.code),
//!     }
//! }
//! # Ok::<(), qnx_ipc::Errno>(())
//! ```
//!
//! Everything that talks to the kernel is only built for `target_os = "qnx"`;
//! the message parsing and the histogram build and test anywhere.

pub mod error;
pub mod proto;
pub mod stats;
pub mod sys;

#[cfg(target_os = "qnx")]
pub mod fd;
#[cfg(target_os = "qnx")]
pub mod msg;
#[cfg(target_os = "qnx")]
pub mod resmgr;
#[cfg(target_os = "qnx")]
pub mod rt;

pub use error::{Errno, Result};
#[cfg(target_os = "qnx")]
pub use msg::{Channel, ChannelFlags, Connection, MsgInfo, NamedServer, Pending, Pulse, Received, Request};
#[cfg(target_os = "qnx")]
pub use resmgr::{Handler, Open, PathFlags, ResourceManager, Stat};
