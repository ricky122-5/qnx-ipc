#![cfg(target_os = "qnx")]

use qnx_ipc::fd::devctl_pod;
use qnx_ipc::{PathFlags, ResourceManager};
use std::io::Write;
use thermo::{Reading, Thermo, DCMD_THERMO_READ, TICK};

/// Serve a private copy of the device under a unique name, in this process.
fn serve() -> String {
    let path = format!("/dev/thermo-test-{}", std::process::id());
    let rm = ResourceManager::with_path_flags(&path, Thermo::default(), PathFlags::default().allow_self()).unwrap();
    let conn = rm.connect_self().unwrap();
    // Two samples right away instead of waiting for a timer.
    conn.pulse(TICK, 0).unwrap();
    conn.pulse(TICK, 0).unwrap();
    std::mem::forget(conn);
    std::thread::spawn(move || rm.run());
    path
}

#[test]
fn read_write_and_devctl() {
    let path = serve();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("reading #2:"), "{text}");

    let mut dev = std::fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    dev.write_all(b"reset\n").unwrap();
    assert!(dev.write_all(b"explode").is_err());

    let mut r = Reading::default();
    devctl_pod(&dev, DCMD_THERMO_READ, &mut r).unwrap();
    assert_eq!(r.seq, 2);
}
