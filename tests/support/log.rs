//! An audit log written the way Haldir writes it.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use haldir_dashboard::model::now_ms;

/// Rotates before a line that would not fit, exactly as Haldir's writer does.
pub struct Log {
    pub path: PathBuf,
    max: u64,
    backups: usize,
    next: u64,
}

impl Log {
    pub fn new(dir: &Path, max: u64, backups: usize) -> Self {
        Self { path: dir.join("it's audit.jsonl"), max, backups, next: 0 }
    }

    fn backup(&self, n: usize) -> PathBuf {
        PathBuf::from(format!("{}.{n}", self.path.display()))
    }

    /// Each line is one event whose offense count is its position in the log.
    pub fn line(&mut self, age_ms: u64) -> String {
        self.next += 1;
        let ts = haldir_time(now_ms() - age_ms, self.next);
        format!(
            "{{\"timestamp\":\"{ts}\",\"event\":\"waf_detection\",\"client_ip\":\"203.0.113.9\",\"offense_count\":{}}}\n",
            self.next
        )
    }

    pub fn append(&mut self, lines: usize, age_ms: u64) {
        for _ in 0..lines {
            let line = self.line(age_ms);
            let len = fs::metadata(&self.path).map_or(0, |m| m.len());
            if len > 0 && len + line.len() as u64 > self.max {
                self.rotate();
            }
            self.raw(line.as_bytes());
        }
    }

    pub fn rotate(&self) {
        if self.backups == 0 {
            return File::options().write(true).open(&self.path).unwrap().set_len(0).unwrap();
        }
        for n in (1..self.backups).rev() {
            let _ = fs::rename(self.backup(n), self.backup(n + 1));
        }
        fs::rename(&self.path, self.backup(1)).unwrap();
        File::create(&self.path).unwrap();
    }

    pub fn raw(&self, bytes: &[u8]) {
        OpenOptions::new().create(true).append(true).open(&self.path).unwrap().write_all(bytes).unwrap();
    }
}

/// Unique microseconds, since a file is known by its first timestamp.
fn haldir_time(ms: u64, seq: u64) -> String {
    let out =
        Command::new("date").args(["-u", "-r", &(ms / 1000).to_string(), "+%Y-%m-%dT%H:%M:%S"]).output();
    let out = out.ok().filter(|o| o.status.success()).unwrap_or_else(|| {
        let at = format!("@{}", ms / 1000);
        Command::new("date").args(["-u", "-d", &at, "+%Y-%m-%dT%H:%M:%S"]).output().unwrap()
    });
    format!("{}.{:06}Z", String::from_utf8(out.stdout).unwrap().trim(), seq % 1_000_000)
}
