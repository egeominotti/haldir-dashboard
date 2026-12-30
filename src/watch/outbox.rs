//! Messages waiting for the webhook, and what was already said, kept in a file so that a restart
//! neither loses nor repeats anything.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::alert::{Alert, spell};
use super::decide::Decider;
use super::versions::Known;
use super::webhook::{Outcome, Webhook};
use crate::config;

/// More than this waiting means nobody is reading. The oldest go first.
const MAX: usize = 100;
/// Until then a message is news. After that it says how old it is.
const OLD_MS: u64 = 120_000;
const FIRST_PAUSE_MS: u64 = 15_000;
const LAST_PAUSE_MS: u64 = 120_000;
/// About a quarter of an hour. A receiver that takes a message and never says so would get the same
/// one for ever, and none of those behind it.
const MAX_UNANSWERED: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub at: u64,
    pub kind: String,
    pub node: Option<String>,
    text: String,
}

impl Message {
    pub fn new(alert: &Alert, now: u64) -> Self {
        let node = alert.node().map(Into::into);
        Self { at: now, kind: alert.kind().into(), node, text: alert.text(now) }
    }

    pub fn test(now: u64) -> Self {
        let text = "This is a test from Haldir Dashboard. Alerts about your nodes will arrive here.";
        Self { at: now, kind: "test".into(), node: None, text: text.into() }
    }

    fn dropped(count: u64, now: u64) -> Self {
        let (what, were) = if count == 1 { ("message", "was") } else { ("messages", "were") };
        let text = format!(
            "{count} older {what} from Haldir Dashboard did not get through and {were} dropped. Look at the page \
             of the dashboard for what happened."
        );
        Self { at: now, kind: "messages_dropped".into(), node: None, text }
    }

    pub fn text(&self, now: u64) -> String {
        match now.saturating_sub(self.at) {
            age if age >= OLD_MS => format!("{} ago: {}", spell(age), self.text),
            _ => self.text.clone(),
        }
    }
}

/// The last message that did not arrive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failed {
    pub at: u64,
    pub why: String,
    /// The receiver will never take it, so it was dropped.
    pub lost: bool,
}

/// Everything worth keeping between two runs.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    pub decider: Decider,
    pub(super) versions: Known,
    waiting: VecDeque<Message>,
    /// Messages that had to go, which nobody was told yet.
    dropped: u64,
    /// How often the first one was taken without an answer.
    unanswered: u32,
    /// Until one arrives.
    pub failed: Option<Failed>,
    #[serde(skip)]
    file: PathBuf,
    #[serde(skip)]
    saved: String,
    /// Why it was not saved, once said.
    #[serde(skip)]
    unsaved: Option<String>,
    #[serde(skip)]
    next_try: u64,
    #[serde(skip)]
    pause: u64,
}

impl Memory {
    /// A file that cannot be read costs a repeated message, not the watch.
    pub fn load(file: &Path) -> Self {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let memory: Self = serde_json::from_str(&text).unwrap_or_default();
        Self { file: file.to_path_buf(), saved: text, ..memory }
    }

    /// Writes the file when something changed. Returns why that did not work, once for each reason:
    /// it is tried again every few seconds.
    pub fn save(&mut self) -> Option<String> {
        let why = self.write().err();
        let news = why.clone().filter(|_| why != self.unsaved);
        self.unsaved = why;
        news
    }

    fn write(&mut self) -> Result<(), String> {
        let text = serde_json::to_string(self).map_err(|err| err.to_string())?;
        if text != self.saved {
            config::replace(&self.file, &text)
                .map_err(|err| format!("cannot save {}: {err}", self.file.display()))?;
            self.saved = text;
        }
        Ok(())
    }

    pub fn push(&mut self, message: Message) {
        self.waiting.push_back(message);
        while self.waiting.len() > MAX {
            self.waiting.pop_front();
            if self.dropped == 0 {
                self.unanswered = 0;
            }
            self.dropped += 1;
        }
    }

    /// The next message, and whether it is about those that were dropped.
    fn next(&self, now: u64) -> Option<(Message, bool)> {
        match self.dropped {
            0 => Some((self.waiting.front()?.clone(), false)),
            count => Some((Message::dropped(count, now), true)),
        }
    }

    fn is_done(&mut self, about_dropped: bool) {
        self.unanswered = 0;
        if about_dropped {
            self.dropped = 0;
        } else {
            self.waiting.pop_front();
        }
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Without a webhook there is nobody to wait for.
    pub fn forget(&mut self) {
        self.waiting.clear();
        (self.dropped, self.unanswered, self.failed) = (0, 0, None);
    }

    pub fn try_now(&mut self) {
        (self.next_try, self.pause) = (0, 0);
    }

    /// Sends the oldest message, if it is time to. Returns a line for the terminal.
    pub async fn deliver(&mut self, webhook: &Webhook, now: u64) -> Option<String> {
        // A clock set back must not stop deliveries.
        if now < self.next_try && self.next_try - now <= LAST_PAUSE_MS {
            return None;
        }
        let (message, about_dropped) = self.next(now)?;
        let outcome = webhook.send(&message, now).await;
        self.settle(outcome, about_dropped, now)
    }

    fn settle(&mut self, outcome: Outcome, about_dropped: bool, now: u64) -> Option<String> {
        if let Outcome::Unanswered(why) = &outcome {
            self.unanswered += 1;
            if self.unanswered >= MAX_UNANSWERED {
                self.is_done(about_dropped);
                let why = format!("it got a message {MAX_UNANSWERED} times and never answered: {why}");
                let said = format!("The webhook goes on with the next message: {why}.");
                self.failed = Some(Failed { at: now, why, lost: true });
                return Some(said);
            }
        }
        match outcome {
            Outcome::Later(why) | Outcome::Unanswered(why) => {
                let first = self.pause == 0;
                self.pause = (self.pause * 2).clamp(FIRST_PAUSE_MS, LAST_PAUSE_MS);
                self.next_try = now + self.pause;
                let said = first.then(|| format!("The webhook did not take a message, so it waits: {why}."));
                let at = self.failed.as_ref().map_or(now, |f| f.at);
                self.failed = Some(Failed { at, why, lost: false });
                said
            }
            Outcome::Sent => {
                let waited = self.pause > 0;
                self.failed = None;
                self.is_done(about_dropped);
                self.try_now();
                waited.then(|| "The webhook works again.".to_owned())
            }
            Outcome::Refused(why) => {
                self.is_done(about_dropped);
                let said = format!("The webhook refused a message: {why}.");
                self.failed = Some(Failed { at: now, why, lost: true });
                Some(said)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_that_never_answers_does_not_hold_back_the_others() {
        let mut memory = Memory::default();
        memory.push(Message::test(1));
        memory.push(Message::test(2));
        for _ in 1..MAX_UNANSWERED {
            memory.settle(Outcome::Unanswered("timed out".into()), false, 10);
            // A failure of another kind says nothing about whether it has the message.
            memory.settle(Outcome::Later("no network".into()), false, 10);
            assert_eq!(memory.waiting(), 2);
        }
        assert!(memory.settle(Outcome::Unanswered("timed out".into()), false, 10).is_some());
        assert_eq!((memory.waiting(), memory.unanswered), (1, 0));
        assert!(memory.failed.as_ref().is_some_and(|f| f.lost));
        assert_eq!(memory.waiting.front().map(|m| m.at), Some(2));
    }

    /// The count is about one message. What takes its place starts from nothing.
    #[test]
    fn a_new_message_does_not_inherit_the_tries_of_another() {
        for replaced in
            [Memory::forget, |memory: &mut Memory| (0..MAX).for_each(|_| memory.push(Message::test(2)))]
        {
            let mut memory = Memory::default();
            memory.push(Message::test(1));
            for _ in 1..MAX_UNANSWERED {
                memory.settle(Outcome::Unanswered("timed out".into()), false, 10);
            }
            replaced(&mut memory);
            memory.push(Message::test(3));
            let before = memory.waiting();
            memory.settle(Outcome::Unanswered("timed out".into()), false, 10);
            assert_eq!(memory.waiting(), before);
        }
    }
}
