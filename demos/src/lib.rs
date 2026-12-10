//! The wire protocol shared by `sensord` and `sensor-client`. Plain `repr(C)`
//! structs, so a C client could use the same layout.

use bytemuck::{Pod, Zeroable};
use qnx_ipc::proto::{dcmd_from, DCMD_MISC};

/// One reading from the (simulated) sensor.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
pub struct Sample {
    /// Sequence number, one per timer tick.
    pub seq: u64,
    /// CLOCK_MONOTONIC time of the tick, in ns.
    pub t_ns: u64,
    /// The reading, in milli-degrees C.
    pub milli_c: i32,
    pub _pad: u32,
}

/// Timer jitter statistics, in ns.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
pub struct JitterStats {
    pub ticks: u64,
    pub p50_ns: u64,
    pub p99_ns: u64,
    pub max_ns: u64,
    /// Ticks that came more than one full period late.
    pub overruns: u64,
}

/// `devctl(fd, DCMD_SENSOR_SAMPLE, &mut Sample, ..)`
pub const DCMD_SENSOR_SAMPLE: u32 = dcmd_from::<Sample>(DCMD_MISC, 1);
/// `devctl(fd, DCMD_SENSOR_STATS, &mut JitterStats, ..)`
pub const DCMD_SENSOR_STATS: u32 = dcmd_from::<JitterStats>(DCMD_MISC, 2);

/// Message type for the raw `MsgSend` fast path on an open fd. Outside the
/// 0x100-0x1FF range that I/O messages use.
pub const MSG_GET_SAMPLE: u16 = 0x5301;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, Pod, Zeroable)]
pub struct GetSample {
    pub type_: u16,
    pub _pad: [u8; 6],
}
