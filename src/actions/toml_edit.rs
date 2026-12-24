//! Small changes to `haldir.toml` that leave comments, order and everything else as they were.

use ::toml_edit::{Array, DocumentMut, Item, Value, value};

use super::target::Target;

type Edited = Result<String, String>;

fn open(text: &str) -> Result<DocumentMut, String> {
    // The error of the parser quotes the file, which may hold something private.
    text.parse().map_err(|_| "The configuration on the node is not valid TOML.".to_owned())
}

fn allowlist(doc: &mut DocumentMut) -> Result<&mut Array, String> {
    let item = doc.entry("allowlist_cidrs").or_insert_with(|| value(Array::new()));
    item.as_array_mut().ok_or_else(|| "`allowlist_cidrs` in the configuration is not a list.".to_owned())
}

fn target(value: &Value) -> Option<Target> {
    Target::parse(value.as_str()?).ok()
}

/// Networks that are never stopped.
pub fn allowed(text: &str) -> Vec<Target> {
    let doc = open(text).ok();
    let list = doc.as_ref().and_then(|d| d.get("allowlist_cidrs")).and_then(Item::as_array);
    list.into_iter().flatten().filter_map(target).collect()
}

pub fn allow(text: &str, who: Target) -> Edited {
    let mut doc = open(text)?;
    let list = allowlist(&mut doc)?;
    // With one entry per line, the new one gets its own line too.
    let before = list.iter().last().and_then(|v| v.decor().prefix()).and_then(|p| p.as_str());
    let before = before.map(str::to_owned).filter(|p| p.contains('\n') && !p.contains('#'));
    let mut entry = Value::from(who.network().to_string());
    match before {
        Some(prefix) => entry.decor_mut().set_prefix(prefix),
        None if !list.is_empty() => entry.decor_mut().set_prefix(" "),
        None => {}
    }
    list.push_formatted(entry);
    Ok(doc.to_string())
}

pub fn disallow(text: &str, who: Target) -> Edited {
    let mut doc = open(text)?;
    allowlist(&mut doc)?.retain(|entry| target(entry) != Some(who));
    Ok(doc.to_string())
}

pub fn observe(text: &str, on: bool) -> Edited {
    let mut doc = open(text)?;
    match doc.get_mut("shadow_mode").and_then(Item::as_value_mut) {
        Some(old) => {
            let decor = old.decor().clone();
            *old = Value::from(on);
            *old.decor_mut() = decor;
        }
        None => {
            doc.insert("shadow_mode", value(on));
        }
    }
    Ok(doc.to_string())
}

/// Settings that Haldir only reads when it starts, as in its own `reload.rs`.
const AT_START: [&str; 31] = [
    "mode",
    "http.enabled",
    "http.listen_addr",
    "http.admin_listen_addr",
    "http.check_listen_addr",
    "http.peer_listen_addr",
    "http.upstream_url",
    "http.proxy_protocol_v2",
    "http.enable_http3",
    "http.http3_listen_addr",
    "http.inline_proxy_permits",
    "http.tarpit_permits",
    "sentinel.enabled",
    "sentinel.socket_path",
    "sentinel.secret_env",
    "sentinel.queue_capacity",
    "ssh.enabled",
    "ssh.listen_addr",
    "ssh.banner",
    "ssh.host_key_path",
    "ssh.proxy_protocol_v2",
    "ssh.ssh_tarpit_permits",
    "ssh.max_session_duration_secs",
    "storage",
    "llm",
    "enforce",
    "tetragon",
    "decoy_services",
    "observability",
    // Only turning them on or off matters, but the difference is not worth explaining.
    "http.tls_cert_path",
    "http.peer_tls_cert_path",
];

/// Changed settings that need a restart. `None` when one of the texts is not valid.
pub fn needs_restart(old: &str, new: &str) -> Option<Vec<&'static str>> {
    let (old, new) = (old.parse::<toml::Table>().ok()?, new.parse::<toml::Table>().ok()?);
    let at = |table: &toml::Table, path: &str| match path.split_once('.') {
        Some((section, key)) => table.get(section).and_then(|s| s.get(key)).cloned(),
        None => table.get(path).cloned(),
    };
    Some(AT_START.into_iter().filter(|path| at(&old, path) != at(&new, path)).collect())
}

/// The lines that change, with two lines around them. `None` marks a jump.
pub fn diff(old: &str, new: &str) -> Vec<Option<(char, String)>> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let room = a.len().min(b.len()) - start;
    let end = a.iter().rev().zip(b.iter().rev()).take(room).take_while(|(x, y)| x == y).count();
    let (olds, news) =
        (a.get(start..a.len() - end).unwrap_or_default(), b.get(start..b.len() - end).unwrap_or_default());
    let mut lines: Vec<(char, &str)> = a.iter().take(start).map(|l| (' ', *l)).collect();
    changed(olds, news, &mut lines);
    lines.extend(a.iter().skip(a.len() - end).map(|l| (' ', *l)));

    let near = |i: usize| lines.iter().skip(i.saturating_sub(2)).take(i.min(2) + 3).any(|l| l.0 != ' ');
    let mut out: Vec<Option<(char, String)>> = Vec::new();
    for (i, (sign, line)) in lines.iter().enumerate() {
        if near(i) {
            out.push(Some((*sign, (*line).to_owned())));
        } else if !matches!(out.last(), None | Some(None)) {
            out.push(None);
        }
    }
    if out.last() == Some(&None) {
        out.pop();
    }
    out
}

/// Longest common subsequence; very large changes are shown as one block.
fn changed<'a>(a: &[&'a str], b: &[&'a str], out: &mut Vec<(char, &'a str)>) {
    const MOST: usize = 4_000_000;
    let width = b.len() + 1;
    let mut best = vec![0_u32; if a.len() * width > MOST { 0 } else { (a.len() + 1) * width }];
    let get = |t: &[u32], i: usize, j: usize| t.get(i * width + j).copied().unwrap_or(0);
    if !best.is_empty() {
        for (i, x) in a.iter().enumerate().rev() {
            for (j, y) in b.iter().enumerate().rev() {
                let longest = if x == y {
                    get(&best, i + 1, j + 1) + 1
                } else {
                    get(&best, i + 1, j).max(get(&best, i, j + 1))
                };
                if let Some(cell) = best.get_mut(i * width + j) {
                    *cell = longest;
                }
            }
        }
    }
    let (mut i, mut j) = (0, 0);
    loop {
        match (a.get(i), b.get(j)) {
            (Some(x), Some(y)) if x == y && !best.is_empty() => {
                out.push((' ', x));
                (i, j) = (i + 1, j + 1);
            }
            (Some(x), other) if other.is_none() || get(&best, i + 1, j) >= get(&best, i, j + 1) => {
                out.push(('-', x));
                i += 1;
            }
            (_, Some(y)) => {
                out.push(('+', y));
                j += 1;
            }
            _ => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &str = "# ours\nmode = \"standalone\"\nshadow_mode = false # careful\nallowlist_cidrs = [\"10.0.0.0/8\"]\n\n[http]\nenabled = true\n";

    fn t(raw: &str) -> Target {
        Target::parse(raw).unwrap()
    }

    #[test]
    fn only_the_list_changes() {
        let new = allow(TOML, t("192.0.2.1")).unwrap();
        assert_eq!(new, TOML.replace("\"10.0.0.0/8\"", "\"10.0.0.0/8\", \"192.0.2.1/32\""));
        assert_eq!(allowed(&new), [t("10.0.0.0/8"), t("192.0.2.1")]);
        assert_eq!(disallow(&new, t("192.0.2.1/32")).unwrap(), TOML);
        let lines = TOML.replace("[\"10.0.0.0/8\"]", "[\n  \"10.0.0.0/8\", # office\n]");
        let new = allow(&lines, t("192.0.2.1")).unwrap();
        assert!(new.contains("# office") && new.contains("\n  \"192.0.2.1/32\""), "{new}");
        assert_eq!(allowed(&new).len(), 2);
        // Without the setting, it goes above the first section, where it belongs.
        let new = allow("[http]\nenabled = true\n", t("192.0.2.1")).unwrap();
        assert_eq!(allowed(&new), [t("192.0.2.1")], "{new}");
        assert!(allow("allowlist_cidrs = 3", t("192.0.2.1")).is_err());
    }

    #[test]
    fn observing_is_switched_in_place() {
        assert_eq!(observe(TOML, true).unwrap(), TOML.replace("= false #", "= true #"));
        assert!(
            observe("mode = \"inline\"\n[http]\n", false)
                .unwrap()
                .starts_with("mode = \"inline\"\nshadow_mode = false\n")
        );
    }

    #[test]
    fn restart_is_asked_only_when_needed() {
        let changed = |from: &str, to: &str| needs_restart(TOML, &TOML.replace(from, to)).unwrap();
        assert!(changed("false #", "true #").is_empty());
        assert_eq!(changed("standalone", "inline"), ["mode"]);
        assert_eq!(changed("enabled = true", "enabled = false"), ["http.enabled"]);
        assert_eq!(
            needs_restart(TOML, &format!("{TOML}[storage]\nretention_days = 9\n")).unwrap(),
            ["storage"]
        );
        assert!(needs_restart(TOML, "nonsense = [").is_none());
    }

    #[test]
    fn a_diff_shows_what_changes_and_little_else() {
        let show = |old: &str, new: &str| {
            let lines = diff(old, new).into_iter();
            lines.map(|l| l.map_or("...".into(), |(sign, text)| format!("{sign}{text}"))).collect::<Vec<_>>()
        };
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj";
        assert_eq!(show(old, &old.replace('e', "E")), [" c", " d", "-e", "+E", " f", " g"]);
        assert_eq!(show(old, &format!("x\n{old}\ny")), ["+x", " a", " b", "...", " i", " j", "+y"]);
        assert_eq!(show("a\nb\nc", "a\nc"), [" a", "-b", " c"]);
        assert!(show(old, old).is_empty());
        assert_eq!(show("", "a"), ["+a"]);
    }
}
