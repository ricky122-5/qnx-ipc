//! Round-trip latency of a small request and reply, three ways, between two
//! threads of one process: QNX MsgSend/MsgReply, a pair of pipes, and a Unix
//! socket pair. Prints p50/p99/max for each.
//!
//! Under QEMU without KVM the absolute numbers are emulated; compare them
//! with each other, not with real hardware.

use qnx_ipc::rt::{self, Histogram, Policy};
use qnx_ipc::{Channel, ChannelFlags, Received};
use std::io::{Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::thread;

const SIZE: usize = 64;

fn bench_msg(n: usize) -> Histogram {
    let chan = Channel::with_flags(ChannelFlags::new()).unwrap();
    let conn = chan.connect().unwrap();
    let server = thread::spawn(move || {
        let mut buf = [0u8; SIZE];
        for _ in 0..n {
            if let Received::Message(req) = chan.receive(&mut buf).unwrap() {
                let d = req.data();
                let len = d.len() as i64;
                let echo: [u8; SIZE] = d.try_into().unwrap();
                req.reply(len, &echo).unwrap();
            }
        }
    });
    let msg = [7u8; SIZE];
    let mut out = [0u8; SIZE];
    let mut h = Histogram::new();
    for _ in 0..n {
        let t = rt::now_ns();
        conn.send(&msg, &mut out).unwrap();
        h.record(rt::now_ns() - t);
    }
    server.join().unwrap();
    h
}

fn pipe() -> (std::fs::File, std::fs::File) {
    let mut fds = [0i32; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    unsafe { (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) }
}

fn bench_pipe(n: usize) -> Histogram {
    let (mut req_r, mut req_w) = pipe();
    let (mut rep_r, mut rep_w) = pipe();
    let server = thread::spawn(move || {
        let mut buf = [0u8; SIZE];
        for _ in 0..n {
            req_r.read_exact(&mut buf).unwrap();
            rep_w.write_all(&buf).unwrap();
        }
    });
    let msg = [7u8; SIZE];
    let mut out = [0u8; SIZE];
    let mut h = Histogram::new();
    for _ in 0..n {
        let t = rt::now_ns();
        req_w.write_all(&msg).unwrap();
        rep_r.read_exact(&mut out).unwrap();
        h.record(rt::now_ns() - t);
    }
    server.join().unwrap();
    h
}

fn bench_unix(n: usize) -> Histogram {
    let (mut a, mut b) = UnixStream::pair().unwrap();
    let server = thread::spawn(move || {
        let mut buf = [0u8; SIZE];
        for _ in 0..n {
            b.read_exact(&mut buf).unwrap();
            b.write_all(&buf).unwrap();
        }
    });
    let msg = [7u8; SIZE];
    let mut out = [0u8; SIZE];
    let mut h = Histogram::new();
    for _ in 0..n {
        let t = rt::now_ns();
        a.write_all(&msg).unwrap();
        a.read_exact(&mut out).unwrap();
        h.record(rt::now_ns() - t);
    }
    server.join().unwrap();
    h
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(20_000);
    rt::lock_memory().ok();
    rt::set_priority(20, Policy::Fifo).ok();
    println!("{SIZE}-byte request + {SIZE}-byte reply, {n} round trips each\n");
    let rows = [("MsgSend/MsgReply", bench_msg(n)), ("pipe pair", bench_pipe(n)), ("unix socketpair", bench_unix(n))];
    let base = rows[0].1.quantile(0.5).max(1) as f64;
    for (name, h) in &rows {
        println!("{name:<17} {}  ({:.1}x MsgSend p50)", h.summary_us(), h.quantile(0.5) as f64 / base);
    }
}
