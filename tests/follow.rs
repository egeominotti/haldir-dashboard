//! Runs the real script in every shell found here, against a log written and rotated like Haldir's.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use haldir_dashboard::model::now_ms;
use haldir_dashboard::source::follow::{BUDGET, Step, Tail};
use tempfile::TempDir;

#[path = "support/log.rs"]
mod log;

use log::Log;

/// Between two files the script runs other programs, which on a busy computer takes a while.
const QUIET: Duration = Duration::from_secs(1);

const SHELLS: [&[&str]; 4] = [&["/bin/sh"], &["dash"], &["bash", "--posix"], &["busybox", "sh"]];

struct Session {
    shell: Vec<String>,
    path: PathBuf,
    budget: u64,
    child: Child,
    stdin: ChildStdin,
    bytes: Receiver<Vec<u8>>,
}

impl Session {
    fn open(shell: &[&str], tail: &mut Tail, log: &Log, budget: u64) -> Self {
        let shell = shell.iter().map(|word| (*word).to_owned()).collect();
        Self::start(shell, tail, log.path.clone(), budget)
    }

    fn start(shell: Vec<String>, tail: &mut Tail, path: PathBuf, budget: u64) -> Self {
        let mut command = Command::new(&shell[0]);
        command.args(&shell[1..]).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(tail.begin(path.to_str().unwrap(), budget).as_bytes()).unwrap();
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
        Self { shell, path, budget, child, stdin, bytes }
    }

    fn poke(&mut self) {
        self.stdin.write_all(b"\n").unwrap();
    }

    /// Everything printed until it stays quiet.
    fn read(&mut self, tail: &mut Tail) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut wait = Duration::from_secs(5);
        while let Ok(bytes) = self.bytes.recv_timeout(wait) {
            wait = QUIET;
            for step in tail.feed(&bytes) {
                if step == Step::Again {
                    assert!(self.child.wait().unwrap().success());
                    *self = Self::start(self.shell.clone(), tail, self.path.clone(), self.budget);
                    wait = Duration::from_secs(5);
                    break;
                }
                steps.push(step);
            }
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
        Step::CaughtUp { events, .. } | Step::Live(events) => events.as_slice(),
        Step::Unreadable | Step::Again => &[],
    });
    events.map(|e| e.offense.unwrap()).collect()
}

fn from(steps: &[Step]) -> Option<u64> {
    let mut found = steps.iter().filter_map(|s| match s {
        Step::CaughtUp { from, .. } => Some(*from),
        Step::Live(_) | Step::Unreadable | Step::Again => None,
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

fn empty(log: &Log) {
    File::options().write(true).open(&log.path).unwrap().set_len(0).unwrap();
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
        assert!(from(&steps) == Some(u64::MAX));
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

#[test]
fn a_log_whose_first_line_was_cut_is_read_all_the_same() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 100_000, 5);
        log.append(5, 60_000);
        // What a full disk or a careless hand leaves behind.
        let text = fs::read_to_string(&log.path).unwrap();
        fs::write(&log.path, text.get(30..).unwrap()).unwrap();
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), range(2, 5));
        log.append(2, 0);
        assert_eq!(numbers(&session.step(&mut tail)), [6, 7]);
        session.close();
        log.append(1, 0);
        // A new connection finds its place again.
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), [8]);
        session.close();
    });
}

#[test]
fn an_empty_or_damaged_start_does_not_hide_the_log() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 100_000, 5);
        log.append(3, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), range(1, 3));
        for damage in ["\n", "{\"timest", "{\"timest\nnoise\n"] {
            // Emptied in place, while it is being read.
            fs::write(&log.path, damage).unwrap();
            assert_eq!(numbers(&session.step(&mut tail)), [0; 0]);
            log.append(2, 0);
            log.append(1, 0);
            let steps = session.step(&mut tail);
            let last = *numbers(&steps).last().unwrap();
            log.append(1, 0);
            assert_eq!(numbers(&session.step(&mut tail)), [last + 1], "after {damage:?}");
        }
        session.close();
    });
}

#[test]
fn a_new_log_without_a_line_yet_is_already_up_to_date() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 100_000, 5);
        log.append(3, 60_000);
        log.rotate();
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        let steps = session.read(&mut tail);
        assert!(from(&steps).is_some(), "nothing more to wait for");
        assert_eq!(numbers(&steps), range(1, 3));
        log.append(1, 0);
        assert_eq!(numbers(&session.step(&mut tail)), [4]);
        session.close();
    });
}

#[test]
fn a_log_that_lost_its_end_is_read_again() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 100_000, 5);
        log.append(10, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), range(1, 10));
        session.close();
        // The power went out before the last lines reached the disk.
        let text = fs::read_to_string(&log.path).unwrap();
        let kept: String = text.split_inclusive('\n').take(4).collect();
        fs::write(&log.path, kept).unwrap();
        log.append(2, 0);
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        let steps = session.read(&mut tail);
        assert_eq!(numbers(&steps), [1, 2, 3, 4, 11, 12]);
        assert!(from(&steps).is_some(), "what was known before is not claimed any more");
        session.close();
    });
}

#[test]
fn a_log_that_may_not_be_read_says_so_and_goes_on_later() {
    use std::os::unix::fs::PermissionsExt;
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, 100_000, 5);
        log.append(2, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), [1, 2]);
        session.close();
        log.append(2, 0);
        let allow = |mode| fs::set_permissions(&log.path, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o000);
        if File::open(&log.path).is_ok() {
            return; // root reads everything
        }
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(session.read(&mut tail), [Step::Unreadable]);
        assert_eq!(session.step(&mut tail), []);
        allow(0o600);
        let steps = session.step(&mut tail);
        assert_eq!((numbers(&steps), from(&steps)), (vec![3, 4], None));
        session.close();
    });
}

/// The way back is not where the reading stopped: more than one log may have come and gone.
#[test]
fn what_was_written_while_nobody_could_read_is_not_claimed() {
    use std::os::unix::fs::PermissionsExt;
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, u64::MAX, 5);
        log.append(2, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), [1, 2]);
        let one = format!("{}.1", log.path.display());
        let compress = |name: &str| fs::rename(&one, dir.join(name)).unwrap();
        log.rotate();
        compress("a.gz");
        log.append(3, 30_000);
        fs::set_permissions(&log.path, fs::Permissions::from_mode(0o000)).unwrap();
        if File::open(&log.path).is_ok() {
            return; // root reads everything
        }
        assert_eq!(session.step(&mut tail), [Step::Unreadable]);
        log.rotate();
        compress("b.gz");
        log.append(1, 0);
        let steps = session.step(&mut tail);
        assert_eq!(numbers(&steps), [6]);
        assert!(from(&steps).is_some(), "3 to 5 are missing");
        session.close();
    });
}

/// As `logrotate` does with `copytruncate`.
#[test]
fn a_log_that_is_copied_and_emptied_loses_nothing() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, u64::MAX, 5);
        log.append(3, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), [1, 2, 3]);
        for round in 0..2 {
            // Written after the last look.
            log.append(2, 0);
            fs::copy(&log.path, format!("{}.1", log.path.display())).unwrap();
            empty(&log);
            // At once, and not when the next one comes.
            let steps = session.step(&mut tail);
            let first = 4 + 3 * round;
            assert_eq!((numbers(&steps), from(&steps)), (vec![first, first + 1], None));
            assert_eq!(session.step(&mut tail), []);
            log.append(1, 0);
            let steps = session.step(&mut tail);
            assert_eq!(numbers(&steps), [first + 2]);
            assert!(is_live(&steps), "{steps:?}");
        }
        log.append(1, 0);
        assert_eq!(numbers(&session.step(&mut tail)), [10]);
        // Without a copy nobody knows if anything is missing.
        fs::remove_file(format!("{}.1", log.path.display())).unwrap();
        empty(&log);
        assert_eq!(from(&session.step(&mut tail)), Some(u64::MAX));
        assert_eq!(session.step(&mut tail), []);
        log.append(1, 0);
        assert_eq!(numbers(&session.step(&mut tail)), [11]);
        session.close();
    });
}

#[test]
fn a_rotated_log_that_is_compressed_at_once_was_read_all_the_same() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, u64::MAX, 5);
        log.append(2, 60_000);
        log.rotate();
        log.append(2, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), range(1, 4));
        log.append(1, 0);
        log.rotate();
        let one = format!("{}.1", log.path.display());
        fs::rename(&one, format!("{one}.gz")).unwrap();
        fs::rename(format!("{}.2", log.path.display()), &one).unwrap();
        log.append(1, 0);
        let steps = session.step(&mut tail);
        assert_eq!(numbers(&steps), [5, 6]);
        assert!(is_live(&steps), "nothing is missing: {steps:?}");
        session.close();
    });
}

#[test]
fn zeros_left_by_a_power_cut_do_not_stop_the_reading() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, u64::MAX, 5);
        log.append(3, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), [1, 2, 3]);
        session.close();
        log.raw(&[0; 2000]);
        log.append(2, 0);
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        let steps = session.read(&mut tail);
        assert_eq!((numbers(&steps), from(&steps)), (vec![4, 5], None));
        session.close();
        // Where it stopped is known to the byte.
        log.append(1, 0);
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        let steps = session.read(&mut tail);
        assert_eq!((numbers(&steps), from(&steps)), (vec![6], None));
        session.close();
    });
}

#[test]
fn a_new_log_that_may_not_be_read_is_noticed() {
    use std::os::unix::fs::PermissionsExt;
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, u64::MAX, 5);
        log.append(2, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), [1, 2]);
        log.append(1, 0);
        log.rotate();
        log.append(1, 0);
        let allow = |mode| fs::set_permissions(&log.path, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o000);
        if File::open(&log.path).is_ok() {
            return; // root reads everything
        }
        let steps = session.step(&mut tail);
        assert_eq!((numbers(&steps), steps.last()), (vec![3], Some(&Step::Unreadable)));
        allow(0o600);
        let steps = session.step(&mut tail);
        assert_eq!((numbers(&steps), from(&steps)), (vec![4], None));
        session.close();
    });
}

/// A power cut right after a rotation leaves the first line without its end, and the next one is
/// behind it.
#[test]
fn a_first_line_cut_inside_its_time_does_not_hide_the_log() {
    everywhere(|shell, dir| {
        for cut in ["{\"timestamp\":\"2026-12-24T13:2", "{\"timestamp\":\"2026-12-24T13:20:48.062139Z"] {
            let dir = dir.join(cut.len().to_string());
            fs::create_dir(&dir).unwrap();
            let mut log = Log::new(&dir, 100_000, 5);
            log.raw(cut.as_bytes());
            log.append(3, 60_000);
            let mut tail = Tail::new("n");
            let mut session = Session::open(shell, &mut tail, &log, BUDGET);
            let steps = session.read(&mut tail);
            assert_eq!(numbers(&steps), [1, 2, 3]);
            assert!(from(&steps).is_some());
            log.append(1, 0);
            assert_eq!(numbers(&session.step(&mut tail)), [4]);
            session.close();
            log.append(1, 0);
            let mut session = Session::open(shell, &mut tail, &log, BUDGET);
            let steps = session.read(&mut tail);
            assert_eq!((numbers(&steps), from(&steps)), (vec![5], None));
            session.close();
        }
    });
}

/// The space of a log that was compressed and removed is free only once nobody has it open.
#[test]
fn an_old_log_is_not_kept_open() {
    everywhere(|shell, dir| {
        let mut log = Log::new(dir, u64::MAX, 5);
        log.append(2, 60_000);
        log.rotate();
        log.append(2, 60_000);
        let mut tail = Tail::new("n");
        let mut session = Session::open(shell, &mut tail, &log, BUDGET);
        assert_eq!(numbers(&session.read(&mut tail)), range(1, 4));
        let open = |session: &Session| {
            let pid = session.child.id().to_string();
            let mut list = Command::new("lsof");
            list.args(["-n", "-P", "-p", &pid]);
            if Path::new("/proc/self/fd").exists() {
                list = Command::new("ls");
                list.args(["-l", &format!("/proc/{pid}/fd")]);
            }
            let text = String::from_utf8(list.output().unwrap().stdout).unwrap();
            let mut files: Vec<_> =
                text.lines().filter_map(|l| l.split("audit.jsonl").nth(1)).map(str::to_owned).collect();
            files.dedup();
            files
        };
        assert_eq!(open(&session), [""], "the log and nothing else");
        log.append(1, 0);
        log.rotate();
        log.append(1, 0);
        assert_eq!(numbers(&session.step(&mut tail)), [5, 6]);
        assert_eq!(open(&session), [""], "after a rotation");
        session.close();
    });
}
