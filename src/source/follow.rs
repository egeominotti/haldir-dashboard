//! Follows `audit.jsonl` through `follow.sh` and turns its bytes into events, each exactly once.
//! What was read is remembered across connections, so a new one continues where the last stopped.

use std::collections::VecDeque;
use std::sync::Arc;

use serde::de::IgnoredAny;

use super::shell::quote;
use crate::model::{ThreatEvent, now_ms};
use crate::parse;

const SCRIPT: &str = include_str!("follow.sh");
const DAY_MS: u64 = 86_400_000;
/// Enough for a day of a busy node, about 20,000 lines.
pub const BUDGET: u64 = 8 << 20;
/// Haldir's lines are far shorter. Longer ones are skipped instead of kept in memory.
const MAX_LINE: usize = 1 << 20;
/// Lines among which a second one for the same request is looked for.
const TWINS: usize = 16;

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
    /// Everything logged so far was read. `from` is set when the known period starts anew, and is
    /// `u64::MAX` when it starts now.
    CaughtUp { from: Option<u64>, events: Vec<ThreatEvent> },
    /// Just logged.
    Live(Vec<ThreatEvent>),
    /// The log is there and may not be read. Everything goes on from here once it can be.
    Unreadable,
    /// The script ended, to be run anew: only from here it is known where to continue.
    Again,
}

pub struct Tail {
    node: Arc<str>,
    mark: Option<Mark>,
    start: Start,
    /// Read while catching up. Kept if the connection drops before the end.
    missed: Vec<ThreatEvent>,
    recent: VecDeque<ThreatEvent>,
    partial: Vec<u8>,
    /// Inside a line longer than `MAX_LINE`.
    skipping: bool,
    /// False until the script says which file the bytes belong to.
    placed: bool,
    /// Bytes of the last line, with its end.
    last: usize,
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
            recent: VecDeque::new(),
            partial: Vec::new(),
            skipping: false,
            placed: false,
            last: 0,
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
                steps.extend(self.place(&String::from_utf8_lossy(place)));
            } else if self.placed {
                self.last = line.len() + 1;
                self.advance(self.last);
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

    /// `<file> <offset> <size or -> <ok, gap, new, none or again>`
    fn place(&mut self, text: &str) -> Option<Step> {
        let words: Vec<&str> = text.split(' ').collect();
        let [file, offset, size, flag] = *words.as_slice() else {
            return None;
        };
        if matches!(flag, "none" | "again") {
            // The end of a line before this is not in the file. If it cut one, that is read again.
            if let Some(mark) = self.mark.as_mut().filter(|_| self.placed) {
                mark.offset = mark.offset.saturating_sub(self.last as u64);
            }
            (self.placed, self.caught_up) = (false, false);
            return Some(if flag == "none" { Step::Unreadable } else { Step::Again });
        }
        self.placed = true;
        self.until = size.parse().ok();
        self.mark = parse::rfc3339_ms(file)
            .and_then(|_| Some(Mark { file: file.to_owned(), offset: offset.parse().ok()? }));
        if flag == "gap" {
            self.caught_up = false;
            self.start = Start::FirstLine(0);
        }
        None
    }

    const fn advance(&mut self, bytes: usize) {
        if let Some(mark) = &mut self.mark {
            mark.offset += bytes as u64;
        }
    }

    fn read(&mut self, line: &[u8]) -> Option<ThreatEvent> {
        let line = whole(line)?;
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
        let event = parse::audit_line(&self.node, line)?;
        if self.recent.iter().any(|before| is_twin(before, &event)) {
            return None;
        }
        self.recent.push_back(event.clone());
        if self.recent.len() > TWINS {
            self.recent.pop_front();
        }
        Some(event)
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
            // The present, whatever the clock of the node says.
            Start::FirstLine(_) => Some(u64::MAX),
        };
        Some(Step::CaughtUp { from, events: std::mem::take(&mut self.missed) })
    }
}

/// After a power cut or on a full disk a line can lack its end, and what comes next, zeros or
/// another line, is right behind it.
fn whole(line: &[u8]) -> Option<&str> {
    const START: &[u8] = b"{\"timestamp\":\"";
    let at = line.windows(START.len()).rposition(|bytes| bytes == START)?;
    let is_part = at > 0 && serde_json::from_slice::<IgnoredAny>(line).is_ok();
    str::from_utf8(line.get(if is_part { 0 } else { at }..)?).ok()
}

/// A node that only watches lets a request go on after recognising it, so another part of Haldir can
/// recognise it again. It is still one request. The first line stays, unless the second did more.
fn is_twin(first: &ThreatEvent, second: &ThreatEvent) -> bool {
    first.layer != second.layer
        && first.path.is_some()
        && first.path == second.path
        && first.actor == second.actor
        && first.ts.abs_diff(second.ts) <= 5
        && second.count == 1
        && second.verdict <= first.verdict
}

/// In the shape of Haldir's timestamps, which sort as text.
fn rfc3339(ms: u64) -> String {
    parse::rfc3339(ms).replace('Z', "000Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_request_seen_twice_is_one_event() {
        let mut tail = Tail::new("a");
        tail.start = Start::Unchanged;
        let line = |ms: u32, more: &str| {
            format!(
                "{{\"timestamp\":\"2026-12-24T13:20:48.{ms:03}Z\",\"client_ip\":\"203.0.113.9\",\"path\":\"/a\",{more}}}"
            )
        };
        let trap = r#""event_kind":"security_audit","decision":"tarpit","reason":"exploit_trap:php_wrapper""#;
        let waf = |mode: &str| format!(r#""event":"waf_detection","waf_kind":"x","waf_mode":"{mode}""#);
        let mut read = |text: String| tail.read(text.as_bytes()).is_some();
        assert!(read(line(10, &waf("detect"))));
        assert!(read(line(11, trap)), "the second did more");
        assert!(!read(line(12, &waf("detect"))));
        assert!(read(line(400, &waf("detect"))), "another request");
    }

    #[test]
    fn a_line_behind_one_without_an_end_is_not_lost() {
        let good = r#"{"timestamp":"2026-12-24T13:20:48.062Z","path":"/{\"timestamp\":\"x"}"#;
        for before in ["", "\0\0", r#"{"timestamp":"2026-12-24T13:2"#, "{\"timestamp\":\"2026-12-24\0\0"] {
            assert_eq!(whole(format!("{before}{good}").as_bytes()), Some(good));
        }
        let nested = r#"{"timestamp":"2026-12-24T13:20:48.062Z","more":{"timestamp":"x"}}"#;
        assert_eq!(whole(nested.as_bytes()), Some(nested));
        let half = [&good.as_bytes()[..60], &[0xc3], good.as_bytes()].concat();
        assert_eq!(whole(&half), Some(good), "cut inside a letter");
        assert_eq!((whole(b""), whole(b"\0\0\0")), (None, None));
    }

    #[test]
    fn times_are_written_as_haldir_does() {
        assert_eq!(rfc3339(1_798_118_448_062), "2026-12-24T13:20:48.062000Z");
        for ms in [0, 951_782_400_000, 1_835_395_200_500, 4_102_444_799_999] {
            assert_eq!(parse::rfc3339_ms(&rfc3339(ms)), Some(ms));
        }
    }
}
