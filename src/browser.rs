//! Opens the browser without showing the one-time code to other people on this computer: what a
//! program receives as an argument can be read by everyone in the list of processes.

use std::net::SocketAddr;
use std::process::{Command, Stdio};

/// Best effort: the link is already on screen.
pub fn open(link: &str) {
    let quiet = Stdio::null;
    #[cfg(target_os = "macos")]
    if let Some(page) = page(link) {
        let _ = Command::new("open").arg(&page).stdout(quiet()).stderr(quiet()).spawn();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(20));
            let _ = std::fs::remove_file(page);
        });
    }
    // Some browsers on Linux cannot read files outside their own folders, so the link is given as
    // it is. There, `is_stranger` keeps the code useless to others.
    #[cfg(not(target_os = "macos"))]
    let _ = Command::new("xdg-open").arg(link).stdout(quiet()).stderr(quiet()).spawn();
}

/// A page only this user can read, which leads to the link.
#[cfg(target_os = "macos")]
fn page(link: &str) -> Option<std::path::PathBuf> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let name = format!("haldir-dashboard-{}.html", crate::session::random_hex().ok()?);
    let path = std::env::temp_dir().join(name);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).ok()?;
    // The link is made here, from a number and hexadecimal digits.
    write!(file, "<!doctype html><meta http-equiv=\"refresh\" content=\"0;url={link}\">").ok()?;
    Some(path)
}

/// True when another user of this computer opened the connection. `root` is let in: it can do
/// everything anyway, and it carries the connections of Windows browsers into WSL.
#[cfg(target_os = "linux")]
pub fn is_stranger(peer: SocketAddr) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(me) = std::fs::metadata("/proc/self").map(|m| m.uid()) else { return false };
    let table = |name| std::fs::read_to_string(format!("/proc/self/net/{name}")).unwrap_or_default();
    match owner(&table("tcp"), peer).or_else(|| owner(&table("tcp6"), peer)) {
        Some(uid) => uid != me && uid != 0,
        // Every connection made here has an owner. Only from Windows into WSL it can have none.
        None => !std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|name| name.to_ascii_lowercase().contains("microsoft")),
    }
}

#[cfg(not(target_os = "linux"))]
pub const fn is_stranger(_peer: SocketAddr) -> bool {
    false
}

/// The user behind a local port, from the kernel's table of connections.
#[cfg(any(target_os = "linux", test))]
fn owner(table: &str, peer: SocketAddr) -> Option<u32> {
    let std::net::IpAddr::V4(ip) = peer.ip() else { return None };
    // The kernel prints the four bytes as one number of this computer.
    let end = format!("{:08X}:{:04X}", u32::from_ne_bytes(ip.octets()), peer.port());
    table.lines().skip(1).find_map(|line| {
        let mut words = line.split_whitespace().skip(1);
        // A closed connection stays in the table for a while, without its user.
        let (local, state) = (words.next()?, words.nth(1)?);
        (local.ends_with(&end) && state == "01").then(|| words.nth(3)?.parse().ok()).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_of_a_connection_is_read_from_the_kernel_table() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
            0: 0100007F:1CFC 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1\n\
            1: 0100007F:C350 0100007F:1CFC 06 00000000:00000000 00:00000000 00000000     0        0 0 1\n\
            2: 0100007F:C350 0100007F:1CFC 01 00000000:00000000 00:00000000 00000000  1001        0 2 1\n";
        let peer = |port: u16| SocketAddr::from(([127, 0, 0, 1], port));
        assert_eq!(owner(table, peer(50_000)), Some(1001));
        assert_eq!(owner(table, peer(50_001)), None);
        let other = table.replace("0100007F:C350", "0200007F:C350");
        assert_eq!(owner(&other, SocketAddr::from(([127, 0, 0, 2], 50_000))), Some(1001));
        assert_eq!(owner(&other, peer(50_000)), None);
    }
}
