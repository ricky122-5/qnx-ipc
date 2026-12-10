# Codelab: your first QNX resource manager in Rust

**Time:** about 30 minutes. **You'll need:** a Linux x86_64 machine, QNX SDP 8.0 (the free non-commercial license works), QEMU, and basic Rust.

On QNX, a driver is not kernel code. It's an ordinary process that registers a path, like `/dev/thermo`, with the process manager. When any program opens that path, the kernel routes the program's `open`, `read`, `write` and `devctl` calls to your process as messages, and your process replies. That process is a **resource manager**, and it's how QNX serves disks, serial ports, the network stack and almost everything else.

In this codelab you'll write one in Rust: a thermometer at `/dev/thermo` that samples 10 times a second, works with `cat` and `echo`, answers a typed `devctl`, and has a test that runs on QNX. The finished code is in [`docs/codelab/thermo`](codelab/thermo).

You'll use two pieces from this repository:

- **qnx-ipc**, a Rust crate for QNX message passing and resource managers
- **cargo-qnx**, a cargo subcommand that builds for QNX, boots a QEMU target, copies binaries over ssh and runs them

## 1. Set up the toolchain and a QNX target (10 min)

1. Install QNX SDP 8.0 with QNX Software Center. In the package list, also add **QNX SDP 8.0 Rust toolchain** (`com.ferrous.qnx800.host.x86_64.rust.group`) and **mkqnximage**. The default install location is `~/qnx800`.
2. Install QEMU and make sure you have an ssh key:

   ```sh
   sudo apt install qemu-system-x86
   ls ~/.ssh/id_ed25519.pub || ssh-keygen -t ed25519
   ```

3. Install cargo-qnx:

   ```sh
   git clone https://github.com/ricky122-5/qnx-ipc
   cargo install --path qnx-ipc/cargo-qnx
   ```

4. Build a QNX 8.0 image and boot it. `cargo qnx image` runs `mkqnximage` with your ssh key, and `cargo qnx qemu start` boots it with user-mode networking, so you don't need root or a network bridge. ssh to the target is forwarded to `localhost:2222`.

   ```sh
   cd qnx-ipc
   cargo qnx image
   cargo qnx qemu start
   cargo qnx doctor
   ```

   `doctor` should end with `Ready everything checks out`. If your machine has no KVM, QEMU emulates the CPU. That's slow but fine for this codelab.

> **Why the odd CPU model?** Without KVM, QEMU's `-cpu max` boots QNX 8.0 but sshd crashes in OpenSSL's AVX2 code, and older models don't boot at all. cargo-qnx defaults to `Haswell-noTSX,-avx2`, which works.

## 2. Make a project and run it on QNX (5 min)

```sh
cd ..
cargo qnx new thermo
cd thermo
cargo qnx run
```

You'll see the build, the copy, and then `serving /dev/thermo` from the target. Leave it running. In a second terminal, open a shell on the target and talk to your device:

```sh
cargo qnx ssh
# on QNX:
cat /dev/thermo
echo hello > /dev/thermo
cat /dev/thermo
ls -l /dev/thermo
```

Look at `src/main.rs`. The whole driver is a type that implements `Handler`, and `ResourceManager::new` registers the path:

```rust
let rm = ResourceManager::new("/dev/thermo", Device::default())?;
rm.run()
```

### What just happened

Run it again with tracing to watch the messages arrive. Stop `cargo qnx run` with Ctrl+C, then in the QNX shell:

```sh
QNX_IPC_TRACE=1 /tmp/cargo-qnx/thermo &
cat /dev/thermo
```

```text
qnx-ipc: /dev/thermo: connect subtype=2 ioflag=0x8001 path=""
qnx-ipc: /dev/thermo: io 0x101 from scoid=65541 coid=3
qnx-ipc: /dev/thermo: io 0x101 from scoid=65541 coid=3
qnx-ipc: /dev/thermo: io 0x116 from scoid=65541 coid=3
```

`cat` called `open()`, and the C library sent your process an `_IO_CONNECT` message. Then two `_IO_READ` messages (0x101): the first got the text, the second got 0 bytes, which means end of file. Then `_IO_CLOSE` (0x116). Each time, `cat` was blocked until your process replied. That's QNX message passing: send, receive, reply.

qnx-ipc handles the protocol for you: it checks every message's length before reading it, keeps per-open state, tracks file offsets, and always replies, even if your code returns an error or panics. Run `slay thermo` to stop it.

## 3. Turn it into a thermometer (5 min)

Replace the generated device with a thermometer. Add `bytemuck` to `Cargo.toml`, since we'll send a struct over `devctl` in step 5:

```toml
[dependencies]
qnx-ipc = { git = "https://github.com/ricky122-5/qnx-ipc" }
bytemuck = { version = "1", features = ["derive"] }
```

Put the device in `src/lib.rs`, so a client program and a test can share it:

```rust
use qnx_ipc::{Errno, Handler, Open, Result};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Reading {
    pub seq: u64,
    pub milli_c: i32,
    pub _pad: u32,
}

#[derive(Default)]
pub struct Thermo {
    pub latest: Reading,
    pub min: i32,
    pub max: i32,
}

/// Per-open state: the text this reader sees, frozen at its first read.
#[derive(Default)]
pub struct Snapshot(Option<Vec<u8>>);

impl Thermo {
    fn report(&self) -> String {
        let c = |m: i32| m as f64 / 1000.0;
        format!(
            "reading #{}: {:.2} C (min {:.2}, max {:.2})\n",
            self.latest.seq, c(self.latest.milli_c), c(self.min), c(self.max)
        )
    }

    /// Stand-in for reading real hardware.
    fn sample(&mut self) {
        let seq = self.latest.seq + 1;
        let milli_c = 21_000 + ((seq * 37) % 900) as i32;
        self.latest = Reading { seq, milli_c, _pad: 0 };
        if seq == 1 || milli_c < self.min {
            self.min = milli_c;
        }
        if milli_c > self.max {
            self.max = milli_c;
        }
    }
}

impl Handler for Thermo {
    type Handle = Snapshot;

    fn open(&mut self, _open: &Open) -> Result<Snapshot> {
        Ok(Snapshot::default())
    }

    fn read(&mut self, snap: &mut Snapshot, offset: u64, buf: &mut [u8]) -> Result<usize> {
        if offset == 0 || snap.0.is_none() {
            snap.0 = Some(self.report().into_bytes());
        }
        let text = snap.0.as_deref().unwrap();
        let start = (offset as usize).min(text.len());
        let n = buf.len().min(text.len() - start);
        buf[..n].copy_from_slice(&text[start..start + n]);
        Ok(n)
    }

    fn write(&mut self, _snap: &mut Snapshot, _offset: u64, data: &[u8]) -> Result<usize> {
        match data.trim_ascii() {
            b"reset" => {
                self.min = self.latest.milli_c;
                self.max = self.latest.milli_c;
                Ok(data.len())
            }
            _ => Err(Errno::EINVAL),
        }
    }
}
```

A few things to notice:

- `Handle` is your per-open state, what the QNX C library calls the OCB. Here each reader gets a frozen snapshot, so a slow `cat` never sees half of one reading and half of the next.
- Returning `Err(Errno::EINVAL)` from `write` makes the client's `write()` fail with `EINVAL`. You never call a reply function yourself.
- Everything runs in one receive loop, so `&mut self` is all the synchronization you need.

Change `src/main.rs` to serve it:

```rust
use qnx_ipc::ResourceManager;
use thermo::Thermo;

fn main() -> Result<(), qnx_ipc::Errno> {
    let rm = ResourceManager::new("/dev/thermo", Thermo::default())?;
    eprintln!("serving /dev/thermo");
    rm.run()
}
```

Run it with `cargo qnx run` and try `cat /dev/thermo` and `echo reset > /dev/thermo`. The reading stays at #0, because nothing samples yet.

## 4. Sample 10 times a second with a pulse timer (5 min)

A real-time driver shouldn't sleep in a loop or spin up a thread per job. On QNX, a timer can deliver a **pulse**, a tiny non-blocking message, to your own channel. The pulse arrives in the same receive loop as client requests, at a priority you choose.

Add a pulse handler to the `Handler` impl in `src/lib.rs`:

```rust
use qnx_ipc::Pulse;

pub const TICK: i8 = 1;

// inside impl Handler for Thermo:
    fn pulse(&mut self, pulse: Pulse) {
        if pulse.code == TICK {
            self.sample();
        }
    }
```

And start a timer in `main` (the whole `src/main.rs`):

```rust
use qnx_ipc::rt::PulseTimer;
use qnx_ipc::ResourceManager;
use std::time::Duration;
use thermo::{Thermo, TICK};

fn main() -> Result<(), qnx_ipc::Errno> {
    let rm = ResourceManager::new("/dev/thermo", Thermo::default())?;
    let conn = rm.connect_self()?;
    let _timer = PulseTimer::periodic(&conn, TICK, 20, Duration::from_millis(100))?;
    eprintln!("serving /dev/thermo");
    rm.run()
}
```

The `20` is the pulse's priority. With QNX's priority inheritance, the thread that receives the pulse runs at priority 20 while it samples, and at the client's priority while it serves a `cat`. Run it and `cat /dev/thermo` a few times: the reading number climbs.

## 5. Add a typed devctl and a client (3 min)

Text is good for people. Programs want a struct. `devctl` is QNX's typed control call (like `ioctl`), and the command number encodes the direction and size of its data.

In `src/lib.rs`:

```rust
use qnx_ipc::proto::{dcmd_from, DCMD_MISC};

/// "Give me a Reading."
pub const DCMD_THERMO_READ: u32 = dcmd_from::<Reading>(DCMD_MISC, 1);

// inside impl Handler for Thermo:
    fn devctl(&mut self, _snap: &mut Snapshot, dcmd: u32, _input: &[u8], output: &mut Vec<u8>) -> Result<i32> {
        match dcmd {
            DCMD_THERMO_READ => {
                output.extend_from_slice(bytemuck::bytes_of(&self.latest));
                Ok(0)
            }
            _ => Err(Errno::ENOTTY),
        }
    }
```

Then a client, `src/bin/thermo-read.rs`:

```rust
use qnx_ipc::fd::devctl_pod;
use thermo::{Reading, DCMD_THERMO_READ};

fn main() -> std::io::Result<()> {
    let dev = std::fs::File::open("/dev/thermo")?;
    let mut r = Reading::default();
    devctl_pod(&dev, DCMD_THERMO_READ, &mut r)?;
    println!("reading #{}: {} milli-degrees C", r.seq, r.milli_c);
    Ok(())
}
```

Now there are two binaries, so deploy both and try them on the target:

```sh
cargo qnx deploy
cargo qnx ssh
# on QNX:
/tmp/cargo-qnx/thermo &
/tmp/cargo-qnx/thermo-read
```

```text
reading #16: 21592 milli-degrees C
```

The client opened a normal file and made one call. Under the hood that was one `MsgSend` to your process and one reply, with no copying through the kernel beyond the message itself.

## 6. Test it on QNX (2 min)

Tests for a driver should run where the driver runs. Create `tests/device.rs`:

```rust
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
```

`allow_self()` matters: by default QNX never resolves a path to the process that registered it, so a test that serves and opens a device in one process would get `ENOENT` without it.

```sh
cargo qnx test
```

```text
     Running /tmp/cargo-qnx/device-... on root@localhost:2222
test read_write_and_devctl ... ok
    Finished 1 passed, 0 failed, 0 ignored in 4 test binaries on root@localhost:2222 (2.6s)
```

cargo-qnx built the tests for QNX, copied every test binary to the target, ran them there and added up the results.

## What you built, and where to go next

You wrote a QNX driver in about 100 lines of safe Rust. It serves POSIX clients and typed clients, samples on a real-time timer without threads or locks, and is tested on QNX.

Things worth knowing as you go further:

- **A message must always be answered.** In qnx-ipc, a received `Request` that's dropped without a reply answers the client with `EIO`, so a bug can't leave a client blocked forever. You'll see this if you handle raw messages with `Handler::message`.
- **Never trust a message's own lengths.** qnx-ipc checks every field against what the client really sent. If you parse your own messages, use `Request::decode`, which fails with `EBADMSG` instead of reading past the end.
- **Registering a path needs root** (the `PROCMGR_AID_PATHSPACE` ability). On a production system you'd grant just that ability with a security policy instead of running as root.
- See `demos/` in this repository for a 1 kHz version (`sensord`), a latency benchmark of message passing against pipes and sockets (`ipc-bench`), and a demonstration of why priority inheritance matters (`inherit`).
