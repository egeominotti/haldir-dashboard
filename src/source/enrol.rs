//! Gives a node the keys of the mesh, and asks it whether it sees the others.

use std::net::IpAddr;
use std::time::Duration;

use serde::Deserialize;

use super::Source;
use super::act::LIMIT;
use super::remote::Remote;
use super::shell::quote;
use super::trouble::{AWAY, Trouble, again};
use crate::actions::mesh::Join;
use crate::actions::target::Target;
use crate::keys::Papers;
use crate::parse::clean;

/// A certificate is short. More than this is not one.
const MOST: usize = 64 << 10;

impl Remote {
    /// Writes the files in a new directory and gives it its name when all of them are there, so
    /// doing it twice or giving up halfway harms nothing. They travel on standard input: no list of
    /// processes ever shows them.
    pub async fn enrol(&self, join: &Join, papers: &Papers) -> Result<(), Trouble> {
        let at = self.at()?;
        let owner = if at.run_as == at.manage_as {
            String::new()
        } else {
            format!("chown -R {}: \"$n\" || exit\n", quote(at.user()))
        };
        let script = format!(
            "umask 077\nd={dir}\n[ ! -d \"$d\" ] || exit 0\n\
             p=$(dirname \"$d\")\nmkdir -p \"$p\" && chmod 755 \"$p\" && n=$(mktemp -d \"$p/.new.XXXXXX\") || exit\n\
             trap 'rm -f \"$n/peer-ca.crt\" \"$n/node.crt\" \"$n/node.key\"; rmdir \"$n\" 2>/dev/null' EXIT\n\
             printf %s {ca} > \"$n/peer-ca.crt\" && printf %s {cert} > \"$n/node.crt\" && \
             printf %s {key} > \"$n/node.key\" || exit\n{owner}mv \"$n\" \"$d\"",
            dir = quote(&join.dir),
            ca = quote(&papers.authority),
            cert = quote(&papers.certificate),
            key = quote(&papers.key),
        );
        let done = self.look(&script).await?;
        if !done.ok() {
            return Err(format!("the keys could not be saved: {}", done.reason()).into());
        }
        // The one from before stays until the new one is whole: the disk can be full.
        let script = format!(
            "umask 077\nf={file}\n! printf %s {shared} | cmp -s - \"$f\" || exit 0\n\
             printf %s {shared} > \"$f.new\" && {{ [ ! -f \"$f\" ] || mv -f \"$f\" \"$f.old\"; }} && mv -f \"$f.new\" \"$f\" ||\n\
             {{ rm -f \"$f.new\"; exit 1; }}",
            file = quote(&join.shared),
            shared = quote(&papers.shared),
        );
        let done = again!(self.script(&at.run_as, &script, LIMIT).await)?;
        if done.ok() {
            Ok(())
        } else {
            Err(format!("the shared key could not be saved: {}", done.reason()).into())
        }
    }

    /// Its own addresses, best first: those that other servers may reach.
    pub async fn addresses(&self) -> Vec<IpAddr> {
        let script = "hostname -I 2>/dev/null || ifconfig 2>/dev/null | awk '$1 ~ /^inet6?$/ {print $2}'";
        let said = self.look(script).await.map(|ran| ran.text).unwrap_or_default();
        let found = said.split_whitespace().filter_map(|word| word.parse::<IpAddr>().ok());
        let mut out: Vec<IpAddr> = found.filter(|ip| !is_only_here(*ip)).take(16).collect();
        out.sort_by_key(|ip| (Target::parse(&ip.to_string()).is_ok_and(Target::is_inside), ip.is_ipv6()));
        out.dedup();
        out
    }

    /// Peers that this node cannot talk to, with the reason.
    pub async fn unreached(&self) -> Result<Vec<String>, Trouble> {
        #[derive(Deserialize)]
        struct Status {
            peers: Vec<Peer>,
        }
        #[derive(Deserialize)]
        struct Peer {
            peer_url: String,
            reachable: bool,
            error: Option<String>,
        }
        let ran = self.haldir("peer status --json").await?;
        let status: Status = serde_json::from_str(&ran.text).map_err(|_| ran.reason())?;
        let away = status.peers.into_iter().filter(|p| !p.reachable);
        let why = |p: Peer| {
            let why = super::peers::plain_reason(&p.error.unwrap_or_default());
            format!("{} ({why})", clean(super::peers::host(&p.peer_url), 253))
        };
        Ok(away.map(why).collect())
    }

    /// Waits for the whole mesh to be up. Returns who is still missing.
    pub async fn sees_all(&self, limit: Duration) -> Result<Vec<String>, Trouble> {
        let end = tokio::time::Instant::now() + limit;
        loop {
            let missing = self.unreached().await?;
            if missing.is_empty() || tokio::time::Instant::now() > end {
                return Ok(missing);
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
}

/// Loopback and link-local addresses mean something else on every other server.
fn is_only_here(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unicast_link_local(),
    }
}

impl Source {
    pub fn remote(&self) -> Option<&Remote> {
        match self {
            Self::Demo(_) => None,
            Self::Ssh(node) | Self::Local(node) => Some(node),
        }
    }

    /// A small file, read as the user that runs Haldir.
    pub async fn read_file(&self, path: &str) -> Result<String, String> {
        let node = self.remote().ok_or("a demo has no files")?;
        let at = node.at()?;
        let script = format!("head -c {MOST} -- {}", quote(path));
        let ran = again!(node.script(&at.run_as, &script, LIMIT).await).map_err(Trouble::text)?;
        if ran.ok() {
            Ok(ran.text)
        } else {
            Err(format!("`{}` cannot be read: {}", clean(path, 200), ran.reason()))
        }
    }

    /// The configuration file, and the directory where Haldir keeps its database and its secrets.
    pub fn places(&self, config: &str) -> Result<(String, String), String> {
        let node = self.remote().ok_or("A demo has no files.")?;
        let table: toml::Table = config.parse().map_err(|_| "The configuration is not valid.")?;
        let path = table.get("storage").and_then(|s| s.get("sqlite_path")).and_then(toml::Value::as_str);
        let dir = path.filter(|p| p.starts_with('/')).and_then(|p| p.rsplit_once('/')).map(|(dir, _)| dir);
        let dir = dir.ok_or("Its database has no absolute path. Set `storage.sqlite_path` first.")?;
        Ok((node.at()?.config.as_str().to_owned(), dir.to_owned()))
    }
}
