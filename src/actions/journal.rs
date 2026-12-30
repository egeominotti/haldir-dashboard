//! `~/.haldir/dashboard-actions.jsonl`: every action taken from here and how it ended.

use std::collections::VecDeque;
use std::fs;
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use super::{Outcome, Status};
use crate::model::now_ms;

const KEPT: usize = 500;
/// Read back when the dashboard starts.
const TAIL: u64 = 256 << 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub ts: u64,
    pub title: String,
    pub node: String,
    pub status: Status,
    pub text: String,
}

pub struct Journal {
    file: Option<PathBuf>,
    entries: Mutex<VecDeque<Entry>>,
}

impl Journal {
    pub fn open(file: Option<PathBuf>) -> Self {
        let entries = file.as_ref().and_then(|f| read(f).ok()).unwrap_or_default();
        Self { file, entries: Mutex::new(entries) }
    }

    /// Newest first. An action that ended hides the line that says it started.
    pub fn latest(&self) -> Vec<Entry> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let mut out: Vec<Entry> = Vec::new();
        for entry in entries.iter() {
            let same =
                |e: &Entry| e.status == Status::Started && e.node == entry.node && e.title == entry.title;
            if entry.status != Status::Started
                && let Some(at) = out.iter().rposition(same)
            {
                out.remove(at);
            }
            out.push(entry.clone());
        }
        out.reverse();
        out
    }

    /// The value of a decoy is never written.
    /// How an action ended is shown even when it cannot be written, or it would seem to go on.
    pub fn add(&self, title: &str, outcome: &Outcome) -> std::io::Result<()> {
        let entry = Entry {
            ts: now_ms(),
            title: title.into(),
            node: outcome.node.clone(),
            status: outcome.status,
            text: outcome.text.clone(),
        };
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let written = self.file.as_ref().map_or(Ok(()), |path| write(path, &entry));
        if written.is_ok() || entry.status != Status::Started {
            entries.push_back(entry);
        }
        while entries.len() > KEPT {
            entries.pop_front();
        }
        written
    }
}

fn write(path: &Path, entry: &Entry) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut line = serde_json::to_vec(entry)?;
    line.push(b'\n');
    let mut file = fs::OpenOptions::new().read(true).append(true).create(true).mode(0o600).open(path)?;
    // Half a line, from a computer that died while writing, must not take this one with it.
    let mut last = *b"\n";
    if file.seek(SeekFrom::End(-1)).is_ok() {
        file.read_exact(&mut last)?;
    }
    if &last != b"\n" {
        line.insert(0, b'\n');
    }
    file.write_all(&line)?;
    file.sync_data()
}

fn read(path: &PathBuf) -> std::io::Result<VecDeque<Entry>> {
    let mut file = match fs::File::open(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(VecDeque::new()),
        other => other?,
    };
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    // A half line, at either end, is not an entry.
    let mut out: VecDeque<Entry> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    out.drain(..out.len().saturating_sub(KEPT));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk that fills up while an action runs.
    #[test]
    fn an_action_that_ended_is_not_shown_as_running_when_it_cannot_be_written() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("actions.jsonl");
        let journal = Journal::open(Some(file.clone()));
        let add = |status| journal.add("Restart Haldir", &Outcome::new("aurora", status, ""));
        add(Status::Started).unwrap();
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(add(Status::Done).is_err());
        assert!(add(Status::Started).is_err(), "then it does not run, and there is nothing to show");
        let shown: Vec<Status> = journal.latest().iter().map(|entry| entry.status).collect();
        assert_eq!(shown, [Status::Done]);
    }
}
