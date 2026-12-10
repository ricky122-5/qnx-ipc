//! Checks every `#[repr(C)]` struct in `qnx_ipc::sys` against the layout the
//! QNX SDP 8.0 C compiler gives the same struct. `layout/expected.txt` is the
//! output of `layout/layout.c`, built with qcc and run on QNX 8.0 x86_64.
//! Regenerate it with `cargo qnx run-c tests/layout/layout.c`-style steps in
//! the README if the SDP headers change.

#![cfg(target_pointer_width = "64")]

use core::mem::{offset_of, size_of};
use qnx_ipc::sys::*;
use std::collections::HashMap;

fn expected() -> HashMap<String, usize> {
    include_str!("layout/expected.txt")
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let kind = it.next()?;
            let rest: Vec<&str> = it.collect();
            let (val, name) = rest.split_last()?;
            Some((format!("{kind} {}", name.join(" ")), val.parse().ok()?))
        })
        .collect()
}

#[test]
fn rust_structs_match_qnx_c_layout() {
    let want = expected();
    let mut checked = 0;
    let mut bad = Vec::new();
    let mut check = |key: &str, got: usize| {
        match want.get(key) {
            Some(&w) if w == got => {}
            Some(&w) => bad.push(format!("{key}: C says {w}, Rust has {got}")),
            None => bad.push(format!("{key}: missing from expected.txt")),
        }
        checked += 1;
    };
    macro_rules! s { ($c:literal, $t:ty) => { check(concat!("size ", $c), size_of::<$t>()) } }
    macro_rules! f { ($c:literal, $t:ty, $f:ident) => { check(concat!("off ", $c, ".", stringify!($f)), offset_of!($t, $f)) } }

    s!("struct _msg_info64", msg_info);
    f!("struct _msg_info64", msg_info, pid);
    f!("struct _msg_info64", msg_info, scoid);
    f!("struct _msg_info64", msg_info, coid);
    f!("struct _msg_info64", msg_info, priority);
    f!("struct _msg_info64", msg_info, msglen);
    f!("struct _msg_info64", msg_info, srcmsglen);
    f!("struct _msg_info64", msg_info, dstmsglen);
    f!("struct _msg_info64", msg_info, type_id);
    s!("struct _pulse", pulse);
    f!("struct _pulse", pulse, code);
    f!("struct _pulse", pulse, value);
    f!("struct _pulse", pulse, scoid);
    s!("struct sigevent", sigevent);
    f!("struct sigevent", sigevent, sigev_coid);
    f!("struct sigevent", sigevent, sigev_value);
    f!("struct sigevent", sigevent, sigev_code);
    f!("struct sigevent", sigevent, sigev_priority);
    s!("name_attach_t", name_attach_t);
    f!("name_attach_t", name_attach_t, chid);
    // C sizeof includes padding after the flexible `path` member; what
    // matters is where the path starts, which is the end of the Rust struct.
    check("off struct _io_connect.path", size_of::<io_connect>());
    f!("struct _io_connect", io_connect, subtype);
    f!("struct _io_connect", io_connect, ioflag);
    f!("struct _io_connect", io_connect, path_len);
    f!("struct _io_connect", io_connect, extra_type);
    f!("struct _io_connect", io_connect, extra_len);
    s!("struct _io_read", io_rw);
    f!("struct _io_read", io_rw, nbytes);
    f!("struct _io_read", io_rw, xtype);
    s!("struct _io_write", io_rw);
    s!("struct _io_devctl", io_devctl);
    f!("struct _io_devctl", io_devctl, dcmd);
    f!("struct _io_devctl", io_devctl, nbytes);
    s!("struct _io_devctl_reply", io_devctl_reply);
    f!("struct _io_devctl_reply", io_devctl_reply, ret_val);
    f!("struct _io_devctl_reply", io_devctl_reply, nbytes);
    s!("struct _io_lseek", io_lseek);
    f!("struct _io_lseek", io_lseek, whence);
    f!("struct _io_lseek", io_lseek, offset);
    s!("struct _io_stat", io_stat);
    s!("struct _msg_info_hdr", msg_info_hdr);
    s!("struct _io_dup", io_dup);
    s!("struct __stat_t64_2008", stat_t64_2008);
    f!("struct __stat_t64_2008", stat_t64_2008, st_size);
    f!("struct __stat_t64_2008", stat_t64_2008, st_mode);
    f!("struct __stat_t64_2008", stat_t64_2008, st_nlink);
    f!("struct __stat_t64_2008", stat_t64_2008, st_blocks);
    f!("struct __stat_t64_2008", stat_t64_2008, st_mtim);
    f!("struct __stat_t64_2008", stat_t64_2008, st_ctim);
    s!("struct itimerspec", itimerspec);
    assert!(bad.is_empty(), "{} of {checked} layout checks failed:\n{}", bad.len(), bad.join("\n"));
}
