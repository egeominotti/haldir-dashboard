//! Puts Tetragon on a node that has none, and takes away the one that came from here. The files are
//! those of its own installer, out of the archive its authors publish. What fails leaves nothing.

use std::time::Duration;

use super::act::Ended;
use super::job::BUSY;
use super::kernel::{FILE, NO, SETTING, START, lock};
use super::remote::Remote;
use super::shell::LIMITED;
use super::trouble::{AWAY, Trouble, again};
use crate::actions::Status;

/// Tried with this dashboard. A newer one comes with a newer dashboard, together with its sums.
pub const VERSION: &str = "1.8.0";
/// What `uname -m` says, what the archive is called, and its SHA-256.
const ARCHIVES: [(&str, &str, &str); 2] = [
    ("x86_64", "amd64", "e88691c5f05a2a61aba58974a080603050b924c7f13ecc06f3d05172feb05f59"),
    ("aarch64", "arm64", "f894ff7fc0fe1d7c778bee183fd6710b4b70fc3269ce06994e8637c485c1f2af"),
];
/// Megabytes for the archive and what is in it.
const ROOM: u64 = 500;
/// Megabytes of memory below which a person should know.
const TIGHT: u64 = 400;
/// The archive is 90 MB, and a node can have a slow line.
const LONG: Duration = Duration::from_secs(900);
/// Says that Tetragon came from here. It goes in first and out last. At the end of an installation
/// it also gets the size and the time of what was installed, so one that was interrupted is
/// recognized, and so is a program that somebody put in its place.
const MARK: &str = "/usr/local/lib/tetragon/.haldir-dashboard";
/// `came` says `whole` for a Tetragon from here, `half` for a part of it, `changed` for one that is
/// not as it was installed, and nothing for one of somebody else. `unpin` takes away what a Tetragon
/// that died left in the kernel: it goes on working there, and stopping programs. It needs `setting`.
/// Anybody can call a program `tetragon`, but only one of root can load anything.
pub(super) const OURS: &str = r#"L=/usr/local/lib/tetragon U=/usr/lib/systemd/system/tetragon.service
print() { stat -c '%s %Y' /usr/local/bin/tetragon /usr/local/bin/tetra "$U" 2>/dev/null; }
came() {
  [ -f "$L/.haldir-dashboard" ] || return 0
  if [ "$(wc -l < "$L/.haldir-dashboard")" -gt 1 ]; then
    if [ "$(sed 1d "$L/.haldir-dashboard")" = "$(print)" ]; then echo whole; else echo changed; fi
  elif systemctl -q is-enabled tetragon 2>/dev/null; then echo changed; else echo half; fi
}
lives() {
  for q in $(ls -l /proc/[0-9]*/exe 2>/dev/null | sed -n 's|.* /proc/\([0-9]*\)/exe -> .*/tetragon\( (deleted)\)\{0,1\}$|\1|p'); do
    [ "$(awk '/^Uid:/ { print $3 }' "/proc/$q/status" 2>/dev/null)" != 0 ] || return 0
  done
  return 1
}
pinned() {
  b=$(basename "$(setting bpf-dir tetragon)")
  case $b in ''|/|.|..) b=tetragon;; esac
  b=/sys/fs/bpf/$b
  [ -d "$b" ]
}
unpin() { ! pinned || { ! lives && rm -rf "$b" 2>/dev/null; [ ! -e "$b" ]; }; }
"#;

/// What a node has to offer Tetragon.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Room {
    /// Why it cannot be installed.
    pub problem: Option<String>,
    /// Megabytes of free memory, when that is little.
    pub tight: Option<u64>,
    /// There is a log from before, and with it who may read it.
    pub log: bool,
}

impl Remote {
    /// Whether Tetragon can be installed. Nothing changes. With `reach` the node also asks
    /// github.com for the archive.
    pub async fn room_for_tetragon(&self, reach: bool) -> Result<Room, Trouble> {
        let ran = again!(self.away(&room(reach), super::act::LIMIT).await)?;
        if ran.ok() { Ok(read(&ran.text)) } else { Err(ran.reason().into()) }
    }

    pub async fn install_tetragon(&self) -> Result<Ended, Trouble> {
        self.settle(&install(), &asking(IS_IN), LONG).await?;
        Ok((Status::Done, format!("Tetragon {VERSION} is running. Now choose what the kernel watches for.")))
    }

    pub async fn remove_tetragon(&self) -> Result<Ended, Trouble> {
        self.settle(&remove(), &asking(IS_OUT), LONG).await?;
        Ok((Status::Done, "Tetragon is gone.".into()))
    }
}

/// `$url` and `$sum` for the processor of the node. Both stay empty when there is no archive for it.
fn archive() -> String {
    let cases = ARCHIVES.map(|(machine, name, sum)| {
        format!(
            "{machine}) sum={sum} url=https://github.com/cilium/tetragon/releases/download/v{VERSION}/tetragon-v{VERSION}-{name}.tar.gz;; "
        )
    });
    format!("url= sum=\ncase $(uname -m) in {}esac\n", cases.concat())
}

/// How it ended, for who lost the connection. What failed has taken its mark away again.
const IS_IN: &str = r#"[ "$(came)" = whole ]"#;
const IS_OUT: &str = r#"[ ! -e "$L" ] && [ ! -e "$U" ] && ! pinned"#;

fn room(reach: bool) -> String {
    let ask = if reach {
        "if command -v curl >/dev/null; then curl -fsSLI --max-time 20 -o /dev/null \"$url\"; else wget -q --spider -T 20 -t 1 \"$url\"; fi 2>/dev/null || echo github=no\n"
    } else {
        ""
    };
    format!(
        r#"{SETTING}{OURS}{archive}[ -n "$url" ] || echo "machine=$(uname -m)"
[ -e /sys/kernel/btf/vmlinux ] || echo types=no
! systemd-detect-virt -q --container || echo container=yes
! grep -qF '[confidentiality]' /sys/kernel/security/lockdown 2>/dev/null || echo locked=yes
if [ "$(came)" != half ]; then
  ! lives || echo runs=yes
  for f in "$L" "$U" /usr/local/bin/tetragon /usr/local/bin/tetra; do [ ! -e "$f" ] || echo "there=$f"; done
fi
[ -w /usr/local ] && [ -w "$(dirname "$U")" ] || echo closed=yes
echo "disk=$(df -Pm /usr/local | awk 'NR == 2 {{ print $4 }}')"
echo "memory=$(awk '/^MemAvailable/ {{ print int($2 / 1024) }}' /proc/meminfo)"
for c in sha256sum tar gzip; do command -v $c >/dev/null || echo "lacks=$c"; done
command -v curl >/dev/null || command -v wget >/dev/null || echo lacks=curl
[ ! -e /var/log/tetragon ] || echo log=yes
[ -n "$url" ] || exit 0
{ask}exit 0"#,
        archive = archive(),
    )
}

fn read(said: &str) -> Room {
    let one = |key: &str| {
        let found = said.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
        found.map(str::trim).filter(|v| !v.is_empty()).map(|v| crate::parse::clean(v, 100))
    };
    let number = |key: &str| one(key).and_then(|v| v.parse::<u64>().ok());
    let problem = if one("container").is_some() {
        Some("This server is a container, and shares its kernel with others. Tetragon belongs on the server around it.".into())
    } else if let Some(machine) = one("machine") {
        Some(format!("There is no Tetragon for the processor of this server ({machine})."))
    } else if one("types").is_some() {
        Some("The kernel of this server does not describe itself (/sys/kernel/btf/vmlinux is missing), and Tetragon needs that. A newer kernel has it.".into())
    } else if one("locked").is_some() {
        Some(
            "The kernel of this server is locked (`lockdown=confidentiality`), so nothing can watch it."
                .into(),
        )
    } else if one("runs").is_some() {
        Some("Tetragon already runs here, but not as the service `tetragon`. The dashboard cannot use it that way.".into())
    } else if let Some(path) = one("there") {
        Some(format!(
            "There are files of a Tetragon here already, such as {path}, but no service `tetragon`. Take them away first."
        ))
    } else if one("closed").is_some() {
        Some("Nothing can be written in /usr on this server.".into())
    } else if let Some(command) = one("lacks") {
        Some(format!("The command `{command}` is missing on this server."))
    } else if let Some(disk) = number("disk").filter(|disk| *disk < ROOM) {
        Some(format!("It needs {ROOM} MB in /usr/local, and only {disk} MB are free."))
    } else {
        one("github")
            .map(|_| "The node cannot reach github.com, where Tetragon is. Install it there by hand.".into())
    };
    Room { problem, tight: number("memory").filter(|memory| *memory < TIGHT), log: one("log").is_some() }
}

/// `clean` takes away what came from here. `$w` is a private directory on the same disk. An empty mark
/// says that only a part is left, so what stops halfway can be done again. It needs no space.
fn common() -> String {
    format!(
        r#"umask 022
trap '' HUP PIPE
{LIMITED}fail() {{ echo "error: $1" >&2; exit 1; }}
{lock}{SETTING}[ -z "$late" ] || [ ! -e "$late" ] || fail 'this came too late'
{OURS}answers() {{ limited 30 tetra tracingpolicy list >/dev/null 2>&1; }}
clean() {{
  systemctl disable --now --quiet tetragon 2>/dev/null
  true 2>/dev/null > "$L/.haldir-dashboard"
  rm -f "$U" /usr/local/bin/tetragon /usr/local/bin/tetra 2>/dev/null && mv "$L" "$w/old" || return 1
  systemctl daemon-reload
  systemctl reset-failed tetragon 2>/dev/null
  if ! mountpoint -q /run/tetragon/cgroup2 || umount /run/tetragon/cgroup2; then rm -rf /run/tetragon; fi
  unpin
}}
mkdir -p /usr/local/lib && rm -rf /usr/local/lib/.haldir-dashboard.??????
w=$(mktemp -d /usr/local/lib/.haldir-dashboard.XXXXXX) || fail 'nothing can be written in /usr/local'
trap 'rm -rf "$w"' EXIT
"#,
        lock = lock("", 20, "fail 'someone else is changing this node'"),
    )
}

fn install() -> String {
    format!(
        r#"{common}{archive}{start}[ -n "$url" ] || fail 'there is no Tetragon for this processor'
case $(systemctl show tetragon -p LoadState) in *masked) fail 'the service `tetragon` is blocked here. Nothing was changed';; esac
h=$(came)
[ "$h" != whole ] || fail 'Tetragon is already there'
[ "$h" = half ] || for f in "$L" "$U" /usr/local/bin/tetragon /usr/local/bin/tetra; do
  [ ! -e "$f" ] || fail "$f is already there. Nothing was changed"
done
[ ! -f "$(setting tracing-policy-dir "$e/tetragon.tp.d")/{FILE}" ] || fail 'a policy from here is still there. Take it away first'
if command -v curl >/dev/null; then curl -fsSL --connect-timeout 20 --speed-limit 2000 --speed-time 60 --max-time 780 -o "$w/a" "$url"; else wget -q -T 60 -t 2 -O "$w/a" "$url"; fi 2>/dev/null
case $?-$(command -v curl) in
  0-*) ;;
  23-?*|3-) fail 'the disk is full. Nothing was installed';;
  *) fail 'Tetragon could not be downloaded from github.com. Nothing was installed';;
esac
[ "$(sha256sum < "$w/a" | cut -d ' ' -f 1)" = "$sum" ] || fail 'what came from github.com is not the archive this dashboard knows. Nothing was installed'
tar -xzf "$w/a" -C "$w" --no-same-owner --strip-components 1 2>/dev/null || fail 'the archive cannot be unpacked: the disk may be full. Nothing was installed'
rm -f "$w/a"
[ "$h" != half ] || clean || fail 'what is left of an earlier try cannot be taken away'
n=$w/usr/local logs=
[ -e /var/log/tetragon ] || logs=new
: > "$w/added"
undo() {{
  left=
  [ ! -f {MARK} ] || clean || left=yes
  while IFS= read -r f; do rm -f "$f"; done < "$w/added"
  rm -rf "$e"/.haldir-dashboard.??????
  rmdir "$e/tetragon.conf.d" "$e/tetragon.tp.d" "$e" 2>/dev/null
  [ -z "$logs" ] || rm -rf /var/log/tetragon
  [ -z "$left" ]
}}
# Why it failed is said last, when it is known what is left.
wrong=
fail() {{ wrong=$1; exit 1; }}
ended() {{
  [ -z "$ok" ] || return
  if undo; then
    left='Everything was taken away again'
    [ "$h" != half ] || left='What it put there was taken away again. An earlier try may have left something in /etc/tetragon and /var/log/tetragon'
  else left='Not all of it could be taken away again, and what it loaded may still work in the kernel'; fi
  [ -z "$wrong" ] || echo "error: $wrong. $left" >&2
}}
trap 'ended; rm -rf "$w"' EXIT
ok=
echo {VERSION} > "$n/lib/tetragon/$(basename {MARK})" && mkdir -p /usr/local/bin && mv "$n/lib/tetragon" "$L" &&
  mv "$n/bin/tetragon" "$n/bin/tetra" /usr/local/bin/ && cp "$L/systemd/tetragon.service" "$U" &&
  mkdir -p "$e/tetragon.conf.d" "$e/tetragon.tp.d" || fail 'the files cannot be written'
# First whole on the disk, then in their place: half a setting would be taken for one of somebody else.
rm -rf "$e"/.haldir-dashboard.??????
s=$(mktemp -d "$e/.haldir-dashboard.XXXXXX") && cp "$L"/tetragon.conf.d/* "$s/" ||
  fail 'the settings cannot be written'
# Without this one it listens on port 6789, for everybody.
: > "$s/health-server-address"
sync
for f in "$s"/*; do
  t=$e/tetragon.conf.d/$(basename "$f")
  [ ! -e "$t" ] || continue
  echo "$t" >> "$w/added" && mv "$f" "$t" || fail 'the settings cannot be written'
done
rm -rf "$s"
! command -v restorecon >/dev/null || restorecon -R "$L" "$U" "$e" /usr/local/bin/tetragon /usr/local/bin/tetra 2>/dev/null
systemctl daemon-reload
start '' || fail "$why"
{{ echo {VERSION}; print; }} > "$w/mark" && sync && mv "$w/mark" {MARK} || fail 'the disk is full'
systemctl enable --quiet tetragon 2>/dev/null || fail 'Tetragon would not start with the server'
ok=1
exit 0"#,
        common = common(),
        archive = archive(),
        start = START.replace("did not start again", "did not start"),
    )
}

/// Its settings go too, when they are only those from here.
fn remove() -> String {
    format!(
        r#"{common}[ -e "$U" ] || [ -e "$L" ] || fail 'it is not there any more'
case $(came) in
  whole|half) ;;
  changed) fail 'this Tetragon was changed since it came from here, so it stays';;
  *) fail 'this Tetragon did not come from here, so it stays';;
esac
[ ! -f "$(setting tracing-policy-dir "$e/tetragon.tp.d")/{FILE}" ] || fail 'the policy from here is still loaded. Take it away first'
if ! clean; then
  [ ! -e "$L" ] || fail 'the files of Tetragon cannot be taken away'
  fail 'the files are gone, but what Tetragon loaded still works in the kernel, until the server starts again'
fi
[ -d "$e" ] || exit 0
rm -rf "$e"/.haldir-dashboard.??????
[ -z "$(find "$e" ! -type d ! -path "$e/tetragon.conf.d/*" | head -n 1)" ] || exit 0
for f in "$e"/tetragon.conf.d/*; do
  case $(basename "$f") in
    export-file-perm) [ "$(cat "$f")" = 640 ];;
    health-server-address) [ ! -s "$f" ];;
    *) cmp -s "$f" "$w/old/tetragon.conf.d/$(basename "$f")";;
  esac || exit 0
done
rm -rf "$e"
exit 0"#,
        common = common(),
    )
}

fn asking(what: &str) -> String {
    format!(
        "{lock}{SETTING}{OURS}{{ {what}; }} || {{ (: > \"$late\") 2>/dev/null || exit {BUSY}; exit {NO}; }}",
        lock = lock("-s", 10, &format!("exit {BUSY}")),
    )
}

#[cfg(test)]
pub(super) mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn the_scripts_are_valid() {
        for script in [room(true), room(false), install(), remove(), asking(IS_IN), asking(IS_OUT)] {
            let ran = Command::new("sh").args(["-n", "-c", &script]).output().unwrap();
            assert!(ran.status.success(), "{}\n{script}", String::from_utf8_lossy(&ran.stderr));
        }
        assert!(!install().contains("start again"), "it was never started before");
        assert!(room(true).contains("github=no") && !room(false).contains("curl -f"), "a look asks nobody");
    }

    #[test]
    fn what_stands_in_the_way_is_said() {
        let fine = "disk=8000\nmemory=1500\n";
        assert_eq!(read(fine), Room::default());
        let why = |more: &str| read(&format!("{more}\n{fine}")).problem.unwrap_or_default();
        assert!(why("container=yes").contains("container"));
        assert!(why("machine=riscv64").contains("(riscv64)"));
        assert!(why("types=no").contains("/sys/kernel/btf/vmlinux"));
        assert!(why("locked=yes").contains("locked"));
        assert!(why("runs=yes").contains("already runs"));
        assert!(why("there=/usr/local/bin/tetra").contains("/usr/local/bin/tetra"));
        assert!(why("closed=yes").contains("/usr"));
        assert!(why("lacks=tar").contains("`tar`"));
        assert!(why("github=no").contains("github.com"));
        assert!(read("disk=120\nmemory=900").problem.unwrap().contains("only 120 MB"));
        assert_eq!(read("disk=900\nmemory=200"), Room { tight: Some(200), ..Room::default() });
        assert!(read("log=yes").log && !read(fine).log);
    }

    /// A server in a directory, with programs that only pretend.
    pub struct Server(pub std::path::PathBuf);

    impl Server {
        pub fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("haldir-tetragon-{name}-{}", std::process::id()));
            let server = Self(root);
            let _ = std::fs::remove_dir_all(&server.0);
            for dir in
                ["fake", "run", "usr/lib/systemd/system", "usr/local/lib", "etc", "var/log", "in/t/usr/local"]
            {
                std::fs::create_dir_all(server.0.join(dir)).unwrap();
            }
            let at = server.0.display();
            // Says what a real one would, and writes down what it was told.
            server.program("systemctl", &format!(
                "cd {at}; echo \"$*\" >> calls\n\
                 case \"$*\" in\n\
                 'show tetragon -p LoadState') if [ -e masked ]; then echo LoadState=masked; else echo LoadState=loaded; fi;;\n\
                 restart*) [ ! -e broken ] || exit 1; mkdir -p var/log/tetragon run/tetragon/cgroup2 sys/fs/bpf/tetragon; : > active;;\n\
                 enable*) [ ! -e unable ] || exit 1; : > enabled;;\n\
                 disable*) rm -f enabled active;;\n\
                 *is-enabled*) [ -e enabled ];;\n\
                 *is-active*) [ -e active ];;\n\
                 esac"
            ));
            if cfg!(target_os = "macos") {
                server.program("stat", "shift 2; exec /usr/bin/stat -f '%z %m' \"$@\"");
            }
            server.program("mountpoint", &format!("[ -d {at}/run/tetragon/cgroup2 ]"));
            server.program("umount", &format!("echo umount >> {at}/calls; rmdir {at}/run/tetragon/cgroup2"));
            server.runs("0", "/usr/local/bin/tetragon");
            server
                .program("curl", &format!("while [ \"$1\" != -o ]; do shift; done; cp {at}/archive \"$2\""));
            for quiet in ["flock", "journalctl", "restorecon", "sync"] {
                server.program(quiet, ":");
            }
            server.sh(&format!(
                "cd {at}/in/t/usr/local && mkdir -p bin lib/tetragon/systemd lib/tetragon/tetragon.conf.d && \
                 printf '#!/bin/sh\\n' > bin/tetra && cp bin/tetra bin/tetragon && chmod 755 bin/* && \
                 : > lib/tetragon/systemd/tetragon.service && echo info > lib/tetragon/tetragon.conf.d/log-level && \
                 echo /bpf > lib/tetragon/tetragon.conf.d/bpf-lib && tar -czf {at}/archive -C {at}/in t && rm -rf {at}/in"
            ));
            server
        }

        pub fn program(&self, name: &str, text: &str) {
            use std::os::unix::fs::PermissionsExt;
            let file = self.0.join("fake").join(name);
            std::fs::write(&file, format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        /// What it said when it failed.
        fn sh(&self, script: &str) -> Option<String> {
            let path = format!("{}:{}", self.0.join("fake").display(), std::env::var("PATH").unwrap());
            let ran = Command::new("sh").args(["-c", script]).env("PATH", path).output().unwrap();
            let said = String::from_utf8_lossy(&ran.stderr).into_owned();
            // A person sees the first line, and it has to be the one that was written for them.
            assert!(said.is_empty() || said.starts_with("error: ") && said.lines().count() == 1, "{said}");
            (!ran.status.success()).then_some(said)
        }

        pub fn run(&self, script: &str) -> Option<String> {
            let at = self.0.display();
            let sum = Command::new("sha256sum").arg(self.0.join("archive")).output().unwrap().stdout;
            let sum = String::from_utf8(sum).unwrap()[..64].to_owned();
            let mut script = script.replace("$(uname -m)", "x86_64").replace(ARCHIVES[0].2, &sum);
            for dir in [
                "/usr/local",
                "/usr/lib/systemd",
                "/etc/tetragon",
                "/var/log/tetragon",
                "/run/",
                "/sys/fs/bpf",
                "/proc/",
            ] {
                script = script.replace(dir, &format!("{at}{dir}"));
            }
            // What was unpacked has directories of the same name.
            self.sh(&script.replace(&format!("$w{at}/"), "$w/"))
        }

        /// The process of this user is there while `active` is, or for good when it is not the service.
        pub fn runs(&self, user: &str, program: &str) {
            let when = if program.starts_with("/usr/local") { "[ -e active ]" } else { ":" };
            let at = self.0.display();
            self.write("proc/77/status", &format!("Name:\ttetragon\nUid:\t{user}\t{user}\t{user}\t{user}\n"));
            // The link of a program nobody may read belongs to root, whoever runs it.
            let line = format!("lrwxrwxrwx 1 root root 0 Jan 1 00:00 {at}/proc/77/exe -> {program}");
            self.program("ls", &format!("cd {at}; {when} && echo '{line}'"));
        }

        fn files(&self) -> Vec<String> {
            let script = "find etc usr var enabled -type f 2>/dev/null | sort";
            let ran = Command::new("sh").args(["-c", script]).current_dir(&self.0).output().unwrap();
            String::from_utf8(ran.stdout).unwrap().lines().map(str::to_owned).collect()
        }

        pub fn write(&self, file: &str, text: &str) {
            let file = self.0.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_goes_in_comes_out_again() {
        let server = Server::new("round");
        assert!(server.run(&asking(IS_IN)).is_some() && server.run(&asking(IS_OUT)).is_none());
        assert_eq!(server.run(&install()), None);
        let files = server.files();
        assert!(files.contains(&"enabled".to_owned()) && files.contains(&MARK[1..].to_owned()), "{files:?}");
        let calls = std::fs::read_to_string(server.0.join("calls")).unwrap();
        assert!(calls.find("restart").unwrap() < calls.find("enable ").unwrap(), "first it has to work");
        let port = server.0.join("etc/tetragon/tetragon.conf.d/health-server-address");
        assert_eq!(std::fs::read_to_string(port).unwrap(), "", "it would listen for everybody");
        assert!(server.run(&install()).unwrap().contains("already there"));
        assert_eq!(server.files(), files, "a second order changes nothing");
        assert!(server.run(&asking(IS_IN)).is_none() && server.run(&asking(IS_OUT)).is_some());

        server.write("etc/tetragon/tetragon.tp.d/haldir-dashboard.yaml", "");
        assert!(server.run(&remove()).unwrap().contains("Take it away first"));
        std::fs::remove_file(server.0.join("etc/tetragon/tetragon.tp.d/haldir-dashboard.yaml")).unwrap();
        assert_eq!(server.run(&remove()), None);
        assert_eq!(server.files(), [""; 0]);
        for left in ["active", "run/tetragon", "sys/fs/bpf/tetragon"] {
            assert!(!server.0.join(left).exists(), "{left}");
        }
        assert!(std::fs::read_to_string(server.0.join("calls")).unwrap().contains("umount"));
        assert!(server.run(&asking(IS_IN)).is_some() && server.run(&asking(IS_OUT)).is_none());
        assert!(server.run(&remove()).unwrap().contains("not there any more"));
    }

    #[test]
    fn an_order_that_comes_too_late_does_nothing() {
        let server = Server::new("late");
        server.write("run/not-1", "");
        for script in [install(), remove()] {
            let said = server.run(&format!("late=/run/not-1\n{script}")).unwrap();
            assert!(said.contains("came too late"), "{said}");
        }
        assert_eq!(server.files(), [""; 0]);
    }

    /// It goes on ending programs, although nobody is there who could be asked.
    #[test]
    fn what_a_dead_tetragon_left_in_the_kernel_goes_too() {
        let server = Server::new("dead");
        assert_eq!(server.run(&install()), None);
        std::fs::remove_file(server.0.join("active")).unwrap();
        assert_eq!(server.run(&remove()), None);
        assert!(!server.0.join("sys/fs/bpf/tetragon").exists());
        server.write("sys/fs/bpf/tetragon/policy", "");
        assert!(server.run(&asking(IS_OUT)).is_some(), "it is not gone");

        assert_eq!(server.run(&install()), None);
        server.runs("0", "/usr/bin/tetragon");
        assert!(server.run(&remove()).unwrap().contains("still works in the kernel"));
    }

    #[test]
    fn it_is_not_in_when_it_would_not_start_with_the_server() {
        let server = Server::new("unable");
        server.write("unable", "");
        assert!(server.run(&install()).unwrap().contains("would not start with the server"));
        assert_eq!(server.files(), [""; 0]);
        assert!(!server.0.join("var/log/tetragon").exists() && !server.0.join("active").exists());
    }

    #[test]
    fn what_could_not_be_taken_away_is_not_called_gone() {
        let server = Server::new("stays");
        server.write("unable", "");
        assert!(server.run(&install()).unwrap().contains("Everything was taken away again"));
        // What a try that was cut off has left there is not known to the next one.
        server.write(&MARK[1..], VERSION);
        assert!(server.run(&install()).unwrap().contains("An earlier try may have left something"));
        server.program("rm", "case \"$*\" in *sys/fs/bpf*) exit 1;; esac; exec /bin/rm \"$@\"");
        let said = server.run(&install()).unwrap();
        assert!(said.contains("Not all of it could be taken away again"), "{said}");
        assert!(!said.contains("Everything was"), "{said}");
    }

    #[test]
    fn one_that_was_updated_by_hand_is_not_ours() {
        let server = Server::new("updated");
        assert_eq!(server.run(&install()), None);
        server.write("usr/local/bin/tetragon", "a newer one");
        let before = server.files();
        assert!(server.run(&remove()).unwrap().contains("was changed since"));
        assert!(server.run(&install()).unwrap().contains("is already there"));
        assert_eq!(server.files(), before);

        // Its unit counts too, and so does one that somebody finished by hand.
        let server = Server::new("unit");
        assert_eq!(server.run(&install()), None);
        server.write("usr/lib/systemd/system/tetragon.service", "another");
        assert!(server.run(&remove()).unwrap().contains("was changed since"));
        server.write(&MARK[1..], &format!("{VERSION}\n"));
        assert!(server.run(&remove()).unwrap().contains("was changed since"));
    }

    #[test]
    fn a_policy_that_is_still_there_does_not_begin_to_work_by_itself() {
        let server = Server::new("policy");
        server.write("etc/tetragon/tetragon.tp.d/haldir-dashboard.yaml", "");
        assert!(server.run(&install()).unwrap().contains("Take it away first"));
        std::fs::remove_dir_all(server.0.join("etc/tetragon")).unwrap();
        server.write("masked", "");
        assert!(server.run(&install()).unwrap().contains("blocked"));
        assert_eq!(server.files(), [""; 0]);
    }

    #[test]
    fn what_belongs_to_somebody_else_stays() {
        let server = Server::new("theirs");
        server.write("etc/tetragon/tetragon.conf.d/log-level", "debug");
        server.write("broken", "");
        let before = server.files();
        assert!(server.run(&install()).unwrap().contains("did not start. "));
        assert_eq!(server.files(), before, "what failed leaves nothing");
        std::fs::remove_file(server.0.join("broken")).unwrap();
        assert_eq!(server.run(&install()), None);
        let level = server.0.join("etc/tetragon/tetragon.conf.d/log-level");
        assert_eq!(std::fs::read_to_string(&level).unwrap(), "debug");
        assert_eq!(server.run(&remove()), None);
        assert_eq!(std::fs::read_to_string(&level).unwrap(), "debug");

        // One that was not installed from here is neither replaced nor removed.
        server.write("usr/local/bin/tetra", "theirs");
        server.write("usr/lib/systemd/system/tetragon.service", "theirs");
        let before = server.files();
        assert!(server.run(&install()).unwrap().contains("is already there"));
        assert!(server.run(&remove()).unwrap().contains("did not come from here"));
        assert_eq!(server.files(), before);
    }

    #[test]
    fn only_the_known_archive_goes_in() {
        let server = Server::new("other");
        let script = install();
        server.program("curl", "while [ \"$1\" != -o ]; do shift; done; echo other > \"$2\"");
        assert!(server.run(&script).unwrap().contains("not the archive this dashboard knows"));
        server.program("curl", "exit 23");
        assert!(server.run(&script).unwrap().contains("the disk is full"));
        server.program("curl", "exit 6");
        assert!(server.run(&script).unwrap().contains("could not be downloaded"));
        assert_eq!(server.files(), [""; 0]);
    }

    #[test]
    fn an_interrupted_installation_can_be_repeated() {
        let server = Server::new("half");
        server.write(&MARK[1..], VERSION);
        server.write("usr/local/bin/tetra", "half");
        server.write("usr/local/lib/.haldir-dashboard.abcdef/a", "half");
        // What is there goes only when the new one is ready.
        let curl = std::fs::read(server.0.join("fake/curl")).unwrap();
        server.program("curl", "exit 6");
        assert!(server.run(&install()).is_some() && server.0.join("usr/local/bin/tetra").exists());
        std::fs::write(server.0.join("fake/curl"), curl).unwrap();
        assert_eq!(server.run(&install()), None);
        let files = server.files();
        assert!(files.contains(&"enabled".to_owned()), "{files:?}");
        assert!(!files.iter().any(|f| f.contains(".haldir-dashboard.")), "{files:?}");
    }

    /// The server went down, or a file could not be deleted: it can be done again.
    #[test]
    fn an_interrupted_removal_can_be_repeated() {
        for (program, real) in [("rm", "/bin/rm"), ("mv", "/bin/mv")] {
            let server = Server::new(&format!("cut-{program}"));
            assert_eq!(server.run(&install()), None);
            // Ends the script in the middle, as a power cut does.
            let cut = "case \"$*\" in *usr/local/bin/tetra|*lib/tetragon\\ *) kill -9 $PPID; exit 1;; esac";
            server.program(program, &format!("{cut}; exec {real} \"$@\""));
            assert!(server.run(&remove()).is_some());
            std::fs::remove_file(server.0.join("fake").join(program)).unwrap();
            assert_eq!(server.run(&remove()), None, "{program}");
            assert_eq!(server.files(), [""; 0]);
        }

        let server = Server::new("kept");
        assert_eq!(server.run(&install()), None);
        server.program(
            "rm",
            "case \"$*\" in *usr/local/bin/tetra) /bin/rm \"$2\" \"$3\"; exit 1;; esac; exec /bin/rm \"$@\"",
        );
        let said = server.run(&remove()).unwrap();
        assert!(said.contains("cannot be taken away"), "{said}");
        std::fs::remove_file(server.0.join("fake/rm")).unwrap();
        assert_eq!(server.run(&remove()), None);
        assert_eq!(server.files(), [""; 0]);
    }

    #[test]
    fn every_archive_has_a_sum() {
        for (machine, name, sum) in ARCHIVES {
            assert!(sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(archive().contains(&format!("{machine}) sum={sum} ")));
            assert!(archive().contains(&format!("-{name}.tar.gz;;")));
        }
    }
}
