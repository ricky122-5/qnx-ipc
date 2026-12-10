//! Priority inheritance, shown with numbers.
//!
//! Three threads share one CPU:
//!   client  priority 50  sends a request every 5 ms and times the reply
//!   hog     priority 30  burns CPU in 20 ms bursts (anything mid-priority)
//!   server  priority 10  does 200 us of work per request
//!
//! On a normal QNX channel the server runs each request at the *client's*
//! priority (50), so the hog can't get in the way. With
//! `ChannelFlags::fixed_priority()` the server keeps its own priority (10)
//! and every request waits behind the hog: classic priority inversion,
//! the bug that reset Mars Pathfinder.

use qnx_ipc::rt::{self, Histogram, Policy};
use qnx_ipc::{Channel, ChannelFlags, Received};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const CLIENT_PRIO: i32 = 50;
const HOG_PRIO: i32 = 30;
const SERVER_PRIO: i32 = 10;
const WORK: Duration = Duration::from_micros(200);

struct Outcome {
    latency: Histogram,
    server_prio_seen: i32,
}

fn run(fixed: bool, requests: usize) -> Outcome {
    let flags = ChannelFlags::new();
    let chan = Channel::with_flags(if fixed { flags.fixed_priority() } else { flags }).unwrap();
    let conn = chan.connect().unwrap();
    let stop = Arc::new(AtomicBool::new(false));

    let server = thread::spawn(move || {
        rt::pin_to_cpu(0).unwrap();
        rt::set_priority(SERVER_PRIO, Policy::Fifo).unwrap();
        let mut buf = [0u8; 64];
        let mut seen = 0;
        loop {
            match chan.receive(&mut buf).unwrap() {
                Received::Message(req) => {
                    if req.data() == b"stop" {
                        req.reply(0, &[]).unwrap();
                        return seen;
                    }
                    // While handling: what priority are we running at?
                    seen = rt::current_priority().unwrap();
                    rt::spin_for(WORK);
                    req.reply(0, &[]).unwrap();
                }
                Received::Pulse(_) => {}
            }
        }
    });

    let hog_stop = stop.clone();
    let hog = thread::spawn(move || {
        rt::pin_to_cpu(0).unwrap();
        rt::set_priority(HOG_PRIO, Policy::Fifo).unwrap();
        while !hog_stop.load(Ordering::Relaxed) {
            rt::spin_for(Duration::from_millis(20));
            thread::sleep(Duration::from_millis(2));
        }
    });

    let client = thread::spawn(move || {
        rt::pin_to_cpu(0).unwrap();
        rt::set_priority(CLIENT_PRIO, Policy::Fifo).unwrap();
        let mut h = Histogram::new();
        let mut out = [0u8; 8];
        for _ in 0..requests {
            let t = rt::now_ns();
            conn.send(b"work", &mut out).unwrap();
            h.record(rt::now_ns() - t);
            thread::sleep(Duration::from_millis(5));
        }
        conn.send(b"stop", &mut out).unwrap();
        h
    });

    let latency = client.join().unwrap();
    stop.store(true, Ordering::Relaxed);
    hog.join().unwrap();
    let server_prio_seen = server.join().unwrap();
    Outcome { latency, server_prio_seen }
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(200);
    rt::lock_memory().ok();
    println!("client prio {CLIENT_PRIO}, hog prio {HOG_PRIO} (20 ms bursts), server prio {SERVER_PRIO}, all on CPU 0");
    println!("each request needs {} us of server work; {n} requests per run\n", WORK.as_micros());
    for (name, fixed) in [("priority inheritance (default)", false), ("fixed priority (inheritance off)", true)] {
        let o = run(fixed, n);
        println!("{name}");
        println!("  server ran requests at priority {}", o.server_prio_seen);
        println!("  reply latency {}\n", o.latency.summary_us());
    }
}
