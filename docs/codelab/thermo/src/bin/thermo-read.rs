use qnx_ipc::fd::devctl_pod;
use thermo::{Reading, DCMD_THERMO_READ};

fn main() -> std::io::Result<()> {
    let dev = std::fs::File::open("/dev/thermo")?;
    let mut r = Reading::default();
    devctl_pod(&dev, DCMD_THERMO_READ, &mut r)?;
    println!("reading #{}: {} milli-degrees C", r.seq, r.milli_c);
    Ok(())
}
