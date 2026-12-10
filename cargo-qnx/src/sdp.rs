//! Finding a QNX SDP 8.0 install and turning its `qnxsdp-env.sh` into an
//! environment cargo can use, without asking the user to source anything.

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct Sdp {
    pub root: PathBuf,
    pub qnx_host: PathBuf,
    pub qnx_target: PathBuf,
    /// Variables that sourcing qnxsdp-env.sh sets or changes.
    pub env: BTreeMap<String, String>,
}

/// Places an SDP is commonly installed, in the order we try them.
pub fn candidates(explicit: Option<&Path>) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = explicit {
        v.push(p.to_path_buf());
    }
    if let Ok(h) = std::env::var("QNX_HOST") {
        // QNX_HOST is <sdp>/host/linux/x86_64
        if let Some(root) = Path::new(&h).ancestors().nth(3) {
            v.push(root.to_path_buf());
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home = PathBuf::from(home);
        v.push(home.join("qnx800"));
        v.push(home.join("qnx").join("qnx800"));
    }
    v.push(PathBuf::from("/opt/qnx800"));
    v
}

pub fn find(explicit: Option<&Path>) -> Result<Sdp> {
    for c in candidates(explicit) {
        if c.join("qnxsdp-env.sh").is_file() {
            return load(&c);
        }
    }
    bail!(
        "no QNX SDP 8.0 found (looked for qnxsdp-env.sh in {}).\n  \
         Install it with QNX Software Center, then set `sdp = \"/path/to/qnx800\"` in Qnx.toml or QNX_SDP.",
        candidates(explicit)
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// Source qnxsdp-env.sh in a clean bash and diff the environment.
pub fn load(root: &Path) -> Result<Sdp> {
    let script = root.join("qnxsdp-env.sh");
    let dump = |pre: &str| -> Result<BTreeMap<String, String>> {
        let out = Command::new("bash")
            .arg("-c")
            .arg(format!("{pre} env -0"))
            .output()
            .context("running bash")?;
        Ok(out
            .stdout
            .split(|b| *b == 0)
            .filter_map(|kv| {
                let s = String::from_utf8_lossy(kv);
                s.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))
            })
            .collect())
    };
    let before = dump("")?;
    let after = dump(&format!("source '{}' >/dev/null 2>&1;", script.display()))?;
    let env: BTreeMap<_, _> = after
        .into_iter()
        .filter(|(k, v)| before.get(k) != Some(v) && k != "_" && k != "SHLVL")
        .collect();
    let qnx_host = env.get("QNX_HOST").map(PathBuf::from).context("qnxsdp-env.sh did not set QNX_HOST")?;
    let qnx_target = env.get("QNX_TARGET").map(PathBuf::from).context("qnxsdp-env.sh did not set QNX_TARGET")?;
    Ok(Sdp { root: root.to_path_buf(), qnx_host, qnx_target, env })
}

impl Sdp {
    pub fn qcc(&self) -> PathBuf {
        self.qnx_host.join("usr/bin/qcc")
    }

    pub fn tool(&self, name: &str) -> PathBuf {
        self.qnx_host.join("usr/bin").join(name)
    }

    /// Environment for `cargo build --target <qnx triple>`: the SDP's own
    /// variables plus the linker and C compiler settings cargo and the `cc`
    /// crate look for.
    pub fn cargo_env(&self, rust_target: &str, arch: &str) -> BTreeMap<String, String> {
        let mut env = self.env.clone();
        let triple_env = rust_target.replace('-', "_");
        let qcc = self.qcc().display().to_string();
        let variant = match arch {
            "aarch64" | "aarch64le" | "arm64" => "gcc_ntoaarch64le",
            _ => "gcc_ntox86_64",
        };
        env.insert(format!("CARGO_TARGET_{}_LINKER", triple_env.to_uppercase()), qcc.clone());
        env.insert(format!("CC_{triple_env}"), qcc.clone());
        env.insert(format!("CXX_{triple_env}"), self.tool("q++").display().to_string());
        env.insert(format!("AR_{triple_env}"), self.tool(&format!("nto{}-ar", arch_dir(arch))).display().to_string());
        env.insert(format!("CFLAGS_{triple_env}"), format!("-V{variant}"));
        env.insert(format!("CXXFLAGS_{triple_env}"), format!("-V{variant}_cxx"));
        env
    }
}

pub fn arch_dir(arch: &str) -> &'static str {
    match arch {
        "aarch64" | "aarch64le" | "arm64" => "aarch64",
        _ => "x86_64",
    }
}
