//! A private directory for the sockets of one running dashboard. A dashboard that was killed
//! leaves its directory and its ssh connections behind; the next one cleans them up.

use std::fs::{self, DirBuilder, File, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::shell::client;

/// macOS accepts 104 bytes for a socket path. While it opens the control socket, ssh adds 17
/// to the name.
const MAX_SOCKET: usize = 100 - 17;
/// `/01234567/9999.ctl`
const NAME: usize = 18;

pub struct RunDir {
    path: PathBuf,
    /// Held as long as this process lives, however it ends.
    _lock: File,
}

impl RunDir {
    /// Uses `~/.haldir/run`, or a directory in `/tmp` when the home directory has a long name.
    pub async fn open(home: &Path) -> io::Result<Self> {
        let owner = fs::metadata(home)?.uid();
        let mut base = home.join(".haldir/run");
        if base.as_os_str().len() + NAME > MAX_SOCKET {
            base = PathBuf::from(format!("/tmp/haldir-dashboard-{owner}"));
        }
        let named = |err: io::Error| io::Error::new(err.kind(), format!("{}: {err}", base.display()));
        Self::within(&base, owner).await.map_err(named)
    }

    async fn within(base: &Path, owner: u32) -> io::Result<Self> {
        private(base, owner)?;
        // Between creating a directory and locking it, another dashboard could take it for a
        // leftover. This lock makes them take turns.
        let turn = File::create(base.join("lock"))?;
        turn.lock()?;
        for entry in fs::read_dir(base)?.flatten().filter(|e| e.path().is_dir()) {
            clean_leftover(&entry.path()).await;
        }
        let path = base.join(unique()?);
        DirBuilder::new().mode(0o700).create(&path)?;
        let lock = File::create(path.join("lock"))?;
        lock.lock()?;
        Ok(Self { path, _lock: lock })
    }

    /// Names for the sockets of one connection. Each connection gets new ones, so what is left
    /// of the previous one cannot be mistaken for it.
    pub fn socket(&self, number: usize, kind: &str) -> PathBuf {
        self.path.join(format!("{}.{kind}", number % 10_000))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn unique() -> io::Result<String> {
    let mut bytes = [0_u8; 4];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(format!("{:08x}", u32::from_ne_bytes(bytes)))
}

/// Creates the directory, or checks that nobody else could have put something in it.
fn private(path: &Path, owner: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(path) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        other => return other,
    }
    let found = fs::symlink_metadata(path)?;
    if !found.is_dir() || found.uid() != owner {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "it belongs to someone else"));
    }
    fs::set_permissions(path, Permissions::from_mode(0o700))
}

/// Ends the connections of a dashboard that is gone, which is known by its lock being free.
async fn clean_leftover(dir: &Path) {
    let free = match File::open(dir.join("lock")) {
        Ok(lock) => lock.try_lock().is_ok(),
        Err(err) => err.kind() == io::ErrorKind::NotFound,
    };
    if !free {
        return;
    }
    let sockets = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    for control in sockets.filter(|p| p.extension().is_some_and(|e| e == "ctl")) {
        let mut command = client(&control);
        command.args(["-O", "exit", "haldir-node"]).kill_on_drop(true);
        let _ = tokio::time::timeout(Duration::from_secs(3), command.output()).await;
    }
    let _ = fs::remove_dir_all(dir);
}
