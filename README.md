# qnx-ipc

Safe Rust for QNX 8.0 message passing and resource managers, plus `cargo qnx`, a cargo subcommand that builds, deploys and tests Rust code on a QNX target in one command.

- **QNX version:** QNX 8.0 (SDP 8.0)
- **Target:** QEMU x86_64 image made with `mkqnximage` (also builds for aarch64; not yet run on hardware)
- **Crates:** [qnx-ipc](https://crates.io/crates/qnx-ipc) and [cargo-qnx](https://crates.io/crates/cargo-qnx) on crates.io
- **Toolchain:** the Rust toolchain that ships with SDP 8.0 (Ferrocene rustc 1.97 with a prebuilt std for `x86_64-pc-qnx` and `aarch64-unknown-qnx`), linking with `qcc`

```text
qnx-ipc/     the library
demos/       sensord (/dev/sensor at 1 kHz), ipc-bench, inherit, forge-dup
cargo-qnx/   the cargo subcommand
docs/        codelab: your first QNX resource manager in Rust
```

## Why it matters

Automotive and medical teams are moving safety-critical code to Rust to get rid of memory bugs, and a lot of that code runs on QNX. The compiler side is done: SDP 8.0 ships Ferrocene, a Rust toolchain qualified for ISO 26262 and IEC 62304. The libraries aren't there yet. The fix for 64-bit receive IDs in Rust's `libc` ([rust-lang/libc#5571](https://github.com/rust-lang/libc/pull/5571)) is still an open PR, so the obvious way to write a QNX server in Rust today can reply to the wrong client. qnx-ipc and `cargo qnx` are meant to close that gap, so QNX drivers and servers can be written in safe Rust instead of wrapping C.

## What it covers

QNX's own model is processes talking through synchronous messages, and drivers that are ordinary processes serving a path like `/dev/sensor`. Rust can target QNX 8.0 today, but there is no safe crate for that model, so Rust code on QNX ends up calling the C APIs through `unsafe` or skipping them for POSIX. qnx-ipc covers it:

| QNX concept | qnx-ipc |
|---|---|
| `ChannelCreate`, `ConnectAttach` | `Channel`, `Connection` |
| `MsgReceive` / `MsgReply` / `MsgError` | `Channel::receive` returns a `Request` that must be answered |
| `MsgSend`, typed request/response | `Connection::send`, `Connection::call::<Q, R>()` |
| pulses, `timer_create` with `SIGEV_PULSE` | `Connection::pulse`, `rt::PulseTimer` |
| `name_attach` / `name_open` | `NamedServer`, `Connection::open_name` |
| resource managers (`iofunc`/`resmgr`) | `Handler` trait + `ResourceManager` |
| priority inheritance on/off | `ChannelFlags::fixed_priority()` |

What the types enforce:

- **Every message gets a reply.** A `Request` that's dropped without one (an early `?`, a panic) answers the client with `EIO`. Without this, a forgotten reply leaves the client blocked forever.
- **Every message is length checked** before a field is read. A client that lies about a path length or a write size gets `EBADMSG`, not an out-of-bounds read.
- **`dup()` follows the same rules as QNX's resource manager library.** Our first version trusted the connection named in `_IO_DUP`, and `forge-dup` showed that any process could take over another's open file. It now accepts a dup only from the same process, with a kernel-verified dupfd handle, or from a client with the `iofunc/dup` ability.

### Things we found on the way

- **Receive IDs are 64 bits on QNX 8.0** (`rcvid_t` is `_Int64t`). The `libc` crate still passes them as `c_int` to `MsgReply`, `MsgError`, `MsgRead` and friends ([rust-lang/libc#5571](https://github.com/rust-lang/libc/pull/5571), still open). Real rcvids on QNX 8 look like `0x4003000100000001`, so the truncated value replies to the wrong client or fails. qnx-ipc declares its own FFI from the SDP 8.0 headers, and `tests/layout.rs` checks every struct against what `qcc` says on a real target.
- `libc` can't build a `SIGEV_PULSE` sigevent (its fields are private), so `PulseTimer` defines its own and registers it with `MsgRegisterEvent` as QNX 8 requires.
- A process can't open a path it registered itself unless it asks (`PATHMGR_FLAG_SELF`), which is `PathFlags::allow_self()` here.
- Under QEMU without KVM, `-cpu max` boots QNX 8.0 but `sshd` dies in OpenSSL's AVX2 code, and older CPU models don't boot. `cargo qnx qemu start` uses `Haswell-noTSX,-avx2`, which works for both.

## Results on QNX 8.0 (QEMU, no KVM)

These are emulated numbers: compare them with each other, not with real hardware.

`inherit`: a priority 50 client, a priority 30 CPU hog and a priority 10 server on one CPU.

```text
priority inheritance (default)
  server ran requests at priority 50
  reply latency n=100 p50=237.6us p99=376.8us max=555.9us
fixed priority (inheritance off)
  server ran requests at priority 10
  reply latency n=100 p50=16777.2us p99=18874.4us max=19734.6us
```

`ipc-bench`: 64-byte request and reply between two threads.

```text
MsgSend/MsgReply  p50=26.6us   p99=77.8us
pipe pair         p50=188.4us  p99=622.6us   (7.1x)
unix socketpair   p50=344.1us  p99=1572.9us  (12.9x)
```

`cargo qnx test` on the target: 19 passed (library unit tests, the struct layout check, and 10 tests that need a QNX kernel: message passing, EIO on unanswered requests, 64-bit rcvids, pulse timers, and a resource manager driven through `std::fs`).

## Build and run

You need Linux x86_64, [QNX SDP 8.0](https://www.qnx.com/products/everywhere/) with the Rust toolchain package (`com.ferrous.qnx800.host.x86_64.rust.group`) and `mkqnximage`, QEMU (`qemu-system-x86`), and an ssh key in `~/.ssh`.

```sh
# 1. install cargo-qnx (host tool, any Rust toolchain)
cargo install cargo-qnx

# 2. check the setup; it finds the SDP in ~/qnx800, $QNX_SDP or Qnx.toml
cargo qnx doctor

# 3. build a QNX 8.0 QEMU image and boot it (no root needed; ssh on localhost:2222)
cargo qnx image
cargo qnx qemu start

# 4. run the library's tests on QNX
cargo qnx test -p qnx-ipc

# 5. run the demos
cargo qnx run --release -p qnx-ipc-demos --bin inherit
cargo qnx run --release -p qnx-ipc-demos --bin ipc-bench
cargo qnx deploy --release -p qnx-ipc-demos
cargo qnx ssh
#   on the target:
#   /tmp/cargo-qnx/sensord &
#   cat /dev/sensor
#   echo reset > /dev/sensor
#   /tmp/cargo-qnx/sensor-client
#   sleep 30 < /dev/sensor &  on -u qnxuser /tmp/cargo-qnx/forge-dup
```

Without cargo-qnx, the same build is:

```sh
source ~/qnx800/qnxsdp-env.sh
cargo build --release --target x86_64-pc-qnx
```

To use a board instead of QEMU, set `[target] host`, `port` and `user` in `Qnx.toml`.

### cargo qnx commands

| command | does |
|---|---|
| `doctor` | checks the SDP, qcc, Rust std for the target, ssh, QEMU, KVM and that the target answers |
| `build`, `deploy` | `cargo build` with the SDP's environment, then copy the binaries over scp |
| `run --bin X -- args` | build, copy, run on the target, stream output back, exit with its code |
| `test` | `cargo test --no-run`, copy every test binary, run each on the target, one summary |
| `image` | `mkqnximage` for QEMU x86_64 with your ssh public key |
| `qemu start/stop/status` | boot with user-mode networking (no bridge, no root) and wait for ssh |
| `ssh [cmd]` | shell or command on the target |
| `new NAME` | a project with a working resource manager and a `Qnx.toml` |
| `env` | the SDP environment as shell exports |

It uses the SDP's own cargo when the SDP has a Rust std for the target, and falls back to rustup nightly with `-Zbuild-std`.

## Using the library

```toml
[dependencies]
qnx-ipc = "0.1"
```

```rust
use qnx_ipc::{Handler, Open, ResourceManager, Result};

struct Counter(u64);

impl Handler for Counter {
    type Handle = ();
    fn open(&mut self, _: &Open) -> Result<()> { Ok(()) }
    fn read(&mut self, _: &mut (), off: u64, buf: &mut [u8]) -> Result<usize> {
        let text = format!("{}\n", self.0);
        let text = &text.as_bytes()[(off as usize).min(text.len())..];
        let n = text.len().min(buf.len());
        buf[..n].copy_from_slice(&text[..n]);
        Ok(n)
    }
    fn write(&mut self, _: &mut (), _: u64, data: &[u8]) -> Result<usize> {
        self.0 += 1;
        Ok(data.len())
    }
}

fn main() -> Result<()> {
    ResourceManager::new("/dev/counter", Counter(0))?.run()
}
```

The [codelab](docs/codelab.md) builds a device like this step by step.

## Status

Working and tested on QNX 8.0 x86_64 under QEMU: message passing, pulses, pulse timers, named servers, and resource managers with open, read, write, lseek, stat, devctl, dup, close and a raw message fast path. Not done yet: directories (one node per manager), `select`/`ionotify`, `mmap`, multi-threaded receive loops, and running on real aarch64 hardware.

## License

Apache-2.0
