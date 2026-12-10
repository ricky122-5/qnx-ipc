//! `Qnx.toml`: where the QNX target lives and how to build for it.
//!
//! Every field is optional. Lookup order for each value is:
//! command line flag, then environment variable, then `Qnx.toml`, then default.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct File {
    #[serde(default)]
    pub sdp: Option<PathBuf>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub target: TargetSection,
    #[serde(default)]
    pub image: ImageSection,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct TargetSection {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub identity: Option<PathBuf>,
    /// Directory on the target that binaries are copied into.
    pub dir: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ImageSection {
    /// Where `cargo qnx image` builds the QEMU image.
    pub dir: Option<PathBuf>,
    /// Extra arguments passed to mkqnximage.
    #[serde(default)]
    pub mkqnximage_args: Vec<String>,
    /// Port on the host forwarded to the image's sshd.
    pub ssh_port: Option<u16>,
}

/// Resolved settings used by every subcommand.
#[derive(Debug, Clone)]
pub struct Config {
    pub root: PathBuf,
    pub sdp: Option<PathBuf>,
    pub arch: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub identity: Option<PathBuf>,
    pub remote_dir: String,
    pub image_dir: PathBuf,
    pub mkqnximage_args: Vec<String>,
}

impl Config {
    pub fn rust_target(&self) -> String {
        rust_target_for(&self.arch)
    }
}

pub fn rust_target_for(arch: &str) -> String {
    match arch {
        "aarch64" | "aarch64le" | "arm64" => "aarch64-unknown-qnx".into(),
        _ => "x86_64-pc-qnx".into(),
    }
}

/// Walk up from `start` to find the directory holding Qnx.toml, or else the
/// outermost Cargo.toml (the workspace root).
pub fn find_root(start: &Path) -> PathBuf {
    let mut cargo_root = None;
    for dir in start.ancestors() {
        if dir.join("Qnx.toml").is_file() {
            return dir.to_path_buf();
        }
        if dir.join("Cargo.toml").is_file() {
            cargo_root = Some(dir.to_path_buf());
        }
    }
    cargo_root.unwrap_or_else(|| start.to_path_buf())
}

pub fn load(cwd: &Path) -> Result<Config> {
    let root = find_root(cwd);
    let path = root.join("Qnx.toml");
    let file: File = if path.is_file() {
        let text = std::fs::read_to_string(&path)?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?
    } else {
        File::default()
    };
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let expand = |p: PathBuf| -> PathBuf {
        match p.to_str() {
            Some(s) if s.starts_with("~/") => PathBuf::from(&home).join(&s[2..]),
            _ => p,
        }
    };

    let image_dir = file
        .image
        .dir
        .clone()
        .map(expand)
        .map(|p| if p.is_relative() { root.join(p) } else { p })
        .unwrap_or_else(|| root.join("target").join("qnx-image"));
    let ssh_port = file.image.ssh_port.unwrap_or(2222);

    Ok(Config {
        sdp: env("QNX_SDP").map(PathBuf::from).or(file.sdp.clone().map(expand)),
        arch: env("CARGO_QNX_ARCH").or(file.arch.clone()).unwrap_or_else(|| "x86_64".into()),
        host: env("CARGO_QNX_HOST").or(file.target.host.clone()).unwrap_or_else(|| "localhost".into()),
        port: env("CARGO_QNX_PORT")
            .and_then(|p| p.parse().ok())
            .or(file.target.port)
            .unwrap_or(ssh_port),
        user: env("CARGO_QNX_USER").or(file.target.user.clone()).unwrap_or_else(|| "root".into()),
        identity: env("CARGO_QNX_IDENTITY")
            .map(PathBuf::from)
            .or(file.target.identity.clone())
            .map(expand),
        remote_dir: file.target.dir.clone().unwrap_or_else(|| "/tmp/cargo-qnx".into()),
        image_dir,
        mkqnximage_args: file.image.mkqnximage_args.clone(),
        root,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_file() {
        let f: File = toml::from_str(
            r#"
            sdp = "~/qnx800"
            arch = "aarch64"
            [target]
            host = "10.0.0.5"
            port = 22
            user = "qnxuser"
            dir = "/data/bin"
            [image]
            ssh_port = 2200
            mkqnximage_args = ["--data-size=200"]
            "#,
        )
        .unwrap();
        assert_eq!(f.target.port, Some(22));
        assert_eq!(f.image.mkqnximage_args.len(), 1);
        assert_eq!(rust_target_for(f.arch.as_deref().unwrap()), "aarch64-unknown-qnx");
    }

    #[test]
    fn rejects_typos() {
        assert!(toml::from_str::<File>("[target]\nhots = \"x\"").is_err());
    }
}
