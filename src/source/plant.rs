//! Puts files with false credentials on a server, for whoever gets in to find. Haldir makes them;
//! the directories are a fixed list, and a file that is already there is never replaced.

use super::act::{Ended, LIMIT};
use super::remote::Remote;
use super::shell::quote;
use super::trouble::Trouble;
use crate::actions::{Place, Status};

/// The names Haldir gives them.
const FILES: [&str; 3] = [".env.production.bak", "database.yml", "id_ed25519_prod.pub"];
const MARK: &str = "#haldir-dashboard-file";

impl Remote {
    /// Whether the files can go there. Nothing changes.
    pub async fn can_plant(&self, place: Place) -> Result<(), Trouble> {
        let ran = self.look(&free(place.dir())).await?;
        if ran.ok() { Ok(()) } else { Err(ran.reason().into()) }
    }

    pub async fn plant(&self, place: Place) -> Result<Ended, Trouble> {
        self.can_plant(place).await?;
        let before = self.canaries("active").await?;
        // Made as the user of Haldir, in a directory of its own: its name makes the values unique.
        // Only the text goes on from there, so that user cannot make root follow a link.
        let at = self.at()?;
        let command = at.haldir(&format!("canary plant --dir \"$t\" --config {}", quote(at.config.as_str())));
        let show: String =
            FILES.iter().map(|f| format!("echo '{MARK}'\ncat \"$t/{f}\" || exit 1\n")).collect();
        let script = format!(
            "t=$(mktemp -d) || exit 1\ntrap 'rm -rf \"$t\"' EXIT\n({command} >/dev/null) || exit 1\n{show}"
        );
        let (run_as, script) = at.as_service(script);
        let ran = self.script(&run_as, &script, LIMIT).await?;
        let texts: Vec<&str> = ran.text.split(MARK).skip(1).map(str::trim).collect();
        let whole = texts.len() == FILES.len() && texts.iter().all(|t| !t.is_empty());
        if !ran.ok() || !whole {
            let why = if ran.ok() { "Haldir did not make the files".to_owned() } else { ran.reason() };
            return Err(self.forget_all_but(&before, why).await);
        }
        // A second try would find the files of the first.
        let ran = self.manage(&write(place.dir(), &texts), LIMIT).await?;
        if !ran.ok() {
            return Err(self.forget_all_but(&before, ran.reason()).await);
        }
        let look = format!("cd {} && ls -d {}", quote(place.dir()), FILES.join(" "));
        if !self.look(&look).await?.ok() {
            return Ok((Status::Unconfirmed, "The files were written, but they are not there.".into()));
        }
        let [env, database, key] = FILES;
        let there = format!(
            "{env}, {database} and {key} are now in {}. Whoever uses what they hold on a site behind Haldir is noticed.",
            place.dir()
        );
        Ok(match self.reload().await {
            Ok(_) => (Status::Done, there),
            Err(why) => (
                Status::Unconfirmed,
                format!("{there} Haldir may not know them yet: {}.", why.text().trim_end_matches('.')),
            ),
        })
    }
}

impl Remote {
    /// Haldir puts the decoys on its list before it makes the files. Without a file they would stay
    /// there for ever.
    async fn forget_all_but(&self, before: &[String], why: String) -> Trouble {
        let new = |ids: Vec<String>| -> Vec<String> {
            ids.into_iter()
                .filter(|id| !before.contains(id) && id.bytes().all(|b| b.is_ascii_hexdigit()))
                .collect()
        };
        for id in self.canaries("active").await.map(new).unwrap_or_default() {
            let _ = self.haldir(&format!("canary revoke --id {id}")).await;
        }
        match self.canaries("active").await.map(new) {
            Ok(left) if left.is_empty() => why.into(),
            _ => format!("{why}. Haldir may have new decoys on its list that are in no file: revoke them")
                .into(),
        }
    }
}

fn free(dir: &str) -> String {
    let dir = quote(dir);
    format!(
        "d={dir}\nif [ -L \"$d\" ]; then echo \"$d is a link\" >&2; exit 1; fi\n\
         p=$d\nwhile [ ! -e \"$p\" ]; do p=$(dirname \"$p\"); done\n\
         if [ ! -d \"$p\" ] || [ ! -w \"$p\" ] || [ ! -x \"$p\" ]; then echo \"this login may not write in $p\" >&2; exit 1; fi\n\
         for f in {}; do\nif [ -e \"$d/$f\" ] || [ -L \"$d/$f\" ]; then echo \"$d/$f is already there\" >&2; exit 1; fi\ndone",
        FILES.join(" ")
    )
}

/// All of them or none. `set -C` neither replaces a file nor follows a link.
fn write(dir: &str, texts: &[&str]) -> String {
    let mut script = format!(
        "{}\numask 022\nmkdir -p \"$d\" || exit 1\nset -C\nmade=\n\
         undo() {{ for f in $made; do rm -f \"$d/$f\"; done; echo \"error: the files cannot be written in $d\" >&2; exit 1; }}\n",
        free(dir)
    );
    for (file, text) in FILES.iter().zip(texts) {
        // On a full disk the file is there, but empty.
        script += &format!(
            "{{ made=\"$made {file}\"; printf '%s\\n' {} 2>/dev/null; }} > \"$d/{file}\" || undo\n",
            quote(text)
        );
    }
    script
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::process::Command;

    use super::*;

    fn sh(script: &str) -> (bool, String) {
        let ran = Command::new("sh").args(["-c", &format!("({script}\n)")]).output().unwrap();
        (ran.status.success(), String::from_utf8_lossy(&ran.stderr).into_owned())
    }

    #[test]
    fn files_are_added_and_never_replaced() {
        let root = std::env::temp_dir().join(format!("haldir-plant-{}", std::process::id()));
        let dir = root.join("it's new");
        let at = dir.to_str().unwrap();
        let texts = ["A=1\nB='$(x)'", "production:\n  a: \"b\"", "ssh-ed25519 AAAA"];
        assert!(sh(&free(at)).0 && !dir.exists());
        assert!(sh(&write(at, &texts)).0);
        assert_eq!(fs::read_to_string(dir.join(FILES[0])).unwrap(), "A=1\nB='$(x)'\n");
        assert_eq!(fs::metadata(dir.join(FILES[1])).unwrap().permissions().mode() & 0o777, 0o644);

        // One that is there stops all of them, and stays as it was.
        fs::remove_file(dir.join(FILES[0])).unwrap();
        fs::write(dir.join(FILES[2]), "mine").unwrap();
        let (ok, why) = sh(&write(at, &texts));
        assert!(!ok && why.contains("is already there"), "{why}");
        assert!(!dir.join(FILES[0]).exists());
        assert_eq!(fs::read_to_string(dir.join(FILES[2])).unwrap(), "mine");

        symlink(&dir, root.join("link")).unwrap();
        assert!(sh(&write(root.join("link").to_str().unwrap(), &texts)).1.contains("is a link"));
        fs::remove_dir_all(root).unwrap();
    }
}
