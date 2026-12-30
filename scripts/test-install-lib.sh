# shellcheck shell=sh
# shellcheck disable=SC2015 # `test && ok || bad` is safe: ok always succeeds.
# shellcheck disable=SC2034,SC2154 # Shared with test-install.sh, which sets root and shell.
# Helpers for test-install.sh: temporary homes, made-up releases, a local server, stand-in programs.

work=$(mktemp -d "${TMPDIR:-/tmp}/haldir-dashboard-test.XXXXXX")
server=
app=
sudo_user=
failed=0
count=0
out=$work/out
www=$work/www
system_path=/usr/bin:/bin:/usr/sbin:/sbin
targets='aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl'

cleanup() {
    [ -z "$app" ] || kill "$app" 2>/dev/null || :
    [ -z "$server" ] || kill "$server" 2>/dev/null || :
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

ok() { printf '  ok    %s\n' "$1"; }
bad() {
    printf '  FAIL  %s\n' "$1"
    sed 's/^/        | /' "$out"
    failed=$((failed + 1))
}

sha256() {
    if command -v sha256sum >/dev/null; then sha256sum "$@"; else shasum -a 256 "$@"; fi
}

# --- A home directory per case, and the installer run inside it ---

new_home() {
    count=$((count + 1))
    home="$work/home $count"
    bin="$home/.haldir/bin/haldir-dashboard"
    path=$system_path
    mkdir "$home"
}

# Piped, as people run it, with nothing inherited from the real environment.
install() {
    # shellcheck disable=SC2086 # "busybox sh" is two words.
    command cat "$root/install.sh" |
        env -i HOME="$home" PATH="$path" HALDIR_DASHBOARD_BASE="$base" ${sudo_user:+SUDO_USER="$sudo_user"} \
            $shell -s -- "$@" >"$out" 2>&1
}

version_is() { [ "$("$bin" --version 2>&1)" = "haldir-dashboard $1" ]; }
says() { grep -qF -- "$1" "$out"; }
home_is_empty() { [ -z "$(command ls -A "$home")" ]; }
# Only the program itself: no temporary directory, no half-written file.
bin_is_clean() { [ "$(command ls -A "$home/.haldir/bin")" = haldir-dashboard ]; }

installs() {
    name=$1
    want=$2
    shift 2
    install "$@" && version_is "$want" && bin_is_clean && ok "$name" || bad "$name"
}

# Refused twice: on an empty home, which stays empty, and over 0.1.0, which keeps working.
# $1 name, $2 text the message must hold, the rest goes to the installer.
refuses() {
    name=$1
    text=$2
    shift 2
    new_home
    if ! install "$@" && says "$text" && home_is_empty; then ok "$name"; else bad "$name"; fi
    mkdir -p "$home/.haldir/bin"
    command cp "$work/0.1.0" "$bin"
    if ! install "$@" && says "$text" && version_is 0.1.0 && bin_is_clean; then
        ok "$name, old program intact"
    else
        bad "$name, old program intact"
    fi
}

# --- Releases ---

archive() { echo "haldir-dashboard-$1.tar.gz"; }

checksums() { (cd "$1" && sha256 ./*.tar.gz | sed 's|\./||' >SHA256SUMS); }

pack() { # $1 program, $2 release directory
    chmod 755 "$1"
    mkdir -p "$2" "$work/stage"
    command cp "$1" "$work/stage/haldir-dashboard"
    for target in $targets; do
        tar -czf "$2/$(archive "$target")" -C "$work/stage" haldir-dashboard
    done
    checksums "$2"
}

fake() { # $1 version
    printf '#!/bin/sh\necho "haldir-dashboard %s"\n' "$1" >"$work/$1"
    pack "$work/$1" "$www/releases/download/v$1"
}

latest() {
    mkdir -p "$www/releases/latest"
    rm -f "$www/releases/latest/download"
    ln -s "../download/v$1" "$www/releases/latest/download"
}

# A copy of 0.2.0, published as latest, for a case to damage.
damaged() {
    broken=$www/releases/download/v0.2.0-broken
    rm -rf "$broken"
    command cp -R "$www/releases/download/v0.2.0" "$broken"
    latest 0.2.0-broken
}

serve() {
    base=file://$www
    command -v python3 >/dev/null && python3 -c '' 2>/dev/null || return 0
    command cat >"$work/server.py" <<'PY'
import http.server, os, socketserver, sys

LATEST = "/releases/latest/download/"

class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith(LATEST):
            tag = os.path.basename(os.path.realpath("releases/latest/download"))
            self.send_response(302)
            self.send_header("Location", f"/releases/download/{tag}/{self.path[len(LATEST):]}")
            self.end_headers()
        else:
            super().do_GET()

os.chdir(sys.argv[1])
class Server(http.server.ThreadingHTTPServer):
    # The original also asks the network for the name of this computer, which can take a minute.
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]

server = Server(("127.0.0.1", 0), Handler)
with open(sys.argv[2] + ".new", "w") as f:
    f.write(str(server.server_port))
os.rename(sys.argv[2] + ".new", sys.argv[2])
server.serve_forever()
PY
    python3 "$work/server.py" "$www" "$work/port" 2>/dev/null &
    server=$!
    tries=0
    until [ -f "$work/port" ]; do
        tries=$((tries + 1))
        [ "$tries" -lt 100 ] || { echo "the test server did not start" >&2; exit 1; }
        sleep 0.1
    done
    base=http://127.0.0.1:$(command cat "$work/port")
}

# --- Stand-ins for system programs, placed first on PATH ---

stand_in() { # $1 name, stdin its body
    mkdir -p "$work/bin $count"
    command cat >"$work/bin $count/$1"
    chmod 755 "$work/bin $count/$1"
    path="$work/bin $count:$system_path"
}

system() { # $1 uname -s, $2 uname -m, $3 1 on an Apple chip
    stand_in uname <<SH
#!/bin/sh
case \$1 in -s) echo $1 ;; -m) echo $2 ;; esac
SH
    stand_in sysctl <<SH
#!/bin/sh
echo ${3:-0}
SH
}
