//! Deliveries a node gave up on: a block that a firewall, a service or a peer never got.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::parse::{clean, without_addresses};

/// A row of `haldir bans dead-letters --json`.
#[derive(Deserialize)]
struct Row {
    id: i64,
    action_json: String,
    attempts: u32,
    last_error: Option<String>,
    updated_at_ms: i64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Letter {
    pub id: i64,
    /// Such as `drop_ip`. `None` when even that cannot be read.
    pub kind: Option<String>,
    /// An address, a network, a pod, or the number of a decoy.
    pub target: Option<String>,
    pub attempts: u32,
    pub why: String,
    pub ts: u64,
}

/// `None` when this is not a list of deliveries.
pub fn letters(text: &str) -> Option<Vec<Letter>> {
    let rows: Vec<Row> = serde_json::from_str(text).ok()?;
    let mut out: Vec<Letter> = rows.into_iter().map(letter).collect();
    out.sort_by_key(|l| std::cmp::Reverse((l.ts, l.id)));
    Some(out)
}

fn letter(row: Row) -> Letter {
    let action: Value = serde_json::from_str(&row.action_json).unwrap_or_default();
    let why = row.last_error.unwrap_or_default();
    Letter {
        id: row.id,
        kind: action.get("type").and_then(Value::as_str).map(|t| clean(t, 40)),
        target: decoy(&action).or_else(|| target(&action).map(|t| clean(t, 64))),
        attempts: row.attempts,
        why: without_addresses(&clean(why.trim().trim_end_matches('.'), 300)),
        ts: u64::try_from(row.updated_at_ms).unwrap_or(0),
    }
}

/// Whom an order is about. Traps keep it one level down, as `"actor":{"Ip":"192.0.2.7"}`.
fn target(value: &Value) -> Option<&str> {
    let fields = value.as_object()?;
    let known = ["ip", "Ip", "cidr", "pod_ip", "pod", "reason"];
    let direct = known.iter().find_map(|key| fields.get(*key)?.as_str());
    direct.or_else(|| fields.values().find_map(target))
}

/// The start of the number of a decoy, as the list of decoys shows it. Here it is written as bytes.
fn decoy(action: &Value) -> Option<String> {
    let bytes = action.get("canary_id")?.as_array()?;
    Some(bytes.iter().take(4).filter_map(Value::as_u64).map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delivery_says_whom_it_was_about_and_what_went_wrong() {
        let text = r#"[
            {"id":1,"action_json":"{\"type\":\"drop_ip\",\"ip\":\"192.0.2.7\",\"ttl_secs\":60}","attempts":8,"last_error":"webhook https://u:p@hooks.example/T1/secret returned HTTP 500.","updated_at_ms":5},
            {"id":2,"action_json":"{\"type\":\"tarpit_ip\",\"actor\":{\"Ip\":\"2001:db8::1\"},\"ttl_secs\":60}","attempts":8,"last_error":null,"updated_at_ms":9},
            {"id":3,"action_json":"{corrupt","attempts":1,"last_error":"x","updated_at_ms":-1}]"#;
        let found = letters(text).unwrap();
        let short: Vec<_> = found.iter().map(|l| (l.id, l.kind.as_deref(), l.target.as_deref())).collect();
        assert_eq!(
            short,
            [
                (2, Some("tarpit_ip"), Some("2001:db8::1")),
                (1, Some("drop_ip"), Some("192.0.2.7")),
                (3, None, None)
            ]
        );
        assert_eq!(found[1].why, "webhook hooks.example returned HTTP 500");
        assert_eq!(letters("{}"), None);
    }

    /// As Haldir writes them: its `EnforcementAction` with its `ActorKey`.
    #[test]
    fn every_order_says_whom_it_was_about() {
        for (action, whom) in [
            (
                r#"{"type":"tarpit_ip","actor":{"Session":{"ip":"192.0.2.7","fingerprint":[1,2]}}}"#,
                "192.0.2.7",
            ),
            (
                r#"{"type":"tarpit_ip","actor":{"Workload":{"cluster":"c","namespace":"n","pod":"web-1","pod_ip":null}}}"#,
                "web-1",
            ),
            (r#"{"type":"drop_cidr","cidr":"192.0.2.0/24","ttl_secs":60}"#, "192.0.2.0/24"),
            (
                r#"{"type":"isolate_workload","cluster":"c","namespace":"n","pod":"web-1","pod_ip":"192.0.2.9"}"#,
                "192.0.2.9",
            ),
            (
                r#"{"type":"revoke_credential","canary_id":[15,183,120,118,1,2,3,4],"token_hash":[9,9]}"#,
                "0fb77876",
            ),
            (r#"{"type":"audit_only","reason":"seen only"}"#, "seen only"),
        ] {
            let row =
                Row { id: 1, action_json: action.into(), attempts: 1, last_error: None, updated_at_ms: 1 };
            assert_eq!(letter(row).target.as_deref(), Some(whom), "{action}");
        }
    }
}
