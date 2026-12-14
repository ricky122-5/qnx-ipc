# cargo-qnx

A cargo subcommand that builds, deploys, runs and tests Rust code on a QNX 8.0 target, a QEMU image or a board, in one command.

```sh
cargo install cargo-qnx
cargo qnx doctor                 # check the SDP, qcc, Rust std, ssh and QEMU
cargo qnx image                  # mkqnximage for QEMU x86_64 with your ssh key
cargo qnx qemu start             # boot it, no root, ssh on localhost:2222
cargo qnx test                   # run every test binary on QNX, one summary
cargo qnx run --bin mydriver     # build, copy, run, stream output back
cargo qnx new mydevice           # a project with a working resource manager
```

You need Linux x86_64 with QNX SDP 8.0 and its Rust toolchain package, `mkqnximage`, and QEMU. To use a board instead of QEMU, set `[target] host`, `port` and `user` in `Qnx.toml`.

It's part of [qnx-ipc](https://github.com/ricky122-5/qnx-ipc), safe Rust for QNX message passing and resource managers.

Apache-2.0
