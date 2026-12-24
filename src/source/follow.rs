//! Follows `audit.jsonl` through `follow.sh` and turns its bytes into events, each exactly once.
//! What was read is remembered across connections, so a new one continues where the last stopped.

use std::sync::Arc;

use super::shell::quote;
use crate::model::{ThreatEvent, now_ms};
use crate::parse;

const SCRIPT: &str = include_str!("follow.sh");
const DAY_MS: u64 = 86_400_000;
/// Enough for a day of a busy node, about 20,000 lines.
pub const BUDGET: u64 = 8 << 20;
/// Haldir's lines are far shorter. Longer ones are skipped instead of kept in memory.
const MAX_LINE: usize = 1 << 20;

/// Where reading stopped: always at the end of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mark {
    /// Timestamp of the first line, which tells rotated files apart.
    file: String,
    offset: u64,
}

/// Start of what is known about the node once the lines being read are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// Nothing is missing since the events already delivered.
    Unchanged,
    /// The first line will tell, but not before this time.
    FirstLine(u64),
    /// The log goes back further than this time; older lines are left out.
    Since(u64),
    At(u64),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Everything logged so far was read. `from` is set when the known period starts anew.
    CaughtUp { from: Option<u64>, events: Vec<ThreatEvent> },
    /// Just logged.
    Live(Vec<ThreatEvent>),
}

pub struct Tail {
    node: Arc<str>,
    mark: Option<Mark>,
    start: Start,
    /// Read while catching up. Kept if the connection drops before the end.
    missed: Vec<ThreatEvent>,
    partial: Vec<u8>,
    /// Inside a line longer than `MAX_LINE`.
    skipping: bool,
    /// False until the script says which file the bytes belong to.
    placed: bool,
    /// Size the log had when it was opened.
    until: Option<u64>,
    caught_up: bool,
}

impl Tail {
    pub fn new(node: &str) -> Self {
        Self {
            node: Arc::from(node),
            mark: None,
            start: Start::FirstLine(0),
            missed: Vec::new(),
            partial: Vec::new(),
            skipping: false,
            placed: false,
            until: None,
            caught_up: false,
        }
    }

    /// Prepares for a new connection and returns the script to run on it.
    pub fn begin(&mut self, path: &str, budget: u64) -> String {
        self.partial.clear();
        self.skipping = false;
        self.placed = false;
        self.until = None;
        self.caught_up = false;
        let (id, off, since) = match &self.mark {
            Some(mark) => (mark.file.clone(), mark.offset.to_string(), String::new()),
            None => {
                let since = now_ms().saturating_sub(DAY_MS);
                self.start = Start::FirstLine(since);
                (String::new(), String::new(), rfc3339(since))
            }
        };
        format!(
            "path={} id={} off={} since={} budget={budget}\n{{\n{SCRIPT}\n}}\n",
            quote(path),
            quote(&id),
            quote(&off),
            quote(&since),
        )
    }

    /// Takes the next bytes the script printed.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut live = Vec::new();
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            let (line, after) = rest.split_at(end);
            rest = after.get(1..).unwrap_or_default();
            self.partial.extend_from_slice(line);
            let line = std::mem::take(&mut self.partial);
            if let Some(place) = line.strip_prefix(b"#at ").filter(|_| !self.skipping) {
                if !live.is_empty() {
                    steps.push(Step::Live(std::mem::take(&mut live)));
                }
                self.place(&String::from_utf8_lossy(place));
            } else if self.placed {
                self.advance(line.len() + 1);
                let event = if self.skipping { None } else { self.read(&line) };
                if self.caught_up { live.extend(event) } else { self.missed.extend(event) }
            }
            self.skipping = false;
            steps.extend(self.check_end());
        }
        self.partial.extend_from_slice(rest);
        if self.partial.len() > MAX_LINE {
            self.advance(self.partial.len());
            self.partial.clear();
            self.skipping = true;
        }
        steps.extend(self.check_end());
        if !live.is_empty() {
            steps.push(Step::Live(live));
        }
        steps
    }

    /// `<file> <offset> <size or -> <ok, gap or new>`
    fn place(&mut self, text: &str) {
        let words: Vec<&str> = text.split(' ').collect();
        let [file, offset, size, flag] = *words.as_slice() else {
            return;
        };
        self.placed = true;
        self.until = size.parse().ok();
        self.mark = parse::rfc3339_ms(file)
            .and_then(|_| Some(Mark { file: file.to_owned(), offset: offset.parse().ok()? }));
        if flag == "gap" {
            self.caught_up = false;
            self.start = Start::FirstLine(0);
        }
    }

    const fn advance(&mut self, bytes: usize) {
        if let Some(mark) = &mut self.mark {
            mark.offset += bytes as u64;
        }
    }

    fn read(&mut self, line: &[u8]) -> Option<ThreatEvent> {
        let line = str::from_utf8(line).ok()?;
        if let Start::FirstLine(floor) | Start::Since(floor) = self.start {
            let time = line.strip_prefix("{\"timestamp\":\"")?.split('"').next()?;
            let ts = parse::rfc3339_ms(time)?;
            if ts < floor {
                self.start = Start::Since(floor);
                return None;
            }
            if matches!(self.start, Start::FirstLine(_)) {
                self.start = Start::At(ts);
            }
        }
        parse::audit_line(&self.node, line)
    }

    fn check_end(&mut self) -> Option<Step> {
        let read = self.mark.as_ref().map_or(0, |m| m.offset) + self.partial.len() as u64;
        if self.caught_up || !self.placed || self.until.is_none_or(|size| read < size) {
            return None;
        }
        self.caught_up = true;
        let from = match std::mem::replace(&mut self.start, Start::Unchanged) {
            Start::Unchanged => None,
            Start::At(ts) | Start::Since(ts) => Some(ts),
            Start::FirstLine(_) => Some(now_ms()),
        };
        Some(Step::CaughtUp { from, events: std::mem::take(&mut self.missed) })
    }
}

/// Milliseconds to the shape of Haldir's timestamps, which sort as text.
fn rfc3339(ms: u64) -> String {
    let (days, rest) = (ms / DAY_MS, ms % DAY_MS);
    // Civil date from days (Howard Hinnant).
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + u64::from(month <= 2);
    let (h, m, s) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60);
    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{:03}000Z", rest % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_written_as_haldir_does() {
        assert_eq!(rfc3339(1_798_118_448_062), "2026-12-24T13:20:48.062000Z");
        for ms in [0, 951_782_400_000, 1_835_395_200_500, 4_102_444_799_999] {
            assert_eq!(parse::rfc3339_ms(&rfc3339(ms)), Some(ms));
        }
    }
}
