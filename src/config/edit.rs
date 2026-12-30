//! Changes to `dashboard.toml` made for the person, who may have written most of it by hand.

use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde::Deserialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

use super::{Config, Host, NodeConfig, RemotePath, UnitName, UserName, load, parse, read, understand};

/// Adds the hosts that are not listed yet. New entries go at the end of the text, so comments
/// and settings written by hand stay as they are.
pub fn add(path: &Path, hosts: &[Host]) -> Result<Config, String> {
    let _turn = turn(path);
    let mut text = read(path)?;
    let mut config = parse(path, &text)?;
    let before = config.nodes.len();
    for host in hosts {
        // ssh does not tell capital letters apart.
        let same = |n: &NodeConfig| n.host.as_str().eq_ignore_ascii_case(host.as_str());
        if !config.nodes.iter().any(same) {
            config.nodes.push(NodeConfig::new(host.clone()));
            let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
            let entry = format!("{gap}\n[[nodes]]\nhost = \"{}\"\n", host.as_str());
            text.push_str(&if is_windows(&text) { entry.replace('\n', "\r\n") } else { entry });
        }
    }
    if config.nodes.len() == before {
        return Ok(config);
    }
    if parse(path, &text).as_ref() != Ok(&config) {
        return Err(format!(
            "Nodes cannot be added to {} automatically. Write them as `[[nodes]]` tables.",
            path.display()
        ));
    }
    replace(path, &text).map_err(|err| format!("Cannot save {}: {err}.", path.display()))?;
    Ok(config)
}

/// Another dashboard of this user may be changing the same file, and what it writes between our
/// reading and writing would be lost. The file is replaced each time, so its directory is locked.
/// Some network disks cannot do that, and there the change is made all the same.
fn turn(path: &Path) -> Option<File> {
    let dir = path.parent()?;
    fs::create_dir_all(dir).ok()?;
    let dir = File::open(dir).ok()?;
    dir.lock().ok().map(|()| dir)
}

/// Takes a node out of the file. The rest of the text stays as it is.
pub fn remove(path: &Path, host: &Host) -> Result<Config, String> {
    // Somebody took it out already, by hand or from another dashboard.
    let config = load(path)?;
    if !config.nodes.iter().any(|node| node.host == *host) {
        return Ok(config);
    }
    edit(path, |doc| {
        let only_tables = doc.iter().all(|(_, item)| !item.is_value());
        let top = tables(doc).iter().filter_map(|t| t.position()).min().filter(|_| only_tables);
        let nodes = nodes_of(doc).ok_or_else(|| by_hand(path))?;
        let is_it = |table: &Table| table.get("host").and_then(Item::as_str) == Some(host.as_str());
        let mut kept = Vec::new();
        for table in nodes.iter().filter(|table| is_it(table)) {
            let (text, at) = (above(table), table.position());
            // Right above its entry is about the node. What an empty line sets apart, or begins the
            // file, is about the file.
            match text.rfind("\n\n") {
                Some(end) => kept.push((at, text.get(..end + 2).unwrap_or_default().to_owned())),
                None if at == top && !text.trim().is_empty() => kept.push((at, format!("{text}\n"))),
                None => {}
            }
        }
        nodes.retain(|table| !is_it(table));
        for (at, text) in kept {
            keep(doc, at, &text);
        }
        Ok(())
    })
}

/// The text between the entry before and this one.
fn above(table: &Table) -> &str {
    table.decor().prefix().and_then(|text| text.as_str()).unwrap_or_default()
}

fn tables(doc: &mut DocumentMut) -> Vec<&mut Table> {
    let mut all: Vec<&mut Table> = Vec::new();
    for (_, item) in doc.iter_mut() {
        match item {
            Item::Table(table) => all.push(table),
            Item::ArrayOfTables(some) => all.extend(some.iter_mut()),
            Item::None | Item::Value(_) => {}
        }
    }
    all
}

/// Puts a text in front of the first table after `position`, or at the end of the file.
fn keep(doc: &mut DocumentMut, position: Option<isize>, text: &str) {
    let next = tables(doc).into_iter().filter(|table| table.position() > position);
    if let Some(next) = next.min_by_key(|table| table.position()) {
        let text = format!("{text}{}", above(next).trim_start_matches('\n'));
        next.decor_mut().set_prefix(text);
    } else {
        let text = format!("{text}{}", doc.trailing().as_str().unwrap_or_default());
        doc.set_trailing(text);
    }
}

/// Changes a value and leaves what is written next to it.
fn set(table: &mut dyn TableLike, key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    match table.get_mut(key) {
        // The key has text around it too.
        Some(item) => *item = Item::Value(value),
        None => drop(table.insert(key, Item::Value(value))),
    }
}

/// Changes where Haldir lives on a node that is already in the file.
pub fn update(path: &Path, node: &NodeConfig) -> Result<Config, String> {
    let host = node.host.as_str();
    edit_nodes(path, |nodes| {
        let mut found = nodes.iter_mut().filter(|t| t.get("host").and_then(Item::as_str) == Some(host));
        let table = found.next().ok_or_else(|| format!("There is no node `{host}`."))?;
        let fields = [
            ("config", node.config.as_ref().map(RemotePath::as_str)),
            ("binary", node.binary.as_ref().map(RemotePath::as_str)),
            ("user", node.user.as_ref().map(UserName::as_str)),
            ("service", node.service.as_ref().map(UnitName::as_str)),
        ];
        for (key, value) in fields {
            match value {
                Some(value) => set(table, key, value),
                None => drop(table.remove(key)),
            }
        }
        Ok(())
    })
}

/// What to change about the alerts. What is `None` stays as it is in the file, which may be newer than
/// the page.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AlertChanges {
    /// The page never learns the address. An empty text takes it out.
    pub webhook: Option<String>,
    pub desktop: Option<bool>,
    pub attacks: Option<bool>,
    pub versions: Option<bool>,
}

pub fn set_alerts(path: &Path, changes: &AlertChanges) -> Result<Config, String> {
    edit(path, |doc| {
        let table = doc.entry("alerts").or_insert_with(|| Item::Table(Table::new()));
        let table = table.as_table_like_mut().ok_or("`alerts` is not a table.")?;
        let boxes =
            [("desktop", changes.desktop), ("attacks", changes.attacks), ("versions", changes.versions)];
        for (name, on) in boxes {
            if let Some(on) = on {
                set(table, name, on);
            }
        }
        match changes.webhook.as_deref().map(str::trim) {
            None => {}
            Some("") => drop(table.remove("webhook")),
            Some(address) => set(table, "webhook", address),
        }
        Ok(())
    })
}

fn edit_nodes(
    path: &Path,
    change: impl FnOnce(&mut ArrayOfTables) -> Result<(), String>,
) -> Result<Config, String> {
    edit(path, |doc| change(nodes_of(doc).ok_or_else(|| by_hand(path))?))
}

fn nodes_of(doc: &mut DocumentMut) -> Option<&mut ArrayOfTables> {
    doc.get_mut("nodes").and_then(Item::as_array_of_tables_mut)
}

fn by_hand(path: &Path) -> String {
    format!("The nodes in {} are written in a way only a person can change.", path.display())
}

/// Every line ends as on Windows.
fn is_windows(text: &str) -> bool {
    let ends = text.matches('\n').count();
    ends > 0 && ends == text.matches("\r\n").count()
}

/// Comments, order and everything else stay as they are.
fn edit(path: &Path, change: impl FnOnce(&mut DocumentMut) -> Result<(), String>) -> Result<Config, String> {
    let _turn = turn(path);
    let text = read(path)?;
    parse(path, &text)?;
    let windows = is_windows(&text);
    let text = if windows { text.replace("\r\n", "\n") } else { text };
    let mut doc: DocumentMut = text.parse().map_err(|_| format!("{} is not valid TOML.", path.display()))?;
    change(&mut doc)?;
    let text = doc.to_string();
    let text = if windows { text.replace('\n', "\r\n") } else { text };
    // The file was right before, so what is wrong now is the change.
    let config = understand(&text)?;
    replace(path, &text).map_err(|err| format!("Cannot save {}: {err}.", path.display()))?;
    Ok(config)
}

/// Replaces a private file in one step, so a crash leaves the old or the new one and never half.
pub(crate) fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    // Follows a link, as people keep these files in a dotfiles repository.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = dir.join(format!(".{name}.{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    let done = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, &path));
    if done.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    done
}
