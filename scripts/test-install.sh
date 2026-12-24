#!/bin/sh
# Tests install.sh against a local server, in temporary home directories.
#
#   scripts/test-install.sh [shell ...]               made-up archives; default shell: sh
#   scripts/test-install.sh --release <dir> <version> the archives about to be published
#
# With python3 the archives are served over HTTP and `latest` redirects, as on GitHub.
# Without it, curl reads them from the directory.
# shellcheck disable=SC2015 # `test && ok || bad` is safe: ok always succeeds.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
work=$(mktemp -d "${TMPDIR:-/tmp}/haldir-dashboard-test.XXXXXX")
server=
app=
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
        env -i HOME="$home" PATH="$path" HALDIR_DASHBOARD_BASE="$base" $shell -s -- "$@" >"$out" 2>&1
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
import http.server, os, sys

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
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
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

# --- Cases ---

test_install() {
    latest 0.1.0
    new_home
    installs "fresh install" 0.1.0
    [ -x "$bin" ] && [ "$(command ls -A "$home")" = .haldir ] && ok "touches only ~/.haldir" || bad "touches only ~/.haldir"
    # shellcheck disable=SC2016 # The printed line is meant to be literal.
    says 'export PATH="$HOME/.haldir/bin:$PATH"' && says "\"$bin\"" &&
        ok "prints the full path and the PATH line" || bad "prints the full path and the PATH line"

    path="$home/.haldir/bin:$system_path"
    installs "second run" 0.1.0
    ! says "export PATH" && ok "no PATH line when it is not needed" || bad "no PATH line when it is not needed"

    ln "$bin" "$work/running"
    latest 0.2.0
    installs "upgrade" 0.2.0
    [ "$("$work/running")" = "haldir-dashboard 0.1.0" ] &&
        ok "upgrade replaces the file, never writes into it" || bad "upgrade replaces the file, never writes into it"
    rm "$work/running"

    installs "--version 0.1.0" 0.1.0 --version 0.1.0
    installs "--version v0.2.0" 0.2.0 --version v0.2.0

    new_home
    for file in .profile .bashrc .zshrc; do echo "# mine" >"$home/$file"; done
    install && install || bad "two runs"
    [ "$(command cat "$home/.profile" "$home/.bashrc" "$home/.zshrc")" = "$(printf '# mine\n# mine\n# mine')" ] &&
        ok "two runs leave shell files alone" || bad "two runs leave shell files alone"

    saved=$work
    new_home
    home=$saved/plain$count
    bin=$home/.haldir/bin/haldir-dashboard
    mkdir "$home"
    installs "home without spaces" 0.2.0
}

test_systems() {
    # Each archive reports its own target, so a wrong pick shows.
    dir=$www/releases/download/v0.3.0
    mkdir -p "$dir"
    for target in $targets; do
        printf '#!/bin/sh\n# %s\necho "haldir-dashboard 0.3.0"\n' "$target" >"$work/stage/haldir-dashboard"
        chmod 755 "$work/stage/haldir-dashboard"
        tar -czf "$dir/$(archive "$target")" -C "$work/stage" haldir-dashboard
    done
    checksums "$dir"
    latest 0.3.0
    while read -r os arch apple target; do
        new_home
        system "$os" "$arch" "$apple"
        install </dev/null && grep -qx "# $target" "$bin" && ok "$os $arch $apple gets $target" || bad "$os $arch $apple gets $target"
    done <<'LIST'
Darwin arm64 1 aarch64-apple-darwin
Darwin x86_64 1 aarch64-apple-darwin
Darwin x86_64 0 x86_64-apple-darwin
Linux aarch64 0 aarch64-unknown-linux-musl
Linux arm64 0 aarch64-unknown-linux-musl
Linux x86_64 0 x86_64-unknown-linux-musl
Linux amd64 0 x86_64-unknown-linux-musl
LIST
    while read -r os arch; do
        new_home
        system "$os" "$arch"
        ! install </dev/null && says "no build for $os $arch" && home_is_empty && ok "$os $arch refused" || bad "$os $arch refused"
    done <<'LIST'
FreeBSD x86_64
MINGW64_NT-10.0 x86_64
Linux riscv64
Linux armv7l
Linux i686
Darwin ppc
LIST
}

test_refusals() {
    damaged
    for target in $targets; do echo damage >>"$broken/$(archive "$target")"; done
    refuses "wrong checksum" "wrong checksum"

    damaged
    rm "$broken/SHA256SUMS"
    refuses "missing SHA256SUMS" "cannot download"

    damaged
    echo "$(printf %064d 0)  other.tar.gz" >"$broken/SHA256SUMS"
    refuses "archive not listed in SHA256SUMS" "no valid checksum"

    damaged
    : >"$broken/SHA256SUMS"
    refuses "empty SHA256SUMS" "no valid checksum"

    damaged
    sed 's/^.\{8\}//' "$broken/SHA256SUMS" >"$work/sums"
    command cp "$work/sums" "$broken/SHA256SUMS"
    refuses "malformed checksum" "no valid checksum"

    damaged
    sed 's/^\(.\{64\}\)/0000000000000000000000000000000000000000000000000000000000000000/' "$broken/SHA256SUMS" >"$work/sums"
    command cat "$work/sums" >>"$broken/SHA256SUMS"
    refuses "two checksums for one archive" "no valid checksum"

    damaged
    for target in $targets; do
        dd if="$www/releases/download/v0.2.0/$(archive "$target")" of="$broken/$(archive "$target")" bs=60 count=1 2>/dev/null
    done
    refuses "truncated archive" "wrong checksum"
    checksums "$broken"
    refuses "truncated archive with a matching checksum" "cannot unpack"

    damaged
    for target in $targets; do rm "$broken/$(archive "$target")"; done
    refuses "missing archive" "cannot download"

    damaged
    printf '#!/bin/sh\nexit 1\n' >"$work/dead"
    pack "$work/dead" "$broken"
    refuses "program that does not start" "does not run"
    printf '#!/bin/sh\necho "something else"\n' >"$work/dead"
    pack "$work/dead" "$broken"
    refuses "archive with another program" "does not run"

    damaged
    refuses "release holding another version" "not 0.2.0-broken" --version 0.2.0-broken

    latest 0.2.0
    refuses "version that does not exist" "cannot download" --version 9.9.9
    refuses "version with a path in it" "is not a version" --version 0.1.0/../../x
    refuses "empty version" "is not a version" --version ""
    refuses "--version without a value" "Usage" --version
    refuses "unknown option" "Usage" --force
}

test_environment() {
    latest 0.2.0

    new_home
    mkdir "$work/bin $count"
    for tool in uname sysctl curl tar gzip awk mktemp mkdir chmod mv rm rmdir cat; do
        real=$(PATH=$system_path command -v "$tool") || continue
        ln -s "$real" "$work/bin $count/$tool"
    done
    path="$work/bin $count"
    shell_path=$(command -v "${shell%% *}")
    case $shell in *' '*) shell_path="$shell_path ${shell#* }" ;; esac
    keep=$shell
    shell=$shell_path
    ! install && says "sha256sum or shasum is needed" && home_is_empty && ok "no checksum program: refused" || bad "no checksum program: refused"
    shell=$keep

    new_home
    stand_in curl <<'SH'
#!/bin/sh
kill -TERM "$PPID"
sleep 1
exit 1
SH
    ! install && home_is_empty && ok "stopped during the download: nothing left" || bad "stopped during the download: nothing left"

    new_home
    mkdir -p "$bin/precious"
    ! install && says "is a directory" && [ -d "$bin/precious" ] && bin_is_clean &&
        ok "directory in place of the program: refused" || bad "directory in place of the program: refused"

    # Every line, then every byte of the end, where a cut is most likely to look complete.
    new_home
    size=$(wc -c <"$root/install.sh")
    cuts=$(awk '{ n += length($0) + 1; print n }' "$root/install.sh" | sed '$d')
    at=$((size - 40))
    while [ "$at" -lt $((size - 1)) ]; do cuts="$cuts $at"; at=$((at + 1)); done
    whole=0
    for at in $cuts; do
        # shellcheck disable=SC2086
        head -c "$at" "$root/install.sh" |
            env -i HOME="$home" PATH="$path" HALDIR_DASHBOARD_BASE="$base" $shell -s -- --version 0.1.0 >"$out" 2>&1 || :
        home_is_empty || { whole=$at; break; }
    done
    [ "$whole" = 0 ] && ok "script cut half way does nothing" || bad "script cut at byte $whole of $size does nothing"
}

test_uninstall() {
    latest 0.2.0
    new_home
    install || bad "install before uninstall"
    echo "# nodes" >"$home/.haldir/dashboard.toml"
    echo "haldir" >"$home/.haldir/bin/haldir"
    install --uninstall && [ ! -e "$bin" ] && [ "$(command cat "$home/.haldir/dashboard.toml")" = "# nodes" ] &&
        says "$home/.haldir/dashboard.toml" && ok "uninstall keeps the configuration and says where" ||
        bad "uninstall keeps the configuration and says where"
    [ "$(command cat "$home/.haldir/bin/haldir")" = haldir ] && ok "uninstall keeps haldir" || bad "uninstall keeps haldir"
    install --uninstall && says "not installed" && ok "second uninstall" || bad "second uninstall"
    new_home
    install --uninstall && home_is_empty && ok "uninstall on an empty home" || bad "uninstall on an empty home"
    new_home
    install && install --uninstall && home_is_empty && ok "install then uninstall leaves nothing" || bad "install then uninstall leaves nothing"
}

# The real archives: this computer's one is installed, upgraded, started and removed.
test_release() {
    version=$2
    mkdir -p "$www/releases/download"
    command cp -R "$1" "$www/releases/download/v$version"
    for target in $targets; do
        [ -s "$1/$(archive "$target")" ] && grep -q "  $(archive "$target")\$" "$1/SHA256SUMS" &&
            ok "$target is there" || bad "$target is there"
    done
    fake 0.0.1
    latest 0.0.1
    new_home
    installs "older version" 0.0.1
    latest "$version"
    installs "upgrade to $version" "$version"
    new_home
    installs "fresh install of $version" "$version"
    installs "--version $version" "$version" --version "$version"

    "$bin" --demo --no-open --port 0 >"$out" 2>&1 &
    app=$!
    link=
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        sleep 0.5
        link=$(sed -n 's|.*\(http://127\.0\.0\.1:[0-9]*/\).*|\1|p' "$out" | head -n 1)
        [ -z "$link" ] || break
    done
    [ -n "$link" ] && curl -fsS "$link" >"$work/page" && grep -q '<script' "$work/page" &&
        ok "--demo serves the interface" || bad "--demo serves the interface"
    kill "$app" 2>/dev/null || :
    app=

    echo "# nodes" >"$home/.haldir/dashboard.toml"
    install --uninstall && [ ! -e "$bin" ] && [ -f "$home/.haldir/dashboard.toml" ] && ok "uninstall" || bad "uninstall"
    for target in $targets; do echo damage >>"$www/releases/download/v$version/$(archive "$target")"; done
    installed=0
    new_home
    install && installed=1
    [ "$installed" = 0 ] && says checksum && home_is_empty && ok "wrong checksum refused" || bad "wrong checksum refused"
}

: >"$out"
mkdir "$www"
serve
echo "Archives come from ${base%%:*}://"

if [ "${1:-}" = --release ]; then
    [ $# -eq 3 ] || { echo "usage: $0 --release <dir> <version>" >&2; exit 2; }
    shell='sh'
    test_release "$2" "$3"
else
    fake 0.1.0
    fake 0.2.0
    [ $# -gt 0 ] || set -- sh
    for shell in "$@"; do
        command -v "${shell%% *}" >/dev/null || { echo "no such shell: $shell" >&2; exit 1; }
        echo "$shell"
        test_install
        test_systems
        test_refusals
        test_environment
        test_uninstall
    done
fi

[ "$(wc -l <"$root/install.sh")" -le 150 ] && ok "install.sh is 150 lines or less" || bad "install.sh is 150 lines or less"
[ "$failed" = 0 ] || { echo "$failed failed"; exit 1; }
echo "All passed"
