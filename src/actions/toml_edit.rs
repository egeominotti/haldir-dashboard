//! Small changes to `haldir.toml` that leave comments, order and everything else as they were.

use std::collections::BTreeSet;

use ::toml_edit::{Array, DocumentMut, Item, Value, value};

use super::rows::Rows;
use super::target::Target;
use super::{catalogue, form};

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
    let old = Rows::read(list);
    let mut rows = old.rows.clone();
    rows.push(old.new_row(who.network().to_string().into()));
    old.write(rows, list);
    Ok(doc.to_string())
}

pub fn disallow(text: &str, who: Target) -> Edited {
    let mut doc = open(text)?;
    let list = allowlist(&mut doc)?;
    let old = Rows::read(list);
    let rows = old.rows.iter().filter(|row| target(&row.value) != Some(who)).cloned().collect();
    old.write(rows, list);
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

/// Changed settings that Haldir only reads when it starts. Leaving one out is the same as writing
/// its default. `None` when one of the texts is not valid.
pub fn needs_restart(old: &str, new: &str) -> Option<Vec<String>> {
    // Turning these on or off needs a restart, another path does not.
    const ON_OR_OFF: [&str; 2] = ["http.tls_cert_path", "http.peer_tls_cert_path"];
    let (mut old, mut new) = (form::values(old).ok()?, form::values(new).ok()?);
    let mut out = Vec::new();
    for setting in catalogue::all() {
        let name = setting.name.as_str();
        let default = || setting.default.clone();
        let was = old.remove(name).or_else(default);
        let will = new.remove(name).or_else(default);
        let differs = if ON_OR_OFF.contains(&name) { was.is_some() != will.is_some() } else { was != will };
        if setting.restart && differs {
            out.push(name.to_owned());
        }
    }
    // What this list does not know may need it.
    let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    out.extend(names.into_iter().filter(|name| old.get(*name) != new.get(*name)).cloned());
    Some(out)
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
    fn a_comment_stays_with_its_address() {
        let list = |lines: &str| format!("allowlist_cidrs = [\n{lines}]\n");
        let old = list(
            "  # ours\n  \"10.0.0.0/8\", # office\n  \"192.0.2.1/32\", # bob\n  \"192.0.2.2/32\" # alice\n",
        );
        let without = |who: &str| disallow(&old, t(who)).unwrap();
        assert_eq!(without("192.0.2.1"), old.replace("  \"192.0.2.1/32\", # bob\n", ""));
        assert_eq!(without("10.0.0.0/8"), old.replace("  # ours\n  \"10.0.0.0/8\", # office\n", ""));
        assert_eq!(
            without("192.0.2.2"),
            old.replace("  \"192.0.2.2/32\" # alice\n", "").replace("1/32\",", "1/32\"")
        );
        assert_eq!(
            allow(&old, t("192.0.2.3")).unwrap(),
            old.replace("# alice\n", "# alice\n  \"192.0.2.3/32\"\n").replace("2/32\" #", "2/32\", #")
        );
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
            ["storage.retention_days"]
        );
        // The same as before, written out.
        let same = needs_restart(TOML, &format!("{TOML}[storage]\nretention_days = 30\n")).unwrap();
        assert!(same.is_empty(), "{same:?}");
        assert_eq!(needs_restart(TOML, &format!("{TOML}[brand]\nnew = 1\n")).unwrap(), ["brand.new"]);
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
