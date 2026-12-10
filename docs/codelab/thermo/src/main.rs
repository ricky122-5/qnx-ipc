use qnx_ipc::rt::PulseTimer;
use qnx_ipc::ResourceManager;
use std::time::Duration;
use thermo::{Thermo, TICK};

fn main() -> Result<(), qnx_ipc::Errno> {
    let rm = ResourceManager::new("/dev/thermo", Thermo::default())?;
    // Sample 10 times a second. The timer pulses our own channel, so the
    // sampling runs in the same loop as client requests: no locks needed.
    let conn = rm.connect_self()?;
    let _timer = PulseTimer::periodic(&conn, TICK, 20, Duration::from_millis(100))?;
    eprintln!("serving /dev/thermo");
    rm.run()
}
