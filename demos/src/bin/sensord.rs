//! `sensord`: a 1 kHz sensor service, served as /dev/sensor.
//!
//! A POSIX timer delivers a pulse every millisecond at a real-time priority.
//! Each pulse takes a (simulated) reading and records how late the tick was
//! in a histogram. Clients reach it four ways:
//!
//! ```text
//! cat /dev/sensor               latest sample and jitter stats, as text
//! echo reset > /dev/sensor      clear the stats
//! devctl(DCMD_SENSOR_SAMPLE)    a typed Sample
//! MsgSend(fd, MSG_GET_SAMPLE)   the same Sample, with no I/O layer at all
//! ```

use qnx_ipc::rt::{self, Histogram, Policy, PulseTimer};
use qnx_ipc::{Errno, Handler, Open, Pulse, Request, ResourceManager, Result, Stat};
use qnx_ipc_demos::*;
use std::time::Duration;

const TICK: i8 = 1;

struct Sensor {
    period_ns: u64,
    last_tick: u64,
    latest: Sample,
    jitter: Histogram,
    overruns: u64,
    started: u64,
}

impl Sensor {
    fn stats(&self) -> JitterStats {
        JitterStats {
            ticks: self.jitter.count(),
            p50_ns: self.jitter.quantile(0.5),
            p99_ns: self.jitter.quantile(0.99),
            max_ns: self.jitter.max(),
            overruns: self.overruns,
        }
    }

    fn report(&self) -> String {
        let s = self.stats();
        let us = |ns: u64| ns as f64 / 1000.0;
        format!(
            "sample   seq={} temp={:.3}C\n\
             rate     {} Hz, up {:.1}s\n\
             jitter   p50={:.1}us p99={:.1}us max={:.1}us over {} ticks\n\
             overruns {}\n",
            self.latest.seq,
            self.latest.milli_c as f64 / 1000.0,
            1_000_000_000 / self.period_ns,
            (rt::now_ns() - self.started) as f64 / 1e9,
            us(s.p50_ns),
            us(s.p99_ns),
            us(s.max_ns),
            s.ticks,
            s.overruns,
        )
    }
}

/// Per-open state: the text a reader sees, frozen when it starts reading so
/// a slow `cat` gets one consistent snapshot.
#[derive(Default)]
struct Reader {
    snapshot: Option<Vec<u8>>,
}

impl Handler for Sensor {
    type Handle = Reader;

    fn open(&mut self, _open: &Open) -> Result<Reader> {
        Ok(Reader::default())
    }

    fn read(&mut self, h: &mut Reader, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if offset == 0 || h.snapshot.is_none() {
            h.snapshot = Some(self.report().into_bytes());
        }
        let text = h.snapshot.as_ref().unwrap();
        let start = (offset as usize).min(text.len());
        let n = buf.len().min(text.len() - start);
        buf[..n].copy_from_slice(&text[start..start + n]);
        Ok(n)
    }

    fn write(&mut self, _h: &mut Reader, _offset: u64, data: &[u8]) -> Result<usize> {
        match std::str::from_utf8(data).map(str::trim) {
            Ok("reset") => {
                self.jitter.reset();
                self.overruns = 0;
                Ok(data.len())
            }
            _ => Err(Errno::EINVAL),
        }
    }

    fn devctl(&mut self, _h: &mut Reader, dcmd: u32, _input: &[u8], output: &mut Vec<u8>) -> Result<i32> {
        match dcmd {
            DCMD_SENSOR_SAMPLE => output.extend_from_slice(bytemuck::bytes_of(&self.latest)),
            DCMD_SENSOR_STATS => output.extend_from_slice(bytemuck::bytes_of(&self.stats())),
            _ => return Err(Errno::ENOTTY),
        }
        Ok(0)
    }

    fn message(&mut self, _h: &mut Reader, req: Request) -> Result<()> {
        match req.decode::<GetSample>() {
            Ok(m) if m.type_ == MSG_GET_SAMPLE => req.reply_pod(&self.latest),
            Ok(_) => req.fail(Errno::ENOSYS),
            Err(e) => req.fail(e),
        }
    }

    fn stat(&mut self, _h: &Reader) -> Stat {
        Stat { size: 0, perms: 0o666, ..Stat::default() }
    }

    fn pulse(&mut self, p: Pulse) {
        if p.code != TICK {
            return;
        }
        let now = rt::now_ns();
        if self.last_tick != 0 {
            let late = (now - self.last_tick).abs_diff(self.period_ns);
            self.jitter.record(late);
            if late > self.period_ns {
                self.overruns += 1;
            }
        }
        self.last_tick = now;
        let seq = self.latest.seq + 1;
        // A slow 0.2 Hz wave around 36.6 C stands in for a real ADC read.
        let phase = (now as f64 / 1e9) * core::f64::consts::TAU * 0.2;
        self.latest = Sample { seq, t_ns: now, milli_c: 36_600 + (400.0 * phase.sin()) as i32, _pad: 0 };
    }
}

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let hz: u64 = args.iter().position(|a| a == "--hz").and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(1000);
    let prio: i16 = args.iter().position(|a| a == "--prio").and_then(|i| args.get(i + 1)?.parse().ok()).unwrap_or(40);
    let path = args.iter().position(|a| a == "--path").and_then(|i| args.get(i + 1)).map(String::as_str).unwrap_or("/dev/sensor");

    rt::lock_memory().ok();
    // Our own priority only matters until the first message: with priority
    // inheritance the receiving thread runs at the priority of whatever it
    // is handling (the timer pulse's, or the client's).
    rt::set_priority(10, Policy::Fifo)?;

    let period = Duration::from_nanos(1_000_000_000 / hz);
    let sensor = Sensor {
        period_ns: period.as_nanos() as u64,
        last_tick: 0,
        latest: Sample::default(),
        jitter: Histogram::new(),
        overruns: 0,
        started: rt::now_ns(),
    };
    let rm = ResourceManager::new(path, sensor)?;
    let conn = rm.connect_self()?;
    let _timer = PulseTimer::periodic(&conn, TICK, prio, period)?;
    eprintln!("sensord: serving {path} at {hz} Hz, timer pulses at priority {prio}");
    rm.run()?;
    Ok(())
}
