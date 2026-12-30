//! The keys of the mesh, in `~/.haldir/mesh` on this computer. The certificate authority never
//! leaves it. Certificates are made by the `haldir` program installed here.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, File, TryLockError};
use std::io::ErrorKind;
use std::net::IpAddr;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::config::{self, Host};
use crate::parse::clean;
use crate::session::random_hex;

const LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub node: Host,
    /// Where the other members reach it.
    pub address: IpAddr,
}

/// What one node needs to be part of the mesh. It holds secrets, so it cannot be printed.
pub struct Papers {
    pub authority: String,
    pub certificate: String,
    pub key: String,
    pub shared: String,
}

pub struct Keys {
    home: PathBuf,
}

/// What was handed out, in `members.json`.
#[derive(Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Ledger {
    /// Who has a certificate, and for which address it was made.
    issued: BTreeMap<String, IpAddr>,
    /// Serial numbers of the certificates of nodes that left.
    retired: Vec<String>,
    /// Those a node had before its present one. It may still use them, until it leaves.
    replaced: BTreeMap<String, Vec<String>>,
    /// Where a node was before. The others may still look for it there, until it leaves.
    moved: BTreeMap<String, Vec<IpAddr>>,
    /// Where those that left were, for a member that was away at that moment.
    gone: BTreeMap<String, Vec<IpAddr>>,
}

impl Keys {
    pub fn new(home: &Path) -> Self {
        Self { home: home.to_path_buf() }
    }

    fn dir(&self) -> PathBuf {
        self.home.join(".haldir/mesh")
    }

    /// The version of the `haldir` program on this computer, or what to do to have one.
    pub async fn tool(&self) -> Result<String, String> {
        let said = self.haldir(&["--version"]).await?;
        let version = clean(said.trim().trim_start_matches("haldir "), 32);
        if version.starts_with("0.3.") {
            Ok(version)
        } else {
            Err(format!("the haldir program on this computer is {version}, and this needs a 0.3 release"))
        }
    }

    /// The certificate of the authority, when a mesh was already made here.
    pub fn authority(&self) -> Option<String> {
        fs::read_to_string(self.dir().join("peer-ca.crt")).ok()
    }

    /// Fails when there is one that cannot be read. Written again without what it knew, the
    /// certificates of nodes that left would be accepted again.
    fn ledger(&self) -> Result<Ledger, String> {
        let path = self.dir().join("members.json");
        let why = |err: &dyn std::fmt::Display| format!("cannot read {}: {err}", path.display());
        match fs::read_to_string(&path) {
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(Ledger::default()),
            Err(err) => Err(why(&err)),
            Ok(text) => serde_json::from_str(&text).map_err(|err| why(&err)),
        }
    }

    /// Another dashboard of this user may be changing the same files. Held until it is dropped.
    async fn turn(&self) -> Option<File> {
        let dir = File::open(self.dir()).ok()?;
        while matches!(dir.try_lock(), Err(TryLockError::WouldBlock)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Some(dir)
    }

    /// An authority that was cut off while it was made has given nothing to anybody.
    fn is_whole(&self) -> bool {
        let files = ["peer-ca.crt", "peer-ca.key", "haldir-peer.key"];
        files.iter().all(|file| !is_empty(&self.dir().join(file)))
    }

    /// Nothing is deleted: somebody may have made these keys by hand.
    fn set_aside(&self) -> std::io::Result<()> {
        for path in fs::read_dir(self.dir())?.flatten().map(|file| file.path()) {
            if path.extension().is_some_and(|end| end == "crt" || end == "key") {
                fs::rename(&path, format!("{}.unfinished", path.display()))?;
            }
        }
        Ok(())
    }

    fn write(&self, ledger: &Ledger) -> Result<(), String> {
        let (dir, text) = (self.dir(), serde_json::to_string_pretty(ledger).unwrap_or_default());
        config::replace(&dir.join("members.json"), &text)
            .map_err(|err| format!("cannot write in {}: {err}", dir.display()))
    }

    /// The name a certificate was made for. A node that is gone may be known only by its address.
    pub fn name(&self, node: &str, address: &str) -> String {
        let Ledger { issued, gone, .. } = self.ledger().unwrap_or_default();
        if issued.contains_key(node) {
            return node.to_owned();
        }
        let is = |ip: &IpAddr| ip.to_string() == address;
        let now = issued.iter().find(|(_, ip)| is(ip)).map(|(name, _)| name);
        let before = || gone.iter().find(|(_, all)| all.iter().any(is)).map(|(name, _)| name);
        now.or_else(before).map_or(node, String::as_str).to_owned()
    }

    /// Every address this node ever had, but for those where another member is now.
    pub fn addresses(&self, node: &str) -> Vec<IpAddr> {
        let ledger = self.ledger().unwrap_or_default();
        let before = [ledger.moved.get(node), ledger.gone.get(node)];
        let all = before.into_iter().flatten().flatten().chain(ledger.issued.get(node));
        all.filter(|ip| !ledger.issued.iter().any(|(name, at)| name != node && at == *ip)).copied().collect()
    }

    /// Certificates that no member may accept any more.
    pub fn retired(&self) -> Vec<String> {
        self.ledger().unwrap_or_default().retired
    }

    /// Whether this is the certificate that was made for this member at this address.
    pub fn is_current(&self, member: &Member, certificate: &str) -> bool {
        let name = member.node.as_str();
        self.ledger().unwrap_or_default().issued.get(name) == Some(&member.address)
            && self.papers(name).is_ok_and(|papers| papers.certificate.trim() == certificate.trim())
    }

    /// Makes what is missing: the authority the first time, and a certificate for each member that
    /// has none for its address.
    pub async fn make(&self, members: &[Member]) -> Result<(), String> {
        let dir = self.dir();
        let made = DirBuilder::new().recursive(true).mode(0o700).create(&dir);
        made.map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
        let text = dir.to_str().ok_or("the home directory has a name that cannot be used")?;
        let (ca, key) = (format!("{text}/peer-ca.crt"), format!("{text}/peer-ca.key"));
        let _turn = self.turn().await;
        let mut ledger = self.ledger()?;
        // Another authority would cut off every node that has a certificate of this one.
        let is_new = !self.is_whole() && ledger == Ledger::default();
        if let Some(first) = members.first().filter(|_| is_new) {
            self.set_aside().map_err(|err| format!("cannot write in {text}: {err}"))?;
            let node = format!("{}={}", file_name(first.node.as_str()), first.address);
            self.haldir(&["peer", "init-tls", "--out-dir", text, "--node", &node]).await?;
            ledger.issued.insert(first.node.as_str().to_owned(), first.address);
            self.write(&ledger)?;
        }
        for member in members {
            let (name, address) = (member.node.as_str(), member.address.to_string());
            if ledger.issued.get(name) == Some(&member.address) && self.papers(name).is_ok() {
                continue;
            }
            if !self.is_whole() {
                return Err(format!(
                    "a file of the mesh is missing in {text}: peer-ca.crt, peer-ca.key or haldir-peer.key. Put \
                     back a copy, or take every node out and move that directory away to make a new mesh"
                ));
            }
            // Who was away when it left still looks for it where it was.
            let before = ledger
                .gone
                .remove(name)
                .unwrap_or_default()
                .into_iter()
                .chain(ledger.issued.get(name).copied());
            let moved = ledger.moved.entry(name.to_owned()).or_default();
            moved.extend(before);
            moved.retain(|ip| *ip != member.address);
            ledger.moved.retain(|_, all| !all.is_empty());
            if let Some(serial) = self.serial(name).await? {
                ledger.replaced.entry(name.to_owned()).or_default().push(serial);
                // Written first: afterwards nobody could tell the number any more.
                self.write(&ledger)?;
            }
            let file = file_name(name);
            let mine = ["--ca-cert", &ca, "--ca-key", &key, "--name", &file, "--san", &address];
            let args = [&["peer", "issue-cert", "--force", "--out-dir", text], &mine[..]].concat();
            self.haldir(&args).await?;
            ledger.issued.insert(name.to_owned(), member.address);
            self.write(&ledger)?;
        }
        Ok(())
    }

    pub fn papers(&self, node: &str) -> Result<Papers, String> {
        let read = |name: &str| {
            let path = self.dir().join(name);
            let text =
                fs::read_to_string(&path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
            if text.is_empty() { Err(format!("{} is empty", path.display())) } else { Ok(text) }
        };
        let node = file_name(node);
        Ok(Papers {
            authority: read("peer-ca.crt")?,
            certificate: read(&format!("{node}.crt"))?,
            key: read(&format!("{node}.key"))?,
            shared: read("haldir-peer.key")?,
        })
    }

    /// The serial numbers of all certificates a node ever got, to refuse them, along with those of
    /// everybody who left. `None` when no certificate of it is known here.
    pub async fn serials(&self, node: &str) -> Result<Option<Vec<String>>, String> {
        let mut ledger = self.ledger()?;
        let now = self.serial(node).await?;
        let known = ledger.gone.contains_key(node) || ledger.replaced.contains_key(node);
        if now.is_none() && !known {
            return Ok(None);
        }
        let before = ledger.replaced.remove(node).unwrap_or_default();
        Ok(Some(now.into_iter().chain(before).chain(ledger.retired).collect()))
    }

    /// The serial number of a certificate made here, if there is one. Haldir reads it while revoking,
    /// so it is asked to revoke it in an empty configuration that is thrown away. Several nodes are
    /// asked about at once, so that has a name of its own.
    async fn serial(&self, node: &str) -> Result<Option<String>, String> {
        let certificate = self.dir().join(format!("{}.crt", file_name(node)));
        // Haldir makes the file first: an empty one was cut off, and nobody has it.
        if is_empty(&certificate) {
            return Ok(None);
        }
        let own = random_hex().map_err(|_| "this computer cannot make random numbers")?;
        let scratch = self.dir().join(format!(".serial-{own}.toml"));
        let unknown = |why: &str| format!("cannot read the number of {}: {why}", certificate.display());
        config::replace(&scratch, "").map_err(|err| unknown(&err.to_string()))?;
        let (file, empty) = (certificate.to_string_lossy(), scratch.to_string_lossy());
        let said = self.haldir(&["peer", "revoke", "--json", "--cert", &file, "--config", &empty]).await;
        let _ = fs::remove_file(&scratch);
        let said = said.map_err(|why| unknown(&why))?;
        let said: serde_json::Value = serde_json::from_str(&said).unwrap_or_default();
        let serial = said["added_serials"][0].as_str().map(str::to_owned);
        serial.map(Some).ok_or_else(|| unknown("haldir did not say it"))
    }

    /// After a node is out, its certificate must not be handed out again, nor accepted.
    pub async fn retire(&self, node: &str) -> Result<(), String> {
        let _turn = self.turn().await;
        let mut ledger = self.ledger()?;
        let Some(address) = ledger.issued.remove(node) else { return Ok(()) };
        let mut places = ledger.moved.remove(node).unwrap_or_default();
        places.push(address);
        ledger.gone.insert(node.to_owned(), places);
        let serials = self.serial(node).await?.into_iter();
        for serial in serials.chain(ledger.replaced.remove(node).unwrap_or_default()) {
            if !ledger.retired.contains(&serial) {
                ledger.retired.push(serial);
            }
        }
        self.write(&ledger)?;
        for end in ["crt", "key"] {
            let _ = fs::remove_file(self.dir().join(format!("{}.{end}", file_name(node))));
        }
        Ok(())
    }

    async fn haldir(&self, args: &[&str]) -> Result<String, String> {
        let missing = "this needs the haldir program on this computer too, to make certificates without sending \
             their authority anywhere. Install it from https://github.com/egeominotti/haldir";
        for program in [PathBuf::from("haldir"), self.home.join(".haldir/bin/haldir")] {
            let mut command = Command::new(&program);
            command.args(args).stdin(Stdio::null()).kill_on_drop(true);
            let output = match tokio::time::timeout(LIMIT, command.output()).await {
                Ok(Err(err)) if err.kind() == ErrorKind::NotFound => continue,
                Ok(Err(err)) => {
                    return Err(format!("the haldir program on this computer cannot start: {err}"));
                }
                Err(_) => return Err("the haldir program on this computer did not finish".into()),
                Ok(Ok(output)) => output,
            };
            if output.status.success() {
                return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
            }
            let why = String::from_utf8_lossy(&output.stderr);
            let why = why.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no reason was given");
            return Err(format!("the haldir program on this computer said: {}", clean(why, 300)));
        }
        Err(missing.into())
    }
}

/// Haldir takes no `@` in the name of a certificate, and a node can be `user@server`.
fn file_name(node: &str) -> String {
    node.replace('@', "_at_")
}

/// Also when it is not there.
fn is_empty(file: &Path) -> bool {
    fs::metadata(file).map_or(true, |m| m.len() == 0)
}
