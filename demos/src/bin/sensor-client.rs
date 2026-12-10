//! Reads /dev/sensor three ways and times each: POSIX read(), devctl(), and
//! a raw MsgSend on the same file descriptor.

use qnx_ipc::fd;
use qnx_ipc::rt::{now_ns, Histogram};
use qnx_ipc_demos::*;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2000);
    let mut f = File::open("/dev/sensor")?;

    let mut s = Sample::default();
    fd::devctl_pod(&f, DCMD_SENSOR_SAMPLE, &mut s)?;
    println!("devctl  -> seq={} temp={:.3}C", s.seq, s.milli_c as f64 / 1000.0);
    let fast: Sample = fd::call(&f, &GetSample { type_: MSG_GET_SAMPLE, _pad: [0; 6] })?;
    println!("MsgSend -> seq={} temp={:.3}C", fast.seq, fast.milli_c as f64 / 1000.0);
    let mut st = JitterStats::default();
    fd::devctl_pod(&f, DCMD_SENSOR_STATS, &mut st)?;
    println!(
        "jitter  -> {} ticks, p50={:.1}us p99={:.1}us max={:.1}us",
        st.ticks,
        st.p50_ns as f64 / 1e3,
        st.p99_ns as f64 / 1e3,
        st.max_ns as f64 / 1e3
    );

    let (mut h_read, mut h_devctl, mut h_msg) = (Histogram::new(), Histogram::new(), Histogram::new());
    let mut text = Vec::with_capacity(512);
    for _ in 0..n {
        let t = now_ns();
        f.seek(SeekFrom::Start(0))?;
        text.clear();
        f.read_to_end(&mut text)?;
        h_read.record(now_ns() - t);

        let t = now_ns();
        fd::devctl_pod(&f, DCMD_SENSOR_SAMPLE, &mut s)?;
        h_devctl.record(now_ns() - t);

        let t = now_ns();
        let _: Sample = fd::call(&f, &GetSample { type_: MSG_GET_SAMPLE, _pad: [0; 6] })?;
        h_msg.record(now_ns() - t);
    }
    println!("\nper-request latency over {n} requests (QEMU/TCG: compare, don't quote):");
    println!("  read() text  {}", h_read.summary_us());
    println!("  devctl()     {}", h_devctl.summary_us());
    println!("  MsgSend      {}", h_msg.summary_us());
    Ok(())
}
