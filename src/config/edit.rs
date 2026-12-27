//! Changes to `dashboard.toml` made for the person, who may have written most of it by hand.

use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use super::{Config, Host, NodeConfig, RemotePath, UnitName, UserName, parse, read};

/// Adds the hosts that are not listed yet. New entries go at the end of the text, so comments
/// and settings written by hand stay as they are.
pub fn add(path: &Path, hosts: &[Host]) -> Result<Config, String> {
    let mut text = read(path)?;
    let mut config = parse(path, &text)?;
    let before = config.nodes.len();
    for host in hosts {
        // ssh does not tell capital letters apart.
        let same = |n: &NodeConfig| n.host.as_str().eq_ignore_ascii_case(host.as_str());
        if !config.nodes.iter().any(same) {
            config.nodes.push(NodeConfig::new(host.clone()));
            let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
            text.push_str(&format!("{gap}\n[[nodes]]\nhost = \"{}\"\n", host.as_str()));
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

/// Takes a node out of the file. The rest of the text stays as it is.
pub fn remove(path: &Path, host: &Host) -> Result<Config, String> {
    edit_nodes(path, |nodes| {
        nodes.retain(|table| table.get("host").and_then(Item::as_str) != Some(host.as_str()));
        Ok(())
    })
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
                Some(value) => table[key] = toml_edit::value(value),
                None => drop(table.remove(key)),
            }
        }
        Ok(())
    })
}

/// Where alerts go. `None` keeps the address as it is, because the page never learns it; an empty
/// text takes it out.
pub fn set_alerts(
    path: &Path,
    webhook: Option<&str>,
    desktop: bool,
    attacks: Option<bool>,
) -> Result<Config, String> {
    edit(path, |doc| {
        let table = doc.entry("alerts").or_insert_with(|| Item::Table(Table::new()));
        let table = table.as_table_like_mut().ok_or("`alerts` is not a table.")?;
        table.insert("desktop", toml_edit::value(desktop));
        if let Some(attacks) = attacks {
            table.insert("attacks", toml_edit::value(attacks));
        }
        match webhook.map(str::trim) {
            None => {}
            Some("") => drop(table.remove("webhook")),
            Some(address) => drop(table.insert("webhook", toml_edit::value(address))),
        }
        Ok(())
    })
}

fn edit_nodes(
    path: &Path,
    change: impl FnOnce(&mut ArrayOfTables) -> Result<(), String>,
) -> Result<Config, String> {
    let by_hand =
        || format!("The nodes in {} are written in a way only a person can change.", path.display());
    edit(path, |doc| change(doc.get_mut("nodes").and_then(Item::as_array_of_tables_mut).ok_or_else(by_hand)?))
}

/// Comments, order and everything else stay as they are.
fn edit(path: &Path, change: impl FnOnce(&mut DocumentMut) -> Result<(), String>) -> Result<Config, String> {
    let text = read(path)?;
    parse(path, &text)?;
    let mut doc: DocumentMut = text.parse().map_err(|_| format!("{} is not valid TOML.", path.display()))?;
    change(&mut doc)?;
    let text = doc.to_string();
    let config = parse(path, &text)?;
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
