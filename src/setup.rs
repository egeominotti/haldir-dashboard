//! Finds the nodes a person could add: the aliases in their ssh configuration.

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{Host, THIS_COMPUTER};

/// ssh stops at the same depth.
const MAX_INCLUDES: usize = 16;

/// Aliases that name one machine, in the order they are written. Patterns, negations and `Match`
/// blocks do not name a machine.
pub fn hosts(home: &Path, ssh_config: Option<&Path>) -> Vec<String> {
    let ssh_dir = home.join(".ssh");
    let main = ssh_config.map_or_else(|| ssh_dir.join("config"), Path::to_path_buf);
    let mut found = Vec::new();
    // A directory only Haldir's installer creates. Reading inside it may need more rights.
    if Path::new("/etc/haldir").is_dir() {
        found.push(THIS_COMPUTER.to_owned());
    }
    read(&main, home, &ssh_dir, 0, &mut found);
    found
}

fn read(file: &Path, home: &Path, ssh_dir: &Path, depth: usize, found: &mut Vec<String>) {
    let Ok(text) = fs::read(file) else {
        return;
    };
    for line in String::from_utf8_lossy(&text).lines() {
        let words = words(line);
        let Some((keyword, values)) = words.split_first() else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("host") {
            for alias in values {
                if Host::parse(alias).is_ok() && !found.contains(alias) {
                    found.push(alias.clone());
                }
            }
        } else if keyword.eq_ignore_ascii_case("include") && depth < MAX_INCLUDES {
            for pattern in values {
                let pattern = match pattern.strip_prefix("~/") {
                    Some(rest) => home.join(rest),
                    // Relative paths start from `~/.ssh`, also in a file that is elsewhere.
                    None => ssh_dir.join(pattern),
                };
                for file in glob(&pattern) {
                    read(&file, home, ssh_dir, depth + 1, found);
                }
            }
        }
    }
}

/// Splits `Keyword value "quoted value"` and `Keyword=value`, and drops comments.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for c in line.trim_start().chars() {
        let separator = c.is_whitespace() || (c == '=' && words.len() < 2);
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted && word.is_empty() => break,
            _ if separator && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            _ => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Files matching a path where any part may hold `*` and `?`, in alphabetical order.
fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::new()];
    for part in pattern.components() {
        let name = part.as_os_str().to_string_lossy();
        if !name.contains(['*', '?']) {
            paths.iter_mut().for_each(|p| p.push(part));
            continue;
        }
        let mut next = Vec::new();
        for dir in paths {
            let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
            let hidden = name.starts_with('.');
            let mut names: Vec<String> = entries
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| (hidden || !n.starts_with('.')) && matches(name.as_bytes(), n.as_bytes()))
                .collect();
            names.sort();
            next.extend(names.into_iter().map(|n| dir.join(n)));
        }
        paths = next;
    }
    paths
}

fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.split_first(), name.split_first()) {
        (None, None) => true,
        (Some((b'*', rest)), _) => (0..=name.len()).any(|at| matches(rest, name.get(at..).unwrap_or(&[]))),
        (Some((b'?', pattern)), Some((_, name))) => matches(pattern, name),
        (Some((p, pattern)), Some((n, name))) => p == n && matches(pattern, name),
        _ => false,
    }
}
