//! Blocks and unblocks on a node, and says who else still blocks.

use std::time::Duration;

use serde_json::Value;

use super::act::Ended;
use super::admin::BANS;
use super::peers::{host, plain_reason};
use super::remote::Remote;
use super::trouble::{AWAY, Trouble, eventually};
use crate::actions::Status;
use crate::actions::target::Target;
use crate::model::Ban;
use crate::parse::{self, clean};

/// Blocks inside a network that one action lifts. More than this is rather an attack going on.
const MOST_INSIDE: usize = 200;

/// How far an unblock goes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Reach {
    /// The mesh peers are asked too.
    pub mesh: bool,
    /// Also blocks of addresses and smaller networks inside this one.
    pub inside: bool,
    /// The target is on the list of who is never blocked, so visitors get in whatever is left.
    pub exempt: bool,
}

/// Who kept a block after Haldir lifted its own.
#[derive(Debug, Default, PartialEq, Eq)]
struct Kept {
    places: Vec<String>,
    peers: Vec<String>,
    /// Why no peer was asked.
    unasked: Option<String>,
}

impl Kept {
    fn read(&mut self, answer: &Value) {
        let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).unwrap_or("").to_owned();
        let list = |value: &Value, key: &str| value.get(key).and_then(Value::as_array).cloned();
        let local = answer.get("local").unwrap_or(answer);
        for item in list(local, "not_lifted").unwrap_or_default() {
            let why = clean(text(&item, "reason").trim_end_matches('.'), 160);
            add(&mut self.places, format!("{} ({why})", place(&text(&item, "driver"))));
        }
        let peers = list(answer, "peer_results").unwrap_or_default();
        for item in peers.iter().filter(|p| p.get("ok") != Some(&Value::Bool(true))) {
            let peer = clean(host(&text(item, "peer_url")), 253);
            add(&mut self.peers, format!("{peer} ({})", plain_reason(&text(item, "detail"))));
        }
    }
}

fn add(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

/// The names Haldir gives to what can block for it.
pub(super) fn place(driver: &str) -> String {
    match driver {
        "firewall_nftables" => "the nftables firewall".into(),
        "firewall_pf" => "the pf firewall".into(),
        "ebpf_xdp" => "the kernel filter (XDP)".into(),
        "cloudflare_waf_list" => "Cloudflare".into(),
        "crowdsec_lapi" => "CrowdSec".into(),
        other => clean(other, 40),
    }
}

impl Remote {
    pub async fn bans(&self) -> Option<Vec<Ban>> {
        let text = self.admin(BANS).await.ok()?;
        parse::bans(self.id(), &text).ok()
    }

    pub async fn ban(&self, target: Target, secs: u64) -> Result<Ended, Trouble> {
        // An older ban of the same target is not this one.
        let before = self.bans().await;
        let ends = crate::model::now_ms() + secs * 1000;
        let ran =
            self.haldir(&format!("bans ban-cidr {} --ttl-secs {secs} --json", target.network())).await?;
        if !ran.ok() {
            return Err(ran.reason().into());
        }
        let same = |a: &Ban, b: &Ban| a.kind == b.kind && a.target == b.target && a.expires == b.expires;
        let new = |b: &Ban| before.as_ref().is_some_and(|before| !before.iter().any(|old| same(old, b)));
        let enough = |b: &Ban| b.expires.is_none_or(|at| at + 60_000 >= ends);
        let shown = |bans: &[Ban]| {
            bans.iter().any(|b| Target::parse(&b.target) == Ok(target) && (new(b) || enough(b)))
        };
        let mut now;
        let active = eventually!(AWAY, {
            now = self.bans().await;
            now.as_ref().is_some_and(|b| shown(b))
        });
        Ok(match now {
            _ if active => (Status::Done, format!("{target} is blocked.")),
            Some(_) => (Status::Unconfirmed, "The block is saved but not active yet.".into()),
            None => (
                Status::Unconfirmed,
                "The block is saved. Whether it is active is not known, because the list of blocks cannot be read."
                    .into(),
            ),
        })
    }

    /// Haldir keeps bans of an address and of a network of one address apart, and answers
    /// "unbanned" even when the other one stays. Both are lifted, and then the list is read.
    pub async fn lift(&self, target: Target, reach: Reach) -> Result<Ended, Trouble> {
        let mut ways = ways(target);
        if reach.inside {
            let bans = self.bans().await.ok_or("the list of blocks cannot be read, so nothing was done")?;
            ways.extend(inside(&bans, target).into_iter().take(MOST_INSIDE).flat_map(self::ways));
        }
        let mesh = if reach.mesh { " --cluster" } else { "" };
        let (mut kept, mut refused) = (Kept::default(), None);
        for way in ways {
            // With a peer that does not answer it fails too, after lifting the ban here.
            let mut ran = self.haldir(&format!("unban {way} --json{mesh}")).await?;
            if reach.mesh && !ran.ok() && serde_json::from_str::<Value>(&ran.text).is_err() {
                // Haldir itself refused, or was too slow, and that can pass. Otherwise its mesh cannot be
                // used at all, and here the ban can be lifted all the same.
                let why = ran.reason();
                let again = if why.contains("Unban of ") { mesh } else { "" };
                kept.unasked = again.is_empty().then_some(why).or(kept.unasked);
                ran = self.haldir(&format!("unban {way} --json{again}")).await?;
            }
            match serde_json::from_str::<Value>(&ran.text) {
                Ok(answer) => kept.read(&answer),
                Err(_) if !ran.ok() => refused = Some(ran.reason()),
                Err(_) => {}
            }
        }
        let mut left;
        let lifted = eventually!(Duration::from_secs(5), {
            left = self.bans().await;
            left.as_ref().is_some_and(|bans| {
                !still_stopping(bans, target).contains(&target)
                    && !(reach.inside && !inside(bans, target).is_empty())
            })
        });
        let Some(bans) = left else {
            return Err(match refused {
                Some(why) => why.into(),
                None => Trouble::Lost("it ran, but the list of blocks cannot be read".into()),
            });
        };
        if let Some(why) = refused.filter(|_| !lifted) {
            return Err(format!("{target} is still blocked: {why}").into());
        }
        Ok(told(target, reach, &bans, &kept))
    }
}

fn ways(target: Target) -> Vec<String> {
    let mut ways = vec![target.network().to_string()];
    ways.extend(target.single().map(|ip| ip.to_string()));
    ways
}

/// What is true after an unblock, the worst first.
fn told(target: Target, reach: Reach, bans: &[Ban], kept: &Kept) -> Ended {
    let around = still_stopping(bans, target);
    let nets = around.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let within = inside(bans, target).len();
    let rest = match within {
        0 => String::new(),
        1 => " 1 block inside it stays.".into(),
        n => format!(" {n} blocks inside it stay."),
    };
    if !around.is_empty() && !reach.exempt {
        let text = format!("{target} is still blocked, by {nets}. Unblock that, or never block {target}.");
        return (Status::Failed, text);
    }
    let who = if kept.peers.len() == 1 { "mesh peer" } else { "mesh peers" };
    let mesh = match &kept.unasked {
        _ if !kept.peers.is_empty() => Some(format!("not confirmed by the {who} {}", kept.peers.join(", "))),
        Some(why) => Some(format!("its mesh peers were not asked: {why}")),
        None => None,
    };
    if !kept.places.is_empty() {
        let mesh = mesh.map(|mesh| format!(" Also {mesh}.")).unwrap_or_default();
        let text = format!(
            "Haldir does not block {target} any more, but it is still blocked by {}. Haldir keeps trying.{mesh}{rest}",
            kept.places.join(", ")
        );
        return (Status::Unconfirmed, text);
    }
    if let Some(mesh) = mesh {
        return (Status::Unconfirmed, format!("Not blocked here any more, but {mesh}.{rest}"));
    }
    if reach.inside && within > 0 {
        let text = format!("Haldir does not block {target} any more.{rest} Do it again to unblock more.");
        return (Status::Failed, text);
    }
    if around.is_empty() {
        (Status::Done, format!("Haldir does not block {target} any more.{rest}"))
    } else {
        let text = format!("{target} gets in, because it is never blocked here. {nets} stays blocked.{rest}");
        (Status::Done, text)
    }
}

fn targets(bans: &[Ban]) -> impl Iterator<Item = Target> {
    bans.iter().filter_map(|b| Target::parse(&b.target).ok())
}

/// Bans that still stop all of `target`: its own and those of a network around it.
fn still_stopping(bans: &[Ban], target: Target) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for net in targets(bans).filter(|net| net.covers(target)) {
        if !out.contains(&net) {
            out.push(net);
        }
    }
    out
}

/// Bans of a part of `target`.
fn inside(bans: &[Ban], target: Target) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for net in targets(bans).filter(|net| target.covers(*net) && *net != target) {
        if !out.contains(&net) {
            out.push(net);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::model::Verdict;

    fn at(text: &str) -> Target {
        Target::parse(text).unwrap()
    }

    fn ban(target: &str) -> Ban {
        Ban {
            node: Arc::from("aurora"),
            session: None,
            kind: "cidr".into(),
            target: target.into(),
            verdict: Verdict::Dropped,
            expires: None,
        }
    }

    #[test]
    fn a_firewall_or_a_peer_that_still_blocks_is_named() {
        let mut kept = Kept::default();
        let failed = json!({"driver": "firewall_nftables", "reason": "nft failed."});
        kept.read(&json!({
            "local": {"status": "unbanned", "not_lifted": [failed]},
            "peer_results": [
                {"peer_url": "https://192.0.2.9:9092/x", "ok": false, "detail": "webhook transport error: error sending request"},
                {"peer_url": "https://192.0.2.8:9092", "ok": true, "detail": "ok"},
            ],
        }));
        kept.read(&json!({"not_lifted": [failed]}));
        assert_eq!(kept.places, ["the nftables firewall (nft failed)"]);
        assert_eq!(kept.peers, ["192.0.2.9 (it cannot be reached)"]);
        let (status, text) = told(at("192.0.2.1"), Reach::default(), &[], &kept);
        assert_eq!(status, Status::Unconfirmed);
        assert!(text.contains("still blocked by the nftables firewall"), "{text}");
        assert!(
            text.ends_with("Also not confirmed by the mesh peer 192.0.2.9 (it cannot be reached)."),
            "{text}"
        );

        let kept = Kept { unasked: Some("the key cannot be read".into()), ..Kept::default() };
        let (status, text) = told(at("192.0.2.1"), Reach::default(), &[], &kept);
        assert_eq!(status, Status::Unconfirmed);
        assert!(text.ends_with("its mesh peers were not asked: the key cannot be read."), "{text}");
        // A network around it counts more.
        let (status, _) = told(at("192.0.2.1"), Reach::default(), &[ban("192.0.2.0/24")], &kept);
        assert_eq!(status, Status::Failed);
    }

    #[test]
    fn a_network_around_it_decides_unless_it_is_never_blocked() {
        let bans = [ban("192.0.2.0/24")];
        let one = at("192.0.2.1");
        assert_eq!(told(one, Reach::default(), &bans, &Kept::default()).0, Status::Failed);
        let exempt = Reach { exempt: true, ..Reach::default() };
        assert_eq!(told(one, exempt, &bans, &Kept::default()).0, Status::Done);
        let whole = told(at("192.0.0.0/16"), Reach::default(), &bans, &Kept::default());
        assert!(whole.0 == Status::Done && whole.1.contains("1 block inside it stays"), "{}", whole.1);
        let all = Reach { inside: true, ..Reach::default() };
        assert_eq!(told(at("192.0.0.0/16"), all, &bans, &Kept::default()).0, Status::Failed);
    }
}
