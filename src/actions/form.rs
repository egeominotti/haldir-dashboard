//! The settings form. It changes the text of `haldir.toml` one setting at a time, so comments,
//! order and settings it does not know stay as they were.

use std::collections::BTreeMap;

use ::toml_edit::{Array, Decor, DocumentMut, Item, Table, Value, value};
use serde_json::Value as Json;

/// Settings by name, such as `http.listen_addr`.
pub type Values = BTreeMap<String, Json>;

/// Every setting written in the file. What cannot be shown as one value, such as a list of
/// tables, is there too, for the reader to know that it exists.
pub fn values(text: &str) -> Result<Values, String> {
    let table: toml::Table = text.parse().map_err(|err: toml::de::Error| {
        // Only the line: the message quotes the file.
        let line = err.span().and_then(|s| text.get(..s.start)).map(|t| t.matches('\n').count() + 1);
        line.map_or("This is not valid TOML.".to_owned(), |n| format!("Line {n} is not valid."))
    })?;
    let mut out = Values::new();
    flatten("", table, &mut out);
    Ok(out)
}

fn flatten(prefix: &str, table: toml::Table, out: &mut Values) {
    for (key, value) in table {
        let name = if prefix.is_empty() { key } else { format!("{prefix}.{key}") };
        match value {
            toml::Value::Table(inner) => flatten(&name, inner, out),
            other => {
                out.insert(name, serde_json::to_value(other).unwrap_or_default());
            }
        }
    }
}

/// Writes the new values. `null` takes a setting out of the file, which gives it back its default.
pub fn set(text: &str, changes: &Values) -> Result<String, String> {
    let mut doc: DocumentMut = text.parse().map_err(|_| "The configuration is not valid TOML.".to_owned())?;
    for (name, new) in changes {
        let mut path: Vec<&str> = name.split('.').collect();
        let key = path.pop().filter(|k| is_key(k) && path.iter().all(|p| is_key(p)));
        let key = key.ok_or_else(|| format!("`{}` is not the name of a setting.", name.escape_debug()))?;
        let mut table: &mut Table = doc.as_table_mut();
        for part in path {
            let item = table.entry(part).or_insert_with(|| Item::Table(Table::new()));
            let inline = format!("`{part}` is written in a way the form cannot change. Use the file.");
            table = item.as_table_mut().ok_or(inline)?;
        }
        if new.is_null() {
            table.remove(key);
            continue;
        }
        let wrong = || format!("`{name}` cannot have this value.");
        match table.get_mut(key) {
            Some(Item::Value(old)) => {
                let decor = old.decor().clone();
                match (old.as_array_mut(), new.as_array()) {
                    (Some(list), Some(new)) => replace(list, new).ok_or_else(wrong)?,
                    _ => {
                        *old = scalar_or_list(new).ok_or_else(wrong)?;
                        *old.decor_mut() = decor;
                    }
                }
            }
            Some(_) => {
                return Err(format!("`{name}` is written in a way the form cannot change. Use the file."));
            }
            None => {
                table.insert(key, value(scalar_or_list(new).ok_or_else(wrong)?));
            }
        }
    }
    Ok(doc.to_string())
}

fn is_key(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

fn scalar_or_list(json: &Json) -> Option<Value> {
    match json {
        Json::Array(items) => {
            let mut list = Array::new();
            replace(&mut list, items)?;
            Some(list.into())
        }
        other => scalar(other),
    }
}

fn scalar(json: &Json) -> Option<Value> {
    match json {
        Json::Bool(on) => Some((*on).into()),
        Json::Number(n) => n.as_i64().map(Value::from).or_else(|| n.as_f64().map(Value::from)),
        Json::String(text) => Some(text.as_str().into()),
        _ => None,
    }
}

/// Entries that stay keep their comments, and new ones are written like the ones before.
fn replace(list: &mut Array, new: &[Json]) -> Option<()> {
    let old: Vec<Value> = list.iter().cloned().collect();
    let same = |a: &Value, b: &Value| {
        a.clone().decorated("", "").to_string() == b.clone().decorated("", "").to_string()
    };
    let mut before =
        old.last().and_then(|v| v.decor().prefix()).and_then(|p| p.as_str()).unwrap_or(" ").to_owned();
    if before.contains('#') {
        before = "\n  ".into();
    }
    list.clear();
    for (at, json) in new.iter().enumerate() {
        let wanted = scalar(json)?;
        let entry = old.iter().find(|v| same(v, &wanted)).cloned().unwrap_or_else(|| {
            let mut entry = wanted;
            let first = at == 0 && !before.contains('\n');
            *entry.decor_mut() = Decor::new(if first { "" } else { &before }, "");
            entry
        });
        list.push_formatted(entry);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const TOML: &str = "# ours\nmode = \"standalone\" # one\nallowlist_cidrs = [\n  \"10.0.0.0/8\", # office\n]\n\n[http]\nenabled = true\nlimit = 5\n";

    fn change(text: &str, name: &str, to: Json) -> String {
        set(text, &Values::from([(name.to_owned(), to)])).unwrap()
    }

    #[test]
    fn the_file_is_read_as_a_flat_list() {
        let read = values(&format!("{TOML}[a.b]\nc = 1.5\n[[many]]\nx = 1\n")).unwrap();
        assert_eq!(read["http.enabled"], json!(true));
        assert_eq!(read["allowlist_cidrs"], json!(["10.0.0.0/8"]));
        assert_eq!((&read["a.b.c"], &read["many"]), (&json!(1.5), &json!([{ "x": 1 }])));
        assert_eq!(values("a = 1\nkey = \"hidden\n").unwrap_err(), "Line 2 is not valid.");
    }

    #[test]
    fn a_change_leaves_the_rest_alone() {
        assert_eq!(change(TOML, "mode", json!("inline")), TOML.replace("standalone", "inline"));
        assert_eq!(change(TOML, "http.limit", json!(9)), TOML.replace("limit = 5", "limit = 9"));
        assert_eq!(change(TOML, "http.limit", Json::Null), TOML.replace("limit = 5\n", ""));
        assert_eq!(change(TOML, "http.name", json!("a\"b")), format!("{TOML}name = 'a\"b'\n"));
        assert_eq!(change(TOML, "waf.enabled", json!(true)), format!("{TOML}\n[waf]\nenabled = true\n"));
    }

    #[test]
    fn lists_keep_the_comments_of_what_stays() {
        let new = change(TOML, "allowlist_cidrs", json!(["10.0.0.0/8", "192.0.2.1/32"]));
        assert!(new.contains("# office") && new.contains("\"192.0.2.1/32\""), "{new}");
        assert_eq!(values(&new).unwrap()["allowlist_cidrs"], json!(["10.0.0.0/8", "192.0.2.1/32"]));
        let new = change(&new, "allowlist_cidrs", json!([]));
        assert_eq!(values(&new).unwrap()["allowlist_cidrs"], json!([]));
        assert_eq!(change("a = [1, 2]\n", "a", json!([2, 3])), "a = [ 2, 3]\n");
        assert_eq!(change("[t]\n", "t.a", json!(["x", "y"])), "[t]\na = [\"x\", \"y\"]\n");
    }

    #[test]
    fn what_cannot_be_written_is_refused() {
        let refused =
            |text: &str, name: &str, to: Json| set(text, &Values::from([(name.into(), to)])).is_err();
        assert!(refused(TOML, "http.a b", json!(1)));
        assert!(refused(TOML, "", json!(1)));
        assert!(refused(TOML, "http", json!(1)));
        assert!(refused(TOML, "http.limit", json!({ "a": 1 })));
        assert!(refused("http = { a = 1 }\n", "http.a", json!(2)));
        assert!(refused(TOML, "http.limit", json!([[1]])));
    }
}
