//! Reads libtest's plain output as it streams back from the target and
//! keeps a per-binary tally, so `cargo qnx test` can print one summary for a
//! whole workspace the way `cargo test` does on the host.

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tally {
    pub passed: u32,
    pub failed: u32,
    pub ignored: u32,
    pub failures: Vec<String>,
    /// True once a `test result:` line was seen.
    pub finished: bool,
}

impl Tally {
    /// Feed one line of output.
    pub fn line(&mut self, line: &str) {
        let l = line.trim_end();
        if let Some(rest) = l.strip_prefix("test ") {
            // "test foo::bar ... ok" / "... FAILED" / "... ignored"
            if let Some((name, status)) = rest.rsplit_once(" ... ") {
                match status.split_whitespace().next().unwrap_or("") {
                    "ok" => self.passed += 1,
                    "FAILED" => {
                        self.failed += 1;
                        self.failures.push(name.to_string());
                    }
                    "ignored" | "ignored," => self.ignored += 1,
                    _ => {}
                }
                return;
            }
        }
        if l.starts_with("test result:") {
            self.finished = true;
        }
    }

    pub fn ok(&self) -> bool {
        self.failed == 0 && self.finished
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_a_libtest_run() {
        let out = "\nrunning 4 tests\n\
            test channel::roundtrip ... ok\n\
            test pulse::code ... ok\n\
            test resmgr::read_past_eof ... FAILED\n\
            test slow ... ignored, needs hw\n\
            \nfailures:\n\n---- resmgr::read_past_eof stdout ----\n\
            \ntest result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out\n";
        let mut t = Tally::default();
        out.lines().for_each(|l| t.line(l));
        assert_eq!((t.passed, t.failed, t.ignored), (2, 1, 1));
        assert_eq!(t.failures, vec!["resmgr::read_past_eof"]);
        assert!(t.finished && !t.ok());
    }

    #[test]
    fn crash_before_summary_is_not_ok() {
        let mut t = Tally::default();
        t.line("test a ... ok");
        assert!(!t.ok());
    }
}
