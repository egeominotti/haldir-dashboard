//! Certificates and links of a mesh, made by a real Haldir.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::path::Path;

use haldir_dashboard::keys::{Keys, Member};
use support::{haldir_bin, temp_dir};

fn member(node: &str, address: &str) -> Member {
    toml::from_str(&format!("node = \"{node}\"\naddress = \"{address}\"")).unwrap()
}

/// This computer with the program that makes certificates.
fn computer(bin: &Path, home: &Path) -> Keys {
    let programs = home.join(".haldir/bin");
    fs::create_dir_all(&programs).unwrap();
    std::os::unix::fs::symlink(fs::canonicalize(bin).unwrap(), programs.join("haldir")).unwrap();
    Keys::new(home)
}

/// The page takes `user@server` as the name of a node, so a mesh has to take it too.
#[tokio::test]
async fn a_node_with_a_user_in_its_name_gets_a_certificate() {
    let Some(bin) = haldir_bin() else { return };
    let home = temp_dir();
    let keys = computer(&bin, home.path());
    let node = member("root@server", "192.0.2.1");
    keys.make(std::slice::from_ref(&node)).await.unwrap();
    let papers = keys.papers("root@server").unwrap();
    assert!(keys.is_current(&node, &papers.certificate));
    assert_eq!(keys.serials("root@server").await.unwrap().unwrap().len(), 1);
    keys.retire("root@server").await.unwrap();
    assert_eq!(keys.retired().len(), 1);
    assert!(keys.papers("root@server").is_err(), "its key is not kept");
}

/// The disk was full, or the program was closed, while the authority was made.
#[tokio::test]
async fn an_authority_that_was_made_halfway_is_made_again() {
    let Some(bin) = haldir_bin() else { return };
    for (whole, cut) in [
        ("", "peer-ca.crt"),
        ("peer-ca.crt", "peer-ca.key"),
        ("peer-ca.crt peer-ca.key aurora.crt aurora.key", "haldir-peer.key"),
    ] {
        let home = temp_dir();
        let keys = computer(&bin, home.path());
        let node = member("aurora", "192.0.2.1");
        keys.make(std::slice::from_ref(&node)).await.unwrap();
        let mesh = home.path().join(".haldir/mesh");
        for file in fs::read_dir(&mesh).unwrap().map(|f| f.unwrap().path()) {
            let name = file.file_name().unwrap().to_str().unwrap().to_owned();
            if name == cut {
                fs::write(&file, "").unwrap();
            } else if !whole.split(' ').any(|w| w == name) {
                fs::remove_file(&file).unwrap();
            }
        }
        keys.make(std::slice::from_ref(&node)).await.unwrap_or_else(|why| panic!("{cut}: {why}"));
        let papers = keys.papers("aurora").unwrap();
        assert!(!papers.authority.is_empty() && !papers.shared.is_empty(), "{cut}");
    }
}

/// Nodes have certificates of the old authority: a new one would cut them off without a word.
#[tokio::test]
async fn an_authority_with_members_is_never_replaced() {
    let Some(bin) = haldir_bin() else { return };
    let home = temp_dir();
    let keys = computer(&bin, home.path());
    let node = member("aurora", "192.0.2.1");
    keys.make(std::slice::from_ref(&node)).await.unwrap();
    let before = keys.authority().unwrap();
    fs::remove_file(home.path().join(".haldir/mesh/peer-ca.key")).unwrap();
    let why = keys.make(&[member("borea", "192.0.2.2")]).await.unwrap_err();
    assert!(why.contains("is missing"), "{why}");
    assert_eq!(keys.authority().unwrap(), before);
}

/// The disk was full while a node got another certificate. It still has the one from before, which
/// has to be refused when it leaves.
#[tokio::test]
async fn a_certificate_that_was_cut_off_is_made_again() {
    let Some(bin) = haldir_bin() else { return };
    let home = temp_dir();
    let keys = computer(&bin, home.path());
    keys.make(&[member("aurora", "192.0.2.1")]).await.unwrap();
    let first = keys.serials("aurora").await.unwrap().unwrap();
    let mesh = home.path().join(".haldir/mesh");
    let ledger = fs::read_to_string(mesh.join("members.json")).unwrap();
    let moved = member("aurora", "192.0.2.2");
    keys.make(std::slice::from_ref(&moved)).await.unwrap();
    // As it was at that moment: the old number is written down, and the new address is not.
    let now = fs::read_to_string(mesh.join("members.json")).unwrap();
    let issued = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap()["issued"].clone();
    let mut half: serde_json::Value = serde_json::from_str(&now).unwrap();
    half["issued"] = issued(&ledger);
    fs::write(mesh.join("members.json"), half.to_string()).unwrap();
    fs::write(mesh.join("aurora.crt"), "").unwrap();
    assert_eq!(keys.serials("aurora").await.unwrap(), Some(first.clone()));
    keys.make(std::slice::from_ref(&moved)).await.unwrap();
    assert!(keys.is_current(&moved, &keys.papers("aurora").unwrap().certificate));
    assert_eq!(keys.serials("aurora").await.unwrap().unwrap().len(), 2);
}
