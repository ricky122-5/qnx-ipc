//! `cargo qnx`: build, deploy, run and test Rust code on QNX 8.0.
//!
//! ```text
//! cargo qnx doctor              check the SDP, toolchain, QEMU and target
//! cargo qnx image               build a QEMU image with mkqnximage
//! cargo qnx qemu start          boot it (no root, no bridge needed)
//! cargo qnx run --bin sensord   build, copy over ssh, run, stream output
//! cargo qnx test                run the test suite on the target
//! ```

mod config;
mod sdp;
mod target;
mod testfmt;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use config::Config;
use sdp::Sdp;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use target::Target;

#[derive(Parser)]
#[command(name = "cargo", bin_name = "cargo")]
enum Cargo {
    /// Build, deploy, run and test Rust code on QNX 8.0
    Qnx(Cli),
}

#[derive(Args)]
#[command(version, about = "Build, deploy, run and test Rust code on QNX 8.0 targets")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check that everything needed is installed and reachable
    Doctor,
    /// Print the SDP environment as shell exports: eval "$(cargo qnx env)"
    Env,
    /// cargo build for the QNX target (extra args go to cargo)
    Build(CargoArgs),
    /// Build, copy to the target, and run one binary
    Run(RunArgs),
    /// Build the tests, run every test binary on the target, and summarize
    Test(CargoArgs),
    /// Build and copy binaries to the target without running them
    Deploy(CargoArgs),
    /// Build a QEMU x86_64 QNX image with mkqnximage
    Image(ImageArgs),
    /// Start, stop or inspect the QEMU target
    Qemu {
        #[command(subcommand)]
        cmd: QemuCmd,
    },
    /// Open a shell on the target, or run a command there
    Ssh {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        cmd: Vec<String>,
    },
    /// Create a new project with a resource manager you can run right away
    New {
        name: String,
    },
}

#[derive(Args, Clone, Default)]
struct CargoArgs {
    /// Build in release mode
    #[arg(long, short)]
    release: bool,
    /// Package to build (-p)
    #[arg(long, short)]
    package: Option<String>,
    /// Arguments passed through to cargo
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    rest: Vec<String>,
}

#[derive(Args)]
struct RunArgs {
    #[arg(long, short)]
    release: bool,
    #[arg(long, short)]
    package: Option<String>,
    /// Binary to run
    #[arg(long)]
    bin: Option<String>,
    /// Example to run
    #[arg(long)]
    example: Option<String>,
    /// Arguments for the program, after --
    #[arg(last = true)]
    args: Vec<String>,
}

#[derive(Args)]
struct ImageArgs {
    /// Rebuild even if an image already exists
    #[arg(long)]
    force: bool,
}

#[derive(Subcommand)]
enum QemuCmd {
    /// Boot the image in the background and wait for ssh
    Start {
        /// QEMU CPU model (see `cargo qnx doctor` for why the default is what it is)
        #[arg(long, default_value = DEFAULT_CPU)]
        cpu: String,
        #[arg(long, default_value_t = 2)]
        smp: u32,
        #[arg(long, default_value = "1G")]
        mem: String,
    },
    /// Shut the QEMU target down
    Stop,
    /// Is it running, and does ssh answer?
    Status,
}

/// Under QEMU's TCG (no KVM), `-cpu max` boots but sshd dies with a memory
/// fault in OpenSSL's AVX2 code; qemu64, Nehalem and SandyBridge don't boot
/// QNX 8.0 at all. Haswell without TSX and AVX2 works for both.
const DEFAULT_CPU: &str = "Haswell-noTSX,-avx2";

fn main() {
    let Cargo::Qnx(cli) = Cargo::parse();
    if let Err(e) = real_main(cli) {
        eprintln!("{} {:#}", style::red("error:"), e);
        std::process::exit(1);
    }
}

fn real_main(cli: Cli) -> Result<()> {
    let cwd = std::env::current_dir()?;
    let cfg = config::load(&cwd)?;
    match cli.cmd {
        Cmd::Doctor => doctor(&cfg),
        Cmd::Env => {
            let sdp = sdp::find(cfg.sdp.as_deref())?;
            for (k, v) in sdp.cargo_env(&cfg.rust_target(), &cfg.arch) {
                println!("export {}={}", k, target::sh_quote(&v));
            }
            Ok(())
        }
        Cmd::Build(a) => {
            let sdp = sdp::find(cfg.sdp.as_deref())?;
            let exes = build(&cfg, &sdp, "build", &a, false)?;
            for e in exes {
                println!("{}", e.display());
            }
            Ok(())
        }
        Cmd::Deploy(a) => {
            let sdp = sdp::find(cfg.sdp.as_deref())?;
            let exes = build(&cfg, &sdp, "build", &a, false)?;
            let t = Target::new(&cfg);
            let remote = t.deploy(&exes)?;
            for r in remote {
                status("Deployed", &format!("{} on {}", r, t.describe()));
            }
            Ok(())
        }
        Cmd::Run(a) => run(&cfg, a),
        Cmd::Test(a) => test(&cfg, a),
        Cmd::Image(a) => image(&cfg, a.force),
        Cmd::Qemu { cmd } => qemu(&cfg, cmd),
        Cmd::Ssh { cmd } => {
            let code = Target::new(&cfg).interactive(&cmd)?;
            std::process::exit(code);
        }
        Cmd::New { name } => new_project(&cwd, &name),
    }
}

// ---------------------------------------------------------------- build ---

/// Which cargo to use: the SDP's own (Ferrocene, ships a prebuilt std for
/// the QNX targets), else rustup nightly with build-std.
enum Toolchain {
    Sdp(PathBuf),
    NightlyBuildStd,
}

fn toolchain(sdp: &Sdp, rust_target: &str) -> Toolchain {
    let cargo = sdp.tool("cargo");
    let rustc = sdp.tool("rustc");
    if cargo.is_file() && rustc.is_file() {
        if let Ok(out) = Command::new(&rustc).args(["--print", "sysroot"]).output() {
            let sysroot = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if Path::new(&sysroot).join("lib/rustlib").join(rust_target).is_dir() {
                return Toolchain::Sdp(cargo);
            }
        }
    }
    Toolchain::NightlyBuildStd
}

fn cargo_command(cfg: &Config, sdp: &Sdp, sub: &str) -> Command {
    let target = cfg.rust_target();
    let mut env: BTreeMap<String, String> = sdp.cargo_env(&target, &cfg.arch);
    let mut cmd = match toolchain(sdp, &target) {
        Toolchain::Sdp(cargo) => {
            let mut c = Command::new(cargo);
            c.arg(sub);
            c
        }
        Toolchain::NightlyBuildStd => {
            // Keep rustup's cargo ahead of the SDP's on PATH.
            env.remove("PATH");
            let mut c = Command::new("cargo");
            c.args(["+nightly", sub, "-Zbuild-std=std,panic_abort"]);
            c
        }
    };
    cmd.envs(env).arg("--target").arg(&target).current_dir(&cfg.root);
    cmd
}

/// Run `cargo <sub>` for the QNX target and return the executables it made.
/// With `tests`, only test harness executables are returned.
fn build(cfg: &Config, sdp: &Sdp, sub: &str, a: &CargoArgs, tests: bool) -> Result<Vec<PathBuf>> {
    let mut cmd = cargo_command(cfg, sdp, sub);
    cmd.arg("--message-format=json-render-diagnostics");
    if a.release {
        cmd.arg("--release");
    }
    if let Some(p) = &a.package {
        cmd.args(["-p", p]);
    }
    if tests {
        cmd.arg("--no-run");
    }
    cmd.args(&a.rest);
    status("Building", &format!("for {} ({})", cfg.rust_target(), toolchain_name(sdp, &cfg.rust_target())));
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn().context("running cargo")?;
    let mut exes = Vec::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line?;
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        if v["reason"] != "compiler-artifact" {
            continue;
        }
        let Some(exe) = v["executable"].as_str() else { continue };
        let is_test = v["profile"]["test"].as_bool().unwrap_or(false);
        if tests == is_test {
            exes.push(PathBuf::from(exe));
        }
    }
    if !child.wait()?.success() {
        bail!("cargo {sub} failed");
    }
    Ok(exes)
}

fn toolchain_name(sdp: &Sdp, target: &str) -> &'static str {
    match toolchain(sdp, target) {
        Toolchain::Sdp(_) => "SDP Rust",
        Toolchain::NightlyBuildStd => "nightly + build-std",
    }
}

// ------------------------------------------------------------------ run ---

fn run(cfg: &Config, a: RunArgs) -> Result<()> {
    let sdp = sdp::find(cfg.sdp.as_deref())?;
    let mut rest = Vec::new();
    if let Some(b) = &a.bin {
        rest.extend(["--bin".to_string(), b.clone()]);
    }
    if let Some(e) = &a.example {
        rest.extend(["--example".to_string(), e.clone()]);
    }
    let exes = build(cfg, &sdp, "build", &CargoArgs { release: a.release, package: a.package.clone(), rest }, false)?;
    let exe = match exes.as_slice() {
        [one] => one.clone(),
        [] => bail!("nothing to run: the build produced no executable"),
        many => bail!(
            "more than one binary; pick one with --bin: {}",
            many.iter().map(|p| target::file_name(p)).collect::<Vec<_>>().join(", ")
        ),
    };
    let t = Target::new(cfg);
    ensure_reachable(&t)?;
    let remote = t.deploy(&[exe])?;
    status("Running", &format!("{} on {}", remote[0], t.describe()));
    let code = t.run_streaming(&remote[0], &a.args, &[], |l| println!("{l}"))?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

// ----------------------------------------------------------------- test ---

fn test(cfg: &Config, a: CargoArgs) -> Result<()> {
    let sdp = sdp::find(cfg.sdp.as_deref())?;
    // Arguments after `--` go to the test binaries, as with cargo test.
    let (cargo_rest, test_args) = match a.rest.iter().position(|x| x == "--") {
        Some(i) => (a.rest[..i].to_vec(), a.rest[i + 1..].to_vec()),
        None => (a.rest.clone(), Vec::new()),
    };
    let exes = build(cfg, &sdp, "test", &CargoArgs { rest: cargo_rest, ..a }, true)?;
    if exes.is_empty() {
        bail!("no test binaries were built");
    }
    let t = Target::new(cfg);
    ensure_reachable(&t)?;
    let remote = t.deploy(&exes)?;
    let started = Instant::now();
    let mut total = testfmt::Tally::default();
    let mut bad_bins = Vec::new();
    for r in &remote {
        status("Running", &format!("{} on {}", r, t.describe()));
        let mut tally = testfmt::Tally::default();
        let code = t.run_streaming(r, &test_args, &[("RUST_BACKTRACE", "1")], |l| {
            tally.line(l);
            println!("{l}");
        })?;
        total.passed += tally.passed;
        total.failed += tally.failed;
        total.ignored += tally.ignored;
        total.failures.extend(tally.failures.iter().map(|f| format!("{}: {f}", target::file_name(Path::new(r)))));
        if code != 0 || !tally.ok() {
            bad_bins.push((target::file_name(Path::new(r)), code, tally.finished));
        }
    }
    println!();
    let ok = total.failed == 0 && bad_bins.is_empty();
    let summary = format!(
        "{} passed, {} failed, {} ignored in {} test binaries on {} ({:.1}s)",
        total.passed,
        total.failed,
        total.ignored,
        remote.len(),
        t.describe(),
        started.elapsed().as_secs_f64()
    );
    if ok {
        status("Finished", &summary);
        Ok(())
    } else {
        for f in &total.failures {
            eprintln!("  failed: {f}");
        }
        for (b, code, finished) in &bad_bins {
            if !finished {
                eprintln!("  {b}: exited with {code} before printing a result (crash?)");
            }
        }
        bail!("{summary}")
    }
}

fn ensure_reachable(t: &Target) -> Result<()> {
    if !t.reachable() {
        bail!(
            "can't reach the target at {} over ssh.\n  \
             Start the QEMU target with `cargo qnx qemu start`, or set [target] in Qnx.toml.",
            t.describe()
        );
    }
    Ok(())
}

// ---------------------------------------------------------------- image ---

fn image(cfg: &Config, force: bool) -> Result<()> {
    let sdp = sdp::find(cfg.sdp.as_deref())?;
    let dir = &cfg.image_dir;
    if dir.join("output/ifs.bin").is_file() && !force {
        status("Fresh", &format!("image already built in {} (use --force to rebuild)", dir.display()));
        return Ok(());
    }
    if cfg.arch != "x86_64" {
        bail!("`cargo qnx image` builds QEMU x86_64 images only; use your board's BSP for {}", cfg.arch);
    }
    let pubkey = ssh_pubkey()?;
    std::fs::create_dir_all(dir)?;
    let mk = sdp.root.join("host/common/bin/mkqnximage");
    if !mk.is_file() {
        bail!("mkqnximage not found at {}; install com.qnx.qnx800.host.mkqnximage with QNX Software Center", mk.display());
    }
    status("Building", &format!("QEMU image in {}", dir.display()));
    let mut cmd = Command::new(&mk);
    cmd.envs(&sdp.env)
        .current_dir(dir)
        .args(["--type=qemu", "--arch=x86_64", "--noprompt", "--hostname=qnxvm", "--data-size=256"])
        .arg(format!("--ssh-ident={}", pubkey.display()))
        .args(&cfg.mkqnximage_args);
    if force {
        cmd.arg("--clean");
    }
    if !cmd.status().context("running mkqnximage")?.success() {
        bail!("mkqnximage failed");
    }
    Target::new(cfg).forget_host_key();
    status("Finished", "image built; boot it with `cargo qnx qemu start`");
    Ok(())
}

/// The public key mkqnximage puts in the image's authorized_keys. It has to
/// be the .pub file: given a private key, mkqnximage silently installs that.
fn ssh_pubkey() -> Result<PathBuf> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    for name in ["id_ed25519.pub", "id_ecdsa.pub", "id_rsa.pub"] {
        let p = home.join(".ssh").join(name);
        if p.is_file() {
            return Ok(p);
        }
    }
    bail!("no ssh public key in ~/.ssh; create one with `ssh-keygen -t ed25519`")
}

// ----------------------------------------------------------------- qemu ---

fn qemu(cfg: &Config, cmd: QemuCmd) -> Result<()> {
    let out = cfg.image_dir.join("output");
    let pidfile = out.join("qemu.pid");
    let t = Target::new(cfg);
    match cmd {
        QemuCmd::Status => {
            match running_pid(&pidfile) {
                Some(pid) => status("Running", &format!("QEMU pid {pid}")),
                None => status("Stopped", "QEMU is not running"),
            }
            if t.reachable() {
                let info = t.capture("uname -a").unwrap_or_default();
                status("Reachable", &format!("{} ({})", t.describe(), info.trim()));
            } else {
                status("Unreachable", &t.describe());
            }
            Ok(())
        }
        QemuCmd::Stop => {
            match running_pid(&pidfile) {
                Some(pid) => {
                    Command::new("kill").arg(pid.to_string()).status()?;
                    let _ = std::fs::remove_file(&pidfile);
                    status("Stopped", &format!("QEMU pid {pid}"));
                }
                None => status("Stopped", "QEMU was not running"),
            }
            Ok(())
        }
        QemuCmd::Start { cpu, smp, mem } => {
            if let Some(pid) = running_pid(&pidfile) {
                status("Running", &format!("QEMU already up (pid {pid})"));
                return Ok(());
            }
            let ifs = out.join("ifs.bin");
            let disk = out.join("disk-qemu.vmdk");
            if !ifs.is_file() {
                bail!("no image in {}; build one with `cargo qnx image`", cfg.image_dir.display());
            }
            let kvm = Path::new("/dev/kvm").exists();
            let mut c = Command::new("qemu-system-x86_64");
            c.args(["-smp", &smp.to_string(), "-m", &mem, "-display", "none", "-daemonize"])
                .arg("-pidfile")
                .arg(&pidfile)
                .arg("-serial")
                .arg(format!("file:{}", out.join("serial.log").display()))
                .arg("-kernel")
                .arg(&ifs)
                .arg("-drive")
                .arg(format!("file={},if=ide,id=drv0", disk.display()))
                // User-mode networking: no tap device, bridge or root needed.
                .args(["-netdev", &format!("user,id=net0,hostfwd=tcp:127.0.0.1:{}-:22", cfg.port)])
                .args(["-device", "virtio-net-pci,netdev=net0"])
                .args(["-object", "rng-random,filename=/dev/urandom,id=rng0", "-device", "virtio-rng-pci,rng=rng0"]);
            if kvm {
                c.args(["-enable-kvm", "-cpu", "host"]);
            } else {
                c.args(["-cpu", &cpu]);
            }
            status(
                "Booting",
                &format!("QNX 8.0 under QEMU ({}), ssh on localhost:{}", if kvm { "KVM" } else { "TCG, no KVM" }, cfg.port),
            );
            // QEMU warns about every CPU feature TCG can't emulate; keep that
            // in a log unless it fails.
            let log = out.join("qemu.log");
            c.stderr(std::fs::File::create(&log)?);
            if !c.status().context("running qemu-system-x86_64 (is QEMU installed?)")?.success() {
                bail!("QEMU failed to start:\n{}", std::fs::read_to_string(&log).unwrap_or_default());
            }
            t.forget_host_key();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(180) {
                if t.reachable() {
                    status("Ready", &format!("{} after {:.0}s", t.describe(), start.elapsed().as_secs_f64()));
                    return Ok(());
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            bail!("QEMU started but ssh didn't answer within 3 minutes; see {}", out.join("serial.log").display())
        }
    }
}

fn running_pid(pidfile: &Path) -> Option<u32> {
    let pid: u32 = std::fs::read_to_string(pidfile).ok()?.trim().parse().ok()?;
    Path::new(&format!("/proc/{pid}")).exists().then_some(pid)
}

// --------------------------------------------------------------- doctor ---

fn doctor(cfg: &Config) -> Result<()> {
    let mut problems = 0;
    let mut check = |ok: bool, what: &str, detail: String| {
        if ok {
            println!("  {} {what}: {detail}", style::green("ok"));
        } else {
            problems += 1;
            println!("  {} {what}: {detail}", style::red("!!"));
        }
    };
    println!("cargo-qnx doctor (project root {})", cfg.root.display());
    let sdp = sdp::find(cfg.sdp.as_deref());
    match &sdp {
        Ok(s) => check(true, "QNX SDP", format!("{} (target files in {})", s.root.display(), s.qnx_target.display())),
        Err(e) => check(false, "QNX SDP", format!("{e:#}")),
    }
    if let Ok(s) = &sdp {
        check(s.qcc().is_file(), "qcc", s.qcc().display().to_string());
        let target = cfg.rust_target();
        match toolchain(s, &target) {
            Toolchain::Sdp(cargo) => {
                let v = Command::new(s.tool("rustc"))
                    .arg("--version")
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_default();
                check(true, "Rust", format!("{v} with prebuilt std for {target} ({})", cargo.display()));
            }
            Toolchain::NightlyBuildStd => {
                let ok = Command::new("cargo").args(["+nightly", "--version"]).output().map(|o| o.status.success()).unwrap_or(false);
                check(ok, "Rust", format!("SDP has no Rust for {target}; using rustup nightly + build-std"));
            }
        }
    }
    let have = |bin: &str| Command::new("sh").arg("-c").arg(format!("command -v {bin}")).output().map(|o| o.status.success()).unwrap_or(false);
    check(have("ssh") && have("scp"), "ssh/scp", "needed to reach the target".into());
    check(have("qemu-system-x86_64"), "QEMU", "qemu-system-x86_64 (only for the QEMU target)".into());
    let kvm = Path::new("/dev/kvm").exists();
    println!(
        "  {} KVM: {}",
        if kvm { style::green("ok") } else { style::yellow("--") },
        if kvm {
            "available".to_string()
        } else {
            format!("not available; QEMU will use TCG (slow) with -cpu {DEFAULT_CPU}, the model where QNX 8.0 sshd works")
        }
    );
    let img = cfg.image_dir.join("output/ifs.bin");
    println!(
        "  {} QEMU image: {}",
        if img.is_file() { style::green("ok") } else { style::yellow("--") },
        if img.is_file() { cfg.image_dir.display().to_string() } else { "none yet (`cargo qnx image` makes one; not needed for hardware)".into() }
    );
    let t = Target::new(cfg);
    let reach = t.reachable();
    check(
        reach,
        "target",
        if reach {
            format!("{} ({})", t.describe(), t.capture("uname -sr").unwrap_or_default().trim())
        } else {
            format!("{} not answering; `cargo qnx qemu start`?", t.describe())
        },
    );
    println!();
    if problems == 0 {
        status("Ready", "everything checks out");
        Ok(())
    } else {
        bail!("{problems} problem(s) found")
    }
}

// ------------------------------------------------------------------ new ---

fn new_project(cwd: &Path, name: &str) -> Result<()> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("project name must be letters, digits, - or _");
    }
    let dir = cwd.join(name);
    if dir.exists() {
        bail!("{} already exists", dir.display());
    }
    std::fs::create_dir_all(dir.join("src"))?;
    let crate_name = name.replace('-', "_");
    let write = |p: &str, s: String| -> Result<()> {
        let mut f = std::fs::File::create(dir.join(p))?;
        f.write_all(s.as_bytes())?;
        Ok(())
    };
    write(
        "Cargo.toml",
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\n\
             qnx-ipc = {{ git = \"https://github.com/ricky122-5/qnx-ipc\" }}\n"
        ),
    )?;
    write(
        "Qnx.toml",
        "# Settings for cargo-qnx. Everything here is optional.\n\
         # sdp = \"~/qnx800\"\n\
         arch = \"x86_64\"\n\n\
         [target]\n\
         host = \"localhost\"\n\
         port = 2222\n\
         user = \"root\"\n\
         dir = \"/tmp/cargo-qnx\"\n"
            .into(),
    )?;
    write(".gitignore", "/target\n".into())?;
    write(
        "src/main.rs",
        format!(
            r#"//! {name}: serves /dev/{crate_name}. Try `cat /dev/{crate_name}` and
//! `echo hi > /dev/{crate_name}` on the target.

use qnx_ipc::{{Handler, Open, ResourceManager, Result}};

#[derive(Default)]
struct Device {{
    last: Vec<u8>,
    writes: u64,
}}

impl Handler for Device {{
    type Handle = ();

    fn open(&mut self, _open: &Open) -> Result<()> {{
        Ok(())
    }}

    fn read(&mut self, _h: &mut (), offset: u64, buf: &mut [u8]) -> Result<usize> {{
        let text = format!("writes: {{}}\nlast: {{}}\n", self.writes, String::from_utf8_lossy(&self.last).trim_end());
        let text = text.as_bytes();
        let start = (offset as usize).min(text.len());
        let n = buf.len().min(text.len() - start);
        buf[..n].copy_from_slice(&text[start..start + n]);
        Ok(n)
    }}

    fn write(&mut self, _h: &mut (), _offset: u64, data: &[u8]) -> Result<usize> {{
        self.last = data.to_vec();
        self.writes += 1;
        Ok(data.len())
    }}
}}

fn main() -> std::result::Result<(), qnx_ipc::Errno> {{
    let rm = ResourceManager::new("/dev/{crate_name}", Device::default())?;
    eprintln!("serving /dev/{crate_name}");
    rm.run()
}}
"#
        ),
    )?;
    status("Created", &format!("{} (run it with `cd {name} && cargo qnx run`)", dir.display()));
    Ok(())
}

// ---------------------------------------------------------------- output ---

fn status(word: &str, msg: &str) {
    eprintln!("{:>12} {msg}", style::green_bold(word));
}

mod style {
    use std::io::IsTerminal;
    fn paint(code: &str, s: &str) -> String {
        if std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    pub fn green_bold(s: &str) -> String {
        paint("1;32", s)
    }
    pub fn green(s: &str) -> String {
        paint("32", s)
    }
    pub fn red(s: &str) -> String {
        paint("1;31", s)
    }
    pub fn yellow(s: &str) -> String {
        paint("33", s)
    }
}
