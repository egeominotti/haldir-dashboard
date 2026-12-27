//! The keys of the mesh, in `~/.haldir/mesh` on this computer. The certificate authority never
//! leaves it. Certificates are made by the `haldir` program installed here.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder};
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
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Ledger {
    /// Who has a certificate, and for which address it was made.
    issued: BTreeMap<String, IpAddr>,
    /// Serial numbers of the certificates of nodes that left.
    retired: Vec<String>,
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

    fn ledger(&self) -> Ledger {
        let text = fs::read_to_string(self.dir().join("members.json")).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn write(&self, ledger: &Ledger) -> Result<(), String> {
        let (dir, text) = (self.dir(), serde_json::to_string_pretty(ledger).unwrap_or_default());
        config::replace(&dir.join("members.json"), &text)
            .map_err(|err| format!("cannot write in {}: {err}", dir.display()))
    }

    /// The name a certificate was made for. A node that is gone may be known only by its address.
    pub fn name(&self, node: &str, address: &str) -> String {
        let issued = self.ledger().issued;
        let at = || issued.iter().find(|(_, ip)| ip.to_string() == address).map(|(name, _)| name.clone());
        if issued.contains_key(node) { node.to_owned() } else { at().unwrap_or_else(|| node.to_owned()) }
    }

    /// Certificates that no member may accept any more.
    pub fn retired(&self) -> Vec<String> {
        self.ledger().retired
    }

    /// Makes what is missing: the authority the first time, and a certificate for each member that
    /// has none for its address.
    pub async fn make(&self, members: &[Member]) -> Result<(), String> {
        let dir = self.dir();
        let made = DirBuilder::new().recursive(true).mode(0o700).create(&dir);
        made.map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
        let text = dir.to_str().ok_or("the home directory has a name that cannot be used")?;
        let (ca, key) = (format!("{text}/peer-ca.crt"), format!("{text}/peer-ca.key"));
        let mut ledger = self.ledger();
        for member in members {
            let (name, address) = (member.node.as_str(), member.address.to_string());
            if ledger.issued.get(name) == Some(&member.address) && self.papers(name).is_ok() {
                continue;
            }
            if self.authority().is_none() {
                self.haldir(&["peer", "init-tls", "--out-dir", text, "--node", &format!("{name}={address}")])
                    .await?;
            } else {
                let mine = ["--ca-cert", &ca, "--ca-key", &key, "--name", name, "--san", &address];
                let args = [&["peer", "issue-cert", "--force", "--out-dir", text], &mine[..]].concat();
                self.haldir(&args).await?;
            }
            ledger.issued.insert(name.to_owned(), member.address);
            self.write(&ledger)?;
        }
        Ok(())
    }

    pub fn papers(&self, node: &str) -> Result<Papers, String> {
        let read = |name: &str| {
            let path = self.dir().join(name);
            fs::read_to_string(&path).map_err(|err| format!("cannot read {}: {err}", path.display()))
        };
        Ok(Papers {
            authority: read("peer-ca.crt")?,
            certificate: read(&format!("{node}.crt"))?,
            key: read(&format!("{node}.key"))?,
            shared: read("haldir-peer.key")?,
        })
    }

    /// The serial number of a certificate made here. Haldir reads it while revoking, so it is asked
    /// to revoke it in an empty configuration that is thrown away.
    pub async fn serial(&self, node: &str) -> Option<String> {
        let certificate = self.dir().join(format!("{node}.crt"));
        let scratch = self.dir().join(format!(".serial-{node}.toml"));
        config::replace(&scratch, "").ok()?;
        let args =
            ["peer", "revoke", "--json", "--cert", certificate.to_str()?, "--config", scratch.to_str()?];
        let said = self.haldir(&args).await;
        let _ = fs::remove_file(&scratch);
        let said: serde_json::Value = serde_json::from_str(&said.ok()?).ok()?;
        said["added_serials"][0].as_str().map(str::to_owned)
    }

    /// After a node is out, its certificate must not be handed out again, nor accepted.
    pub async fn retire(&self, node: &str) -> Result<(), String> {
        let mut ledger = self.ledger();
        if ledger.issued.remove(node).is_none() {
            return Ok(());
        }
        let serial = self.serial(node).await;
        ledger.retired.extend(serial.into_iter().filter(|s| !ledger.retired.contains(s)).collect::<Vec<_>>());
        self.write(&ledger)?;
        for end in ["crt", "key"] {
            let _ = fs::remove_file(self.dir().join(format!("{node}.{end}")));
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
