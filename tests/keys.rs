//! The certificates of the mesh, made by a real Haldir.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;

use haldir_dashboard::keys::{Keys, Member};
use support::{haldir_bin, temp_dir};

fn member(address: &str) -> Member {
    toml::from_str(&format!("node = \"aurora\"\naddress = \"{address}\"")).unwrap()
}

/// A node that moves needs a certificate for its new address. The one from before stays valid, and
/// has to be refused too when the node leaves.
#[tokio::test]
async fn every_certificate_a_node_ever_had_is_known() {
    let Some(bin) = haldir_bin() else { return };
    let home = temp_dir();
    let programs = home.path().join(".haldir/bin");
    fs::create_dir_all(&programs).unwrap();
    std::os::unix::fs::symlink(fs::canonicalize(bin).unwrap(), programs.join("haldir")).unwrap();
    let keys = Keys::new(home.path());

    let (here, there) = (member("192.0.2.1"), member("192.0.2.2"));
    keys.make(std::slice::from_ref(&here)).await.unwrap();
    let first = keys.papers("aurora").unwrap().certificate;
    assert!(keys.is_current(&here, &first) && !keys.is_current(&there, &first));
    let serials = async || keys.serials("aurora").await.unwrap();
    // Asked for by the plan of every node at the same moment.
    let (a, b, c, d) = tokio::join!(serials(), serials(), serials(), serials());
    assert!([a, b, c, d].iter().all(|all| all.as_ref().is_some_and(|s| s.len() == 1)));
    assert_eq!(keys.addresses("aurora"), [here.address]);
    // The same again makes nothing new.
    keys.make(std::slice::from_ref(&here)).await.unwrap();
    assert!(keys.is_current(&here, &first));

    keys.make(std::slice::from_ref(&there)).await.unwrap();
    let second = keys.papers("aurora").unwrap().certificate;
    assert!(keys.is_current(&there, &second) && !keys.is_current(&there, &first));
    let before = serials().await.unwrap();
    let serials = before;
    assert!(serials.len() == 2 && serials[0] != serials[1], "{serials:?}");
    assert!(keys.retired().is_empty(), "it is still in the mesh, maybe with the first one");

    // The others may still look for it where it was, unless somebody else is there now.
    assert_eq!(keys.addresses("aurora"), [here.address, there.address]);
    let other = toml::from_str("node = \"borea\"\naddress = \"192.0.2.1\"").unwrap();
    keys.make(&[other]).await.unwrap();
    assert_eq!(keys.addresses("aurora"), [there.address]);

    keys.retire("aurora").await.unwrap();
    assert_eq!(keys.retired(), serials);
    // A member that was away at that moment is asked to forget it later, maybe by its address only.
    assert_eq!(keys.serials(&keys.name("192.0.2.2", "192.0.2.2")).await.unwrap(), Some(serials));
    assert_eq!(keys.addresses("aurora"), [there.address]);
    assert_eq!(keys.serials("stranger").await.unwrap(), None);
    // It comes back elsewhere, and that member still looks for it where it was.
    let back = member("192.0.2.9");
    keys.make(std::slice::from_ref(&back)).await.unwrap();
    assert_eq!(keys.addresses("aurora"), [there.address, back.address]);

    // A certificate whose number cannot be read could never be refused, so it is not replaced.
    let file = home.path().join(".haldir/mesh/borea.crt");
    fs::write(&file, "not a certificate").unwrap();
    let moved = toml::from_str("node = \"borea\"\naddress = \"192.0.2.3\"").unwrap();
    assert!(keys.make(&[moved]).await.unwrap_err().contains("cannot read the number of"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "not a certificate");
    let left = fs::read_dir(home.path().join(".haldir/mesh")).unwrap();
    assert!(!left.filter_map(Result::ok).any(|f| f.file_name().to_string_lossy().starts_with(".serial")));
}

fn home_with_haldir(bin: std::path::PathBuf) -> tempfile::TempDir {
    let home = temp_dir();
    let programs = home.path().join(".haldir/bin");
    fs::create_dir_all(&programs).unwrap();
    std::os::unix::fs::symlink(fs::canonicalize(bin).unwrap(), programs.join("haldir")).unwrap();
    home
}

/// It is the only place that knows which certificates must be refused.
#[tokio::test]
async fn a_list_of_members_that_cannot_be_read_is_never_replaced() {
    let Some(bin) = haldir_bin() else { return };
    let home = home_with_haldir(bin);
    let keys = Keys::new(home.path());
    keys.make(&[member("192.0.2.1")]).await.unwrap();
    let list = home.path().join(".haldir/mesh/members.json");
    fs::write(&list, "{ \"issued\": ").unwrap();
    for why in [
        keys.make(&[member("192.0.2.2")]).await.unwrap_err(),
        keys.retire("aurora").await.unwrap_err(),
        keys.serials("aurora").await.unwrap_err(),
    ] {
        assert!(why.contains("members.json"), "{why}");
    }
    assert_eq!(fs::read_to_string(&list).unwrap(), "{ \"issued\": ");
}

/// Haldir writes one file after the other, and can be stopped between two of them.
#[tokio::test]
async fn an_authority_that_was_made_halfway_is_made_again() {
    let Some(bin) = haldir_bin() else { return };
    let home = home_with_haldir(bin);
    let keys = Keys::new(home.path());
    let mesh = home.path().join(".haldir/mesh");
    keys.make(&[member("192.0.2.1")]).await.unwrap();
    let first = keys.authority();
    // As it is on disk when that happens: nobody was written down as a member yet.
    for missing in ["members.json", "haldir-peer.key"] {
        fs::remove_file(mesh.join(missing)).unwrap();
    }
    keys.make(&[member("192.0.2.1")]).await.unwrap();
    assert!(keys.papers("aurora").is_ok());
    assert_eq!(fs::read_to_string(mesh.join("peer-ca.crt.unfinished")).ok(), first, "it could be somebody's");
    // Once somebody has a certificate, the authority behind it is never replaced.
    let authority = keys.authority();
    fs::remove_file(mesh.join("haldir-peer.key")).unwrap();
    let _ = keys.make(&[member("192.0.2.2")]).await;
    assert_eq!(keys.authority(), authority);
}

#[tokio::test]
async fn two_dashboards_make_certificates_in_turns() {
    let Some(bin) = haldir_bin() else { return };
    let home = home_with_haldir(bin);
    let (one, other) = (Keys::new(home.path()), Keys::new(home.path()));
    let borea = [toml::from_str("node = \"borea\"\naddress = \"192.0.2.2\"").unwrap()];
    let aurora = [member("192.0.2.1")];
    let (a, b) = tokio::join!(one.make(&aurora), other.make(&borea));
    a.unwrap();
    b.unwrap();
    assert_eq!((one.addresses("aurora").len(), one.addresses("borea").len()), (1, 1));
}
