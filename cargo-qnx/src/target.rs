//! Talking to the QNX target over ssh: copying binaries and running them with
//! their output streamed back line by line.

use crate::config::Config;
use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Target<'a> {
    cfg: &'a Config,
    known_hosts: PathBuf,
}

/// Quote one argument for the target's /bin/sh.
pub fn sh_quote(s: &str) -> String {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./=:,+@%".contains(&b)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

impl<'a> Target<'a> {
    pub fn new(cfg: &'a Config) -> Self {
        let known_hosts = cfg.root.join("target").join("cargo-qnx-known_hosts");
        Target { cfg, known_hosts }
    }

    pub fn describe(&self) -> String {
        format!("{}@{}:{}", self.cfg.user, self.cfg.host, self.cfg.port)
    }

    fn common(&self, cmd: &mut Command, port_flag: &str) {
        if let Some(parent) = self.known_hosts.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        cmd.arg(port_flag)
            .arg(self.cfg.port.to_string())
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=8", "-o", "LogLevel=ERROR"])
            .args(["-o", "StrictHostKeyChecking=accept-new"])
            .arg("-o")
            .arg(format!("UserKnownHostsFile={}", self.known_hosts.display()));
        if let Some(id) = &self.cfg.identity {
            cmd.arg("-i").arg(id);
        }
    }

    fn ssh(&self) -> Command {
        let mut c = Command::new("ssh");
        self.common(&mut c, "-p");
        c.arg(format!("{}@{}", self.cfg.user, self.cfg.host));
        c
    }

    /// Forget the target's host key (a freshly built image has a new one).
    pub fn forget_host_key(&self) {
        let _ = std::fs::remove_file(&self.known_hosts);
    }

    /// Run a shell command on the target and capture stdout.
    pub fn capture(&self, script: &str) -> Result<String> {
        let out = self.ssh().arg(script).stdin(Stdio::null()).output().context("running ssh")?;
        if !out.status.success() {
            bail!(
                "`{}` on {} failed: {}",
                script,
                self.describe(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn reachable(&self) -> bool {
        self.capture("true").is_ok()
    }

    /// Copy files into the remote directory, returning their remote paths.
    pub fn deploy(&self, files: &[PathBuf]) -> Result<Vec<String>> {
        let dir = &self.cfg.remote_dir;
        self.capture(&format!("mkdir -p {}", sh_quote(dir)))?;
        let mut c = Command::new("scp");
        self.common(&mut c, "-P");
        c.arg("-q");
        c.args(files);
        c.arg(format!("{}@{}:{}/", self.cfg.user, self.cfg.host, dir));
        let st = c.status().context("running scp")?;
        if !st.success() {
            bail!("copying to {} failed", self.describe());
        }
        Ok(files
            .iter()
            .map(|f| format!("{}/{}", dir, f.file_name().unwrap().to_string_lossy()))
            .collect())
    }

    /// Run a program on the target, calling `on_line` for each line it prints
    /// (stdout and stderr merged), and return its exit code.
    pub fn run_streaming(
        &self,
        remote: &str,
        args: &[String],
        env: &[(&str, &str)],
        mut on_line: impl FnMut(&str),
    ) -> Result<i32> {
        let mut script = format!("cd {} && ", sh_quote(&self.cfg.remote_dir));
        for (k, v) in env {
            script.push_str(&format!("{}={} ", k, sh_quote(v)));
        }
        script.push_str(&sh_quote(remote));
        for a in args {
            script.push(' ');
            script.push_str(&sh_quote(a));
        }
        script.push_str(" 2>&1");
        let mut child = self
            .ssh()
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .context("running ssh")?;
        let out = child.stdout.take().unwrap();
        for line in BufReader::new(out).lines() {
            on_line(&line.unwrap_or_default());
        }
        let st = child.wait()?;
        // ssh exits 255 for its own failures, else the remote program's code.
        Ok(st.code().unwrap_or(-1))
    }

    pub fn interactive(&self, extra: &[String]) -> Result<i32> {
        let mut c = self.ssh();
        if extra.is_empty() {
            c.arg("-t");
        }
        c.args(extra);
        Ok(c.status()?.code().unwrap_or(-1))
    }
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::sh_quote;

    #[test]
    fn quoting() {
        assert_eq!(sh_quote("abc-1.2/x"), "abc-1.2/x");
        assert_eq!(sh_quote("a b"), "'a b'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert_eq!(sh_quote(""), "''");
    }
}
