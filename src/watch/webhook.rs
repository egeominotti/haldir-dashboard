//! Sends messages to a webhook with the system's `curl`. Whoever knows the address can write
//! there, so it is treated as a password: it never appears in a log, an error or a list of
//! processes.

use std::fmt;
use std::process::Stdio;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::outbox::Message;
use crate::parse::clean;

const LIMIT: Duration = Duration::from_secs(25);

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct Webhook(String);

impl fmt::Debug for Webhook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Webhook(hidden)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Slack,
    Discord,
    /// Anything else gets a JSON object.
    Other,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Sent,
    /// Worth trying again.
    Later(String),
    /// It got the whole message and never answered, so it may have it.
    Unanswered(String),
    /// This message will never be accepted.
    Refused(String),
}

const LOCAL: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

impl Webhook {
    /// Why the address cannot be used, without repeating it.
    pub fn check(&self) -> Result<(), String> {
        let wrong = |why: &str| Err(format!("The `webhook` address {why}."));
        let plain = |b: u8| b.is_ascii_graphic() && !b"\"\\<>`{}|^".contains(&b);
        if self.0.len() > 2048 || !self.0.bytes().all(plain) {
            return wrong("has characters that do not belong in one");
        }
        let Some((scheme, _)) = self.0.split_once("://") else {
            return wrong("must start with https://");
        };
        if self.authority().is_empty() {
            return wrong("has no host");
        }
        // Without encryption only a program on this computer may receive it.
        match scheme {
            "https" => Ok(()),
            "http" if !self.authority().contains('@') && LOCAL.contains(&self.host()) => Ok(()),
            _ => wrong("must start with https://"),
        }
    }

    fn authority(&self) -> &str {
        let rest = self.0.split_once("://").map_or("", |(_, rest)| rest);
        rest.split(['/', '?', '#']).next().unwrap_or_default()
    }

    /// Lower case is what services use; anything else is simply not recognised.
    fn host(&self) -> &str {
        let host = self.authority().rsplit('@').next().unwrap_or_default();
        let end = host.find(']').map_or_else(|| host.find(':'), |at| Some(at + 1));
        host.get(..end.unwrap_or(host.len())).unwrap_or_default()
    }

    pub fn service(&self) -> Service {
        let path = self.0.split_once("://").and_then(|(_, r)| r.split_once('/')).map_or("", |(_, p)| p);
        let host = self.host();
        let discord = ["discord.com", "discordapp.com"]
            .iter()
            .any(|d| host == *d || host.strip_suffix(d).is_some_and(|sub| sub.ends_with('.')));
        match host {
            "hooks.slack.com" | "hooks.slack-gov.com" => Service::Slack,
            _ if discord && path.starts_with("api/") => Service::Discord,
            _ => Service::Other,
        }
    }

    pub async fn send(&self, message: &Message, now: u64) -> Outcome {
        let body = body(self.service(), message, now).to_string();
        // Options in a file cannot be mistaken for others: each value is quoted.
        let options = format!(
            "url = {}\ndata-raw = {}\nheader = \"content-type: application/json\"\n",
            quoted(&self.0),
            quoted(&body)
        );
        let work = async {
            let mut child = Command::new("curl")
                // Not the user's own options, which could follow redirects or print the address.
                .args(["-q", "-K", "-"])
                .args(["--silent", "--show-error", "--globoff", "--proto", "=http,https"])
                .args([
                    "--connect-timeout",
                    "10",
                    "--max-time",
                    "20",
                    "--write-out",
                    "\n%{http_code} %{size_upload}",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                // Ctrl+C is for all programs of a terminal. This one may have to finish first.
                .process_group(0)
                .kill_on_drop(true)
                .spawn()
                .map_err(|err| format!("`curl` cannot start: {err}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(options.as_bytes()).await;
            }
            let (mut said, mut wrong) = (Vec::new(), Vec::new());
            let (out, err) = (child.stdout.take(), child.stderr.take());
            let read = async {
                if let Some(out) = out {
                    let _ = out.take(1 << 20).read_to_end(&mut said).await;
                }
            };
            let complain = async {
                if let Some(err) = err {
                    let _ = err.take(1 << 16).read_to_end(&mut wrong).await;
                }
            };
            tokio::join!(read, complain);
            Ok::<_, String>((text(&said), text(&wrong)))
        };
        let (said, wrong) = match tokio::time::timeout(LIMIT, work).await {
            Ok(Ok(both)) => both,
            Ok(Err(why)) => return Outcome::Later(why),
            Err(_) => return Outcome::Later("it took too long".into()),
        };
        let (answer, numbers) = said.rsplit_once('\n').unwrap_or(("", ""));
        let (code, sent) = numbers.split_once(' ').unwrap_or((numbers, ""));
        match self.outcome(code.parse().unwrap_or(0), answer, &wrong) {
            Outcome::Later(why) if wrong.contains("timed out") && sent.parse() == Ok(body.len()) => {
                Outcome::Unanswered(why)
            }
            other => other,
        }
    }

    fn outcome(&self, code: u16, answer: &str, wrong: &str) -> Outcome {
        // `curl: (6) Could not resolve host: hooks.example`
        let wrong = wrong.trim().split_once(") ").map_or(wrong.trim(), |(_, why)| why);
        let answer = answer.trim();
        let said = if answer.is_empty() { String::new() } else { format!(": {answer}") };
        match code {
            0 => Outcome::Later(self.hide(if wrong.is_empty() { "there was no answer" } else { wrong })),
            200..=299 => Outcome::Sent,
            300..=399 => Outcome::Later(format!(
                "it answered {code}, a redirect, which is not followed. Use the final address"
            )),
            400 | 405..=407 | 409 | 411..=428 | 430..=499 => {
                Outcome::Refused(self.hide(&format!("it answered {code}{said}")))
            }
            _ => Outcome::Later(self.hide(&format!("it answered {code}{said}"))),
        }
    }

    /// An answer could repeat the address or a part of it.
    fn hide(&self, text: &str) -> String {
        let mut out = text.replace(&self.0, "(address)");
        let secret = self.0.split_once("://").and_then(|(_, r)| r.split_once('/')).map_or("", |(_, p)| p);
        for part in secret.split(['/', '?', '&', '=']).filter(|p| p.len() >= 6) {
            out = out.replace(part, "(hidden)");
        }
        if let Some((user, _)) = self.authority().rsplit_once('@') {
            out = out.replace(user, "(hidden)");
        }
        // The name of a well known service says nothing. Another one can be somebody's own server.
        if self.service() == Service::Other && !LOCAL.contains(&self.host()) {
            out = out.replace(self.host(), "(its host)");
        }
        clean(&out, 200)
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A value in curl's configuration format.
fn quoted(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Names and errors come from servers: here they become text that cannot call anyone or format
/// anything.
pub fn body(service: Service, message: &Message, now: u64) -> Value {
    let text = message.text(now);
    match service {
        Service::Slack => {
            let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            json!({ "text": text, "mrkdwn": false, "link_names": false, "unfurl_links": false })
        }
        Service::Discord => {
            let mut safe = String::with_capacity(text.len());
            for c in text.chars() {
                if "\\*_~`|>#[]<@:".contains(c) {
                    safe.push('\\');
                }
                safe.push(c);
            }
            // 4 hides previews of links.
            json!({ "content": safe, "allowed_mentions": { "parse": [] }, "flags": 4 })
        }
        Service::Other => json!({
            "source": "haldir-dashboard", "kind": message.kind, "node": message.node,
            "text": text, "at_ms": message.at,
        }),
    }
}
