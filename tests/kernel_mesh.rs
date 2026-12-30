//! Certificates and links of a mesh, made by a real Haldir.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use haldir_dashboard::actions::Status;
use haldir_dashboard::actions::engine::Engine;
use haldir_dashboard::keys::{Keys, Member};
use support::{Dashboard, Haldir, Sshd, configure, haldir_bin, temp_dir};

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

/// An sshd on a server where systemd runs this Haldir, and starts it again in no time.
fn server(dir: &Path, bin: &Path, haldir: &Haldir) -> Sshd {
    let mut sshd = Sshd::start(dir);
    let systemctl = format!(
        "echo x >> {starts}\ncase \"$*\" in\n\
         *ExecStart*) echo LoadState=loaded; echo \"User=$(id -un)\"\n\
           echo 'ExecStart={{ path={bin} ; argv[]={bin} run --config {config} ; }}';;\n\
         show*) echo ActiveState=active; echo SubState=running;;\n\
         esac",
        starts = dir.join("starts").display(),
        bin = bin.display(),
        config = haldir.config.display()
    );
    let sudo = "while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"";
    sshd.programs(&[("systemctl", &systemctl), ("sudo", sudo), ("runuser", "shift 3; exec \"$@\"")]);
    sshd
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

/// The second node of three fails while one is taken out. The first refuses its certificate already, so
/// it must get another one when it comes back.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_was_half_taken_out_can_come_back() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let text = fs::read_to_string(&haldir.config).unwrap();
    let peer = |n: u8| format!("\"https://192.0.2.{n}:9092/_haldir/ingest/peer-sync\"");
    let secret = "peer_secret_env = \"HALDIR_PEER_SECRET\"";
    let urls = format!("[enforce]\n{secret}\npeer_urls = [{}, {}]\n", peer(3), peer(4));
    fs::write(&haldir.config, text.replacen("[enforce]\n", &urls, 1)).unwrap();
    haldir.reload_and_wait();
    let keys = computer(&bin, dir.path());
    let cirrus = member("cirrus", "192.0.2.3");
    keys.make(&[member("aurora", "192.0.2.2"), cirrus.clone()]).await.unwrap();
    let refused = keys.serials("cirrus").await.unwrap().unwrap();

    let _sshd = server(dir.path(), &bin, &haldir);
    configure(dir.path(), "aurora", &haldir);
    // Another name for the same server: what the first step writes, the second one does not expect.
    for (file, name) in [("ssh_config", "Host "), (".haldir/dashboard.toml", "host = \"")] {
        let file = dir.path().join(file);
        let text = fs::read_to_string(&file).unwrap();
        let more = if name == "Host " {
            text.replace("Host aurora", "Host aurora borea")
        } else {
            let node = text.split_once("[[nodes]]").unwrap().1.replace("aurora", "borea");
            format!("{text}[[nodes]]{node}")
        };
        fs::write(&file, more).unwrap();
    }
    let dashboard = Dashboard::open(dir.path()).await;
    let mut nodes = Vec::new();
    for name in ["aurora", "borea"] {
        dashboard.live(name).await;
        nodes.push((name.to_owned(), dashboard.source(name).await));
    }
    let engine = Arc::new(Engine::new(dashboard.fleet.clone(), Some(dir.path())));
    let action = serde_json::json!({"do": "unlink", "node": "cirrus", "address": "192.0.2.3"});
    let plan = engine.prepare(serde_json::from_value(action).unwrap(), nodes).await.unwrap();
    let out = engine.run(plan["id"].as_str().unwrap()).await.unwrap();
    let ends: Vec<_> = out.iter().map(|o| o.status).collect();
    assert_eq!(ends, [Status::Done, Status::Failed], "{out:?}");
    assert!(fs::read_to_string(&haldir.config).unwrap().contains(&refused[0]));

    assert_eq!(keys.retired(), refused, "one node refuses it, so nobody may get it again");
    keys.make(std::slice::from_ref(&cirrus)).await.unwrap();
    assert!(!refused.contains(&keys.serials("cirrus").await.unwrap().unwrap()[0]));
    dashboard.nodes.close().await;
}

/// Everything a node needs, and nothing that others could read.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_gets_its_keys_before_its_configuration() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let keys = computer(&bin, dir.path());
    let shared = dir.path().join("data/haldir-peer.key");
    fs::write(&shared, "of an older mesh").unwrap();
    let _sshd = server(dir.path(), &bin, &haldir);
    configure(dir.path(), "aurora", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("aurora").await;
    let engine = Arc::new(Engine::new(dashboard.fleet.clone(), Some(dir.path())));
    let action = serde_json::json!({"do": "link", "port": support::free_port(), "members": [
        {"node": "aurora", "address": "192.0.2.2"}, {"node": "root@borea", "address": "192.0.2.3"}]});
    let nodes = vec![("aurora".to_owned(), dashboard.source("aurora").await)];
    let plan = engine.prepare(serde_json::from_value(action).unwrap(), nodes).await.unwrap();
    assert!(!dir.path().join("peer-pki").exists(), "nothing happens before a yes");
    let out = engine.run(plan["id"].as_str().unwrap()).await.unwrap();
    assert!(
        out[0].text.starts_with("Its configuration is ready, but it does not reach 192.0.2.3"),
        "{out:?}"
    );

    let papers = keys.papers("aurora").unwrap();
    assert_eq!(fs::read_to_string(&shared).unwrap(), papers.shared);
    assert_eq!(fs::read_to_string(shared.with_extension("key.old")).unwrap(), "of an older mesh");
    assert!(!shared.with_extension("key.new").exists());
    let own = fs::read_dir(dir.path().join("peer-pki")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read_to_string(own.join("node.key")).unwrap(), papers.key);
    for file in [&own.join("node.key"), &shared, &dir.path().join(".haldir/mesh/peer-ca.key")] {
        assert_eq!(fs::metadata(file).unwrap().permissions().mode() & 0o777, 0o600, "{}", file.display());
    }
    let told = fs::read_to_string(dir.path().join(".haldir/dashboard-actions.jsonl")).unwrap();
    let secrets = [papers.shared.trim(), papers.key.lines().nth(1).unwrap()];
    assert!(secrets.iter().all(|secret| !told.contains(secret) && !plan.to_string().contains(secret)));
    dashboard.nodes.close().await;
}
