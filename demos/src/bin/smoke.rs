//! Smoke test on a real target: send/receive/reply, typed call, pulses, and
//! that a dropped, unanswered request reaches the client as EIO.
use qnx_ipc::{Channel, Errno, Received};
use std::thread;

fn main() {
    let chan = Channel::new().expect("ChannelCreate");
    let conn = chan.connect().expect("ConnectAttach");
    let server = thread::spawn(move || {
        let mut buf = [0u8; 256];
        let mut max_rcvid = 0i64;
        loop {
            match chan.receive(&mut buf).expect("MsgReceive") {
                Received::Message(req) => {
                    max_rcvid = max_rcvid.max(req.rcvid());
                    match req.data() {
                        b"quit" => {
                            req.reply(0, &[]).unwrap();
                            return max_rcvid;
                        }
                        b"drop" => drop(req), // never answered on purpose
                        d if d.len() == 8 => {
                            let v = u64::from_ne_bytes(d.try_into().unwrap());
                            req.reply_pod(&(v * 2)).unwrap();
                        }
                        d => {
                            let mut up = d.to_vec();
                            up.make_ascii_uppercase();
                            req.reply(up.len() as i64, &up).unwrap();
                        }
                    }
                }
                Received::Pulse(p) => println!("server: pulse code={} value={}", p.code, p.value),
            }
        }
    });

    let mut out = [0u8; 64];
    let n = conn.send(b"hello qnx", &mut out).unwrap();
    println!("send/reply: status={} reply={:?}", n, std::str::from_utf8(&out[..n as usize]).unwrap());
    let doubled: u64 = conn.call(&21u64).unwrap();
    println!("typed call: 21 -> {doubled}");
    conn.pulse(5, 42).unwrap();
    let r = conn.send(b"drop", &mut out);
    println!("dropped request -> client got {:?}", r);
    assert_eq!(r, Err(Errno::EIO));
    conn.send(b"quit", &mut out).unwrap();
    let max = server.join().unwrap();
    println!("largest rcvid seen: {max} (0x{max:x}), above 2^31: {}", max > i32::MAX as i64);
    println!("smoke OK");
}
