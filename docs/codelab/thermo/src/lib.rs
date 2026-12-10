//! What the thermo server and its clients agree on.

use qnx_ipc::proto::{dcmd_from, DCMD_MISC};
use qnx_ipc::{Errno, Handler, Open, Pulse, Result};

/// One reading, as devctl returns it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Reading {
    pub seq: u64,
    pub milli_c: i32,
    pub _pad: u32,
}

/// devctl command: "give me a Reading".
pub const DCMD_THERMO_READ: u32 = dcmd_from::<Reading>(DCMD_MISC, 1);

/// Pulse code the sampling timer uses.
pub const TICK: i8 = 1;

#[derive(Default)]
pub struct Thermo {
    pub latest: Reading,
    pub min: i32,
    pub max: i32,
}

/// Per-open state: the text this reader sees, frozen at its first read.
#[derive(Default)]
pub struct Snapshot(Option<Vec<u8>>);

impl Thermo {
    fn report(&self) -> String {
        let c = |m: i32| m as f64 / 1000.0;
        format!(
            "reading #{}: {:.2} C (min {:.2}, max {:.2})\n",
            self.latest.seq,
            c(self.latest.milli_c),
            c(self.min),
            c(self.max)
        )
    }

    /// Stand-in for reading real hardware.
    fn sample(&mut self) {
        let seq = self.latest.seq + 1;
        let milli_c = 21_000 + ((seq * 37) % 900) as i32;
        self.latest = Reading { seq, milli_c, _pad: 0 };
        if seq == 1 || milli_c < self.min {
            self.min = milli_c;
        }
        if milli_c > self.max {
            self.max = milli_c;
        }
    }
}

impl Handler for Thermo {
    type Handle = Snapshot;

    fn open(&mut self, _open: &Open) -> Result<Snapshot> {
        Ok(Snapshot::default())
    }

    fn read(&mut self, snap: &mut Snapshot, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if offset == 0 || snap.0.is_none() {
            snap.0 = Some(self.report().into_bytes());
        }
        let text = snap.0.as_deref().unwrap();
        let start = (offset as usize).min(text.len());
        let n = buf.len().min(text.len() - start);
        buf[..n].copy_from_slice(&text[start..start + n]);
        Ok(n)
    }

    fn write(&mut self, _snap: &mut Snapshot, _offset: u64, data: &[u8]) -> Result<usize> {
        match data.trim_ascii() {
            b"reset" => {
                self.min = self.latest.milli_c;
                self.max = self.latest.milli_c;
                Ok(data.len())
            }
            _ => Err(Errno::EINVAL),
        }
    }

    fn devctl(&mut self, _snap: &mut Snapshot, dcmd: u32, _input: &[u8], output: &mut Vec<u8>) -> Result<i32> {
        match dcmd {
            DCMD_THERMO_READ => {
                output.extend_from_slice(bytemuck::bytes_of(&self.latest));
                Ok(0)
            }
            _ => Err(Errno::ENOTTY),
        }
    }

    fn pulse(&mut self, pulse: Pulse) {
        if pulse.code == TICK {
            self.sample();
        }
    }
}
