//! Security check: try to steal another process's open /dev/sensor by
//! sending a forged _IO_DUP that names its connection. The resource manager
//! asks the kernel to verify cross-process dups, so this must fail.
//!
//! Run while another process holds /dev/sensor open, for example
//! `sleep 30 < /dev/sensor &`.
use qnx_ipc::{fd, sys, Errno};
use std::fs::File;

fn main() {
    let f = File::open("/dev/sensor").expect("open /dev/sensor");
    // Find our own server connection id: the victim's is just below it.
    let mine = std::env::args().nth(1).and_then(|s| s.parse::<i32>().ok());
    let mut stolen = 0;
    for scoid in mine.map(|s| s - 8..s).unwrap_or(65536..65546) {
        for coid in 0..4 {
            let m = sys::io_dup {
                type_: sys::_IO_DUP,
                combine_len: 0,
                info: sys::msg_info_hdr { scoid, coid, ..Default::default() },
                handle: 0,
            };
            let mut reply = [0u8; 8];
            match fd::send(&f, bytemuck::bytes_of(&m), &mut reply) {
                Ok(_) => {
                    stolen += 1;
                    println!("dup of scoid={scoid} coid={coid} ACCEPTED");
                }
                Err(e) if e == Errno::EBADF => {}
                Err(e) => println!("scoid={scoid} coid={coid}: {e}"),
            }
        }
    }
    if stolen == 0 {
        println!("forged dups: all refused (EBADF)");
    } else {
        println!("forged dups: {stolen} accepted");
        std::process::exit(1);
    }
}
