//! Runs the real script in every shell found here, against a log written and rotated like Haldir's.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use haldir_dashboard::model::now_ms;
use haldir_dashboard::source::follow::{BUDGET, Step, Tail};
use tempfile::TempDir;

const SHELLS: [&[&str]; 4] = [&["/bin/sh"], &["dash"], &["bash", "--posix"], &["busybox", "sh"]];

/// Rotates before a line that would not fit, exactly as Haldir's writer does.
struct Log {
    path: PathBuf,
    max: u64,
    backups: usize,
    next: u64,
}

impl Log {
    fn new(dir: &Path, max: u64, backups: usize) -> Self {
        Self { path: dir.join("it's audit.jsonl"), max, backups, next: 0 }
    }

    fn backup(&self, n: usize) -> PathBuf {
        PathBuf::from(format!("{}.{n}", self.path.display()))
    }

    /// Each line is one event whose offense count is its position in the log.
    fn line(&mut self, age_ms: u64) -> String {
        self.next += 1;
        let ts = haldir_time(now_ms() - age_ms, self.next);
        format!(
            "{{\"timestamp\":\"{ts}\",\"event\":\"waf_detection\",\"client_ip\":\"203.0.113.9\",\"offense_count\":{}}}\n",
            self.next
        )
    }

    fn append(&mut self, lines: usize, age_ms: u64) {
        for _ in 0..lines {
            let line = self.line(age_ms);
            let len = fs::metadata(&self.path).map_or(0, |m| m.len());
            if len > 0 && len + line.len() as u64 > self.max {
                self.rotate();
            }
            self.raw(line.as_bytes());
        }
    }

    fn rotate(&self) {
        if self.backups == 0 {
            return File::options().write(true).open(&self.path).unwrap().set_len(0).unwrap();
        }
        for n in (1..self.backups).rev() {
            let _ = fs::rename(self.backup(n), self.backup(n + 1));
        }
        fs::rename(&self.path, self.backup(1)).unwrap();
        File::create(&self.path).unwrap();
    }

    fn raw(&self, bytes: &[u8]) {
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

struct Session {
    child: Child,
    stdin: ChildStdin,
    bytes: Receiver<Vec<u8>>,
}

impl Session {
    fn open(shell: &[&str], tail: &mut Tail, log: &Log, budget: u64) -> Self {
        let mut command = Command::new(shell[0]);
        command.args(&shell[1..]).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(tail.begin(log.path.to_str().unwrap(), budget).as_bytes()).unwrap();
        let mut stdout = child.stdout.take().unwrap();
        let (send, bytes) = channel();
        std::thread::spawn(move || {
            // An odd, small size cuts lines and marks anywhere.
            let mut buffer = [0; 97];
            while let Ok(n @ 1..) = stdout.read(&mut buffer) {
                if send.send(buffer[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self { child, stdin, bytes }
    }

    fn poke(&mut self) {
        self.stdin.write_all(b"\n").unwrap();
    }

    /// Everything printed until it stays quiet.
    fn read(&mut self, tail: &mut Tail) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut wait = Duration::from_secs(5);
        while let Ok(bytes) = self.bytes.recv_timeout(wait) {
            steps.extend(tail.feed(&bytes));
            wait = Duration::from_millis(150);
        }
        steps
    }

    fn step(&mut self, tail: &mut Tail) -> Vec<Step> {
        self.poke();
        self.read(tail)
    }

    fn close(mut self) {
        drop(self.stdin);
        assert!(self.child.wait().unwrap().success(), "the script ends with its input");
    }
}

fn numbers(steps: &[Step]) -> Vec<u32> {
    let events = steps.iter().flat_map(|s| match s {
        Step::CaughtUp { events, .. } | Step::Live(events) => events,
    });
    events.map(|e| e.offense.unwrap()).collect()
}

fn from(steps: &[Step]) -> Option<u64> {
    let mut found = steps.iter().filter_map(|s| match s {
        Step::CaughtUp { from, .. } => Some(*from),
        Step::Live(_) => None,
    });
    let first = found.next().unwrap_or_else(|| panic!("never caught up"));
    assert_eq!(found.next(), None, "caught up once");
    first
}

fn is_live(steps: &[Step]) -> bool {
    steps.iter().all(|s| matches!(s, Step::Live(_)))
}

fn everywhere(test: impl Fn(&[&str], &Path)) {
    for shell in SHELLS {
        if Command::new(shell[0]).args(&shell[1..]).args(["-c", ":"]).status().is_ok_and(|s| s.success()) {
            println!("shell: {shell:?}");
            test(shell, TempDir::new().unwrap().path());
        }
    }
}

fn range(from: u32, to: u32) -> Vec<u32> {
    (from..=to).collect()
}

#[test]
fn rotation_and_half_lines_lose_nothing_and_repeat_nothing() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 1000, 5);
        log.append(3, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        let steps = session.read(&mut tail);
        assert_eq!(numbers(&steps), [1, 2, 3]);
        assert!(from(&steps).unwrap().abs_diff(now_ms() - 60_000) < 5_000, "starts where the log starts");

        let line = log.line(0);
        let (head, end) = line.split_at(line.len() / 2);
        log.raw(head.as_bytes());
        assert_eq!(session.step(&mut tail), [], "half a line is not an event");
        assert_eq!(session.step(&mut tail), []);
        log.raw(end.as_bytes());
        let steps = session.step(&mut tail);
        assert_eq!(numbers(&steps), [4]);
        assert!(is_live(&steps));

        // Several rotations between two looks.
        log.append(20, 0);
        let steps = session.step(&mut tail);
        assert_eq!(numbers(&steps), range(5, 24));
        assert!(is_live(&steps));
        log.append(1, 0);
        assert_eq!(numbers(&session.step(&mut tail)), [25]);
        session.close();
    });
}

#[test]
fn a_new_connection_continues_where_the_last_one_stopped() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 1000, 5);
        log.append(9, 0);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), range(1, 9));
        // Cut while half a line was sent.
        let line = log.line(0);
        log.raw(&line.as_bytes()[..30]);
        assert_eq!(session.step(&mut tail), []);
        session.close();
        log.raw(&line.as_bytes()[30..]);

        let mut reopen = |log: &Log, want: Vec<u32>| {
            let mut session = Session::open(shell, &mut tail, log, BUDGET);
            let steps = session.read(&mut tail);
            assert_eq!(numbers(&steps), want);
            assert_eq!(from(&steps), None, "nothing is missing");
            session.close();
        };
        reopen(&log, vec![10]);
        reopen(&log, vec![]);
        log.append(17, 0);
        reopen(&log, range(11, 27));
        log.append(1, 0);
        reopen(&log, vec![28]);
    });
}

#[test]
fn a_gap_that_cannot_be_filled_is_not_claimed() {
    everywhere(|shell, dir| {
        for backups in [0, 1] {
            let sub = dir.join(backups.to_string());
            fs::create_dir(&sub).unwrap();
            let mut log = Log::new(&sub, 1000, backups);
            log.append(5, 3_600_000);
            let mut tail = Tail::new("n");
            let mut session = Session::open(shell, &mut tail, &log, BUDGET);
            assert_eq!(numbers(&session.read(&mut tail)), range(1, 5));
            // While following, and then while disconnected.
            log.append(40, 1_800_000);
            let steps = session.step(&mut tail);
            let got = numbers(&steps);
            assert!(got.is_sorted_by(|a, b| a < b) && got.last() == Some(&45), "{got:?}");
            assert!(got.len() < 40, "{got:?}");
            assert!(from(&steps).unwrap().abs_diff(now_ms() - 1_800_000) < 5_000);
            session.close();
            log.append(40, 60_000);
            let mut session = Session::open(shell, &mut tail, &log, BUDGET);
            let steps = session.read(&mut tail);
            let got = numbers(&steps);
            assert!(got[0] > 46 && got.last() == Some(&85), "{got:?}");
            assert!(from(&steps).unwrap().abs_diff(now_ms() - 60_000) < 5_000);
            session.close();
        }
    });
}

#[test]
fn history_is_one_day_and_bounded() {
    everywhere(|shell, dir| {
        // Two rotated files older than a day, a border inside a large file, then a recent one.
        let mut log = Log::new(dir, u64::MAX, 9);
        let hour = 3_600_000;
        log.append(5, 50 * hour);
        log.rotate();
        let filler = |log: &mut Log, age| {
            let line = log.line(age).replace("}\n", &format!(",\"x\":\"{}\"}}\n", "y".repeat(60_000)));
            log.raw(line.as_bytes());
        };
        (0..12).for_each(|_| filler(&mut log, 30 * hour));
        (0..12).for_each(|_| filler(&mut log, 20 * hour));
        log.rotate();
        log.append(5, hour);

        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        let steps = session.read(&mut tail);
        assert_eq!(numbers(&steps), range(18, 34));
        assert!(from(&steps).unwrap().abs_diff(now_ms() - 24 * hour) < 10_000, "covers the whole day");
        session.close();

        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, 200_000);
        let steps = session.read(&mut tail);
        assert_eq!(numbers(&steps), range(27, 34), "only what fits");
        assert!(from(&steps).unwrap().abs_diff(now_ms() - 20 * hour) < 10_000, "and says so");
        session.close();
    });
}

#[test]
fn a_log_that_does_not_exist_yet_is_followed_once_it_does() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 1000, 5);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        let steps = session.read(&mut tail);
        assert!(numbers(&steps).is_empty());
        assert!(from(&steps).unwrap().abs_diff(now_ms()) < 10_000);
        log.append(2, 0);
        let steps = session.step(&mut tail);
        assert_eq!(numbers(&steps), [1, 2]);
        assert!(is_live(&steps));
        session.close();
    });
}

#[test]
fn a_connection_lost_while_catching_up_delivers_later() {
    let dir = TempDir::new().unwrap();
    let mut log = Log::new(dir.path(), u64::MAX, 5);
    log.append(30, 60_000);
    let mut tail = Tail::new("n");
    let mut session = Session::open(&["/bin/sh"], &mut tail, &log, BUDGET);
    let first = session.bytes.recv().unwrap();
    assert_eq!(tail.feed(&first), []);
    let _ = session.child.kill();
    let mut session = Session::open(&["/bin/sh"], &mut tail, &log, BUDGET);
    let steps = session.read(&mut tail);
    assert_eq!(numbers(&steps), range(1, 30));
    assert!(from(&steps).is_some());
    session.close();
}
