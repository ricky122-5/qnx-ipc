//! Tests that need a real QNX kernel. `cargo qnx test` builds them for the
//! target, copies them over ssh and runs them there; on any other OS this
//! file compiles to nothing.
#![cfg(target_os = "qnx")]

use qnx_ipc::rt::{self, PulseTimer};
use qnx_ipc::{fd, Channel, ChannelFlags, Errno, Handler, Open, PathFlags, Received, ResourceManager, Result, Stat};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::thread;
use std::time::Duration;

fn echo_server(chan: Channel, n: usize) -> thread::JoinHandle<i64> {
    thread::spawn(move || {
        let mut buf = [0u8; 128];
        let mut max_rcvid = 0;
        let mut done = 0;
        while done < n {
            if let Received::Message(req) = chan.receive(&mut buf).unwrap() {
                done += 1;
                max_rcvid = max_rcvid.max(req.rcvid());
                if req.data() == b"drop" {
                    drop(req);
                } else if req.data() == b"fail" {
                    req.fail(Errno::EBUSY).unwrap();
                } else {
                    let d = req.data().to_vec();
                    req.reply(d.len() as i64, &d).unwrap();
                }
            }
        }
        max_rcvid
    })
}

#[test]
fn send_receive_reply() {
    let chan = Channel::new().unwrap();
    let conn = chan.connect().unwrap();
    let srv = echo_server(chan, 1);
    let mut out = [0u8; 16];
    assert_eq!(conn.send(b"ping", &mut out).unwrap(), 4);
    assert_eq!(&out[..4], b"ping");
    srv.join().unwrap();
}

#[test]
fn unanswered_request_gives_client_eio() {
    let chan = Channel::new().unwrap();
    let conn = chan.connect().unwrap();
    let srv = echo_server(chan, 2);
    let mut out = [0u8; 4];
    assert_eq!(conn.send(b"drop", &mut out), Err(Errno::EIO));
    assert_eq!(conn.send(b"fail", &mut out), Err(Errno::EBUSY));
    srv.join().unwrap();
}

#[test]
fn receive_ids_are_64_bit() {
    // The reason this crate declares its own FFI: QNX 8 rcvids don't fit
    // in the c_int the libc crate uses.
    let chan = Channel::new().unwrap();
    let conn = chan.connect().unwrap();
    let srv = echo_server(chan, 1);
    conn.send(b"x", &mut [0u8; 1]).unwrap();
    let rcvid = srv.join().unwrap();
    assert!(rcvid > i32::MAX as i64, "rcvid {rcvid:#x}");
}

#[test]
fn typed_call_and_pulse() {
    let chan = Channel::with_flags(ChannelFlags::new()).unwrap();
    let conn = chan.connect().unwrap();
    let srv = thread::spawn(move || {
        let mut buf = [0u8; 64];
        let mut got_pulse = None;
        loop {
            match chan.receive(&mut buf).unwrap() {
                Received::Pulse(p) => got_pulse = Some((p.code, p.value)),
                Received::Message(req) => {
                    let v: u32 = req.decode().unwrap();
                    req.reply_pod(&(v + 1)).unwrap();
                    return got_pulse;
                }
            }
        }
    });
    conn.pulse(7, 99).unwrap();
    let r: u32 = conn.call(&41u32).unwrap();
    assert_eq!(r, 42);
    assert_eq!(srv.join().unwrap(), Some((7, 99)));
}

#[test]
fn short_message_is_rejected_not_misread() {
    let chan = Channel::with_flags(ChannelFlags::new()).unwrap();
    let conn = chan.connect().unwrap();
    let srv = thread::spawn(move || {
        let mut buf = [0u8; 64];
        if let Received::Message(req) = chan.receive(&mut buf).unwrap() {
            match req.decode::<u64>() {
                Ok(v) => req.reply_pod(&v).unwrap(),
                Err(e) => req.fail(e).unwrap(),
            }
        };
    });
    let r: std::result::Result<u64, _> = conn.call(&1u16);
    assert_eq!(r, Err(Errno::EBADMSG));
    srv.join().unwrap();
}

#[test]
fn pulse_timer_ticks() {
    let chan = Channel::with_flags(ChannelFlags::new()).unwrap();
    let conn = chan.connect().unwrap();
    let _t = PulseTimer::periodic(&conn, 3, 10, Duration::from_millis(5)).unwrap();
    let mut buf = [0u8; 64];
    let start = rt::now_ns();
    for _ in 0..10 {
        match chan.receive(&mut buf).unwrap() {
            Received::Pulse(p) => assert_eq!(p.code, 3),
            Received::Message(_) => panic!("unexpected message"),
        }
    }
    let ms = (rt::now_ns() - start) / 1_000_000;
    assert!(ms >= 40, "10 ticks of 5 ms took {ms} ms");
}

// --- resource manager ------------------------------------------------------

#[derive(Default)]
struct Store {
    data: Vec<u8>,
    closes: u32,
}

impl Handler for Store {
    type Handle = ();
    fn open(&mut self, _o: &Open) -> Result<()> {
        Ok(())
    }
    fn read(&mut self, _h: &mut (), off: u64, buf: &mut [u8]) -> Result<usize> {
        let start = (off as usize).min(self.data.len());
        let n = buf.len().min(self.data.len() - start);
        buf[..n].copy_from_slice(&self.data[start..start + n]);
        Ok(n)
    }
    fn write(&mut self, _h: &mut (), off: u64, d: &[u8]) -> Result<usize> {
        let off = off as usize;
        if self.data.len() < off + d.len() {
            self.data.resize(off + d.len(), 0);
        }
        self.data[off..off + d.len()].copy_from_slice(d);
        Ok(d.len())
    }
    fn devctl(&mut self, _h: &mut (), dcmd: u32, _i: &[u8], out: &mut Vec<u8>) -> Result<i32> {
        if dcmd == qnx_ipc::resmgr::dcmd_from::<u32>(qnx_ipc::resmgr::DCMD_MISC, 1) {
            out.extend_from_slice(&(self.data.len() as u32).to_ne_bytes());
            Ok(7)
        } else {
            Err(Errno::ENOTTY)
        }
    }
    fn stat(&mut self, _h: &()) -> Stat {
        Stat { size: self.data.len() as u64, perms: 0o600, ..Stat::default() }
    }
    fn close(&mut self, _h: ()) {
        self.closes += 1;
    }
}

fn start_store(name: &str) -> String {
    let path = format!("/dev/qnx-ipc-test-{}-{name}", std::process::id());
    let rm = ResourceManager::with_path_flags(&path, Store::default(), PathFlags::default().allow_self())
        .expect("pathmgr_link (run as root)");
    thread::spawn(move || {
        if let Err(e) = rm.run() {
            panic!("resource manager stopped: {e}");
        }
    });
    path
}

#[test]
fn resmgr_posix_round_trip() {
    let path = start_store("posix");
    let mut f = OpenOptions::new().read(true).write(true).open(&path).unwrap();
    f.write_all(b"hello resource manager").unwrap();
    f.seek(SeekFrom::Start(6)).unwrap();
    let mut s = String::new();
    f.read_to_string(&mut s).unwrap();
    assert_eq!(s, "resource manager");
    let md = std::fs::metadata(&path).unwrap();
    assert_eq!(md.len(), 22);
    let mut len = 0u32;
    let info = fd::devctl_pod(&f, qnx_ipc::resmgr::dcmd_from::<u32>(qnx_ipc::resmgr::DCMD_MISC, 1), &mut len).unwrap();
    assert_eq!((len, info), (22, 7));
    let mut bogus = 0u32;
    assert_eq!(fd::devctl_pod(&f, 0x4004_05ff, &mut bogus), Err(Errno::ENOTTY));
}

#[test]
fn resmgr_big_write_uses_msgread() {
    let path = start_store("big");
    let big: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &big).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), big);
}

#[test]
fn resmgr_dup_shares_offset() {
    let path = start_store("dup");
    std::fs::write(&path, b"abcdef").unwrap();
    let mut a = File::open(&path).unwrap();
    let fd2 = unsafe { libc::dup(a.as_raw_fd()) };
    assert!(fd2 >= 0, "dup failed");
    let mut b = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fd2) };
    let mut x = [0u8; 3];
    a.read_exact(&mut x).unwrap();
    assert_eq!(&x, b"abc");
    b.read_exact(&mut x).unwrap();
    assert_eq!(&x, b"def", "dup'd descriptor must share the file offset");
}

#[test]
fn resmgr_rejects_subpaths() {
    let path = start_store("sub");
    assert_eq!(File::open(format!("{path}/nope")).unwrap_err().raw_os_error(), Some(libc::ENOENT));
}
