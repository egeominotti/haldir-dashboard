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
# shellcheck source=scripts/test-install-lib.sh
. "$root/scripts/test-install-lib.sh"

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
    for tool in uname sysctl curl tar gzip awk grep mktemp mkdir chmod mv rm rmdir cat; do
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

    # On a Mac, sudo keeps the home of the user, who could then not write in it any more.
    sudo_user=anna
    while read -r uid owner what; do
        new_home
        stand_in id <<SH
#!/bin/sh
echo $uid
SH
        stand_in ls <<SH
#!/bin/sh
echo "drwxr-x--- 9 $owner 20 288 Dec 1 10:00 $home"
SH
        if [ "$what" = refused ]; then
            ! install </dev/null && says "without sudo" && home_is_empty && ok "sudo as $uid, home of $owner: refused" ||
                bad "sudo as $uid, home of $owner: refused"
        else
            installs "sudo as $uid, home of $owner" 0.2.0 </dev/null
        fi
    done <<'LIST'
0 501 refused
0 0 installs
502 502 installs
LIST
    sudo_user=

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

# A stand-in for the program notes what it is asked. The real one would ask launchd or systemd.
with_alerts() { # $1 service file under the home, $2 program in it, $3 exit status of `watch --uninstall`
    new_home
    install || bad "install before uninstall"
    mkdir -p "$home/${1%/*}"
    echo "ExecStart=\"$2\" watch" >"$home/$1"
    printf '#!/bin/sh\necho "asked: $*"\n[ %s = 1 ] || rm "%s"\nexit %s\n' "$3" "$home/$1" "$3" >"$bin"
}

test_uninstall_with_alerts() {
    for file in Library/LaunchAgents/io.github.egeominotti.haldir-dashboard.watch.plist \
        .config/systemd/user/haldir-dashboard-watch.service; do
        with_alerts "$file" "$work/home $((count + 1))/.haldir/bin/haldir-dashboard" 0
        install --uninstall && says "asked: watch --uninstall" && [ ! -e "$bin" ] && [ ! -e "$home/$file" ] &&
            ok "uninstall also removes ${file##*/}" || bad "uninstall also removes ${file##*/}"
    done

    with_alerts "$file" "$work/home $((count + 1))/.haldir/bin/haldir-dashboard" 1
    ! install --uninstall && says "alerts" && [ -x "$bin" ] && [ -e "$home/$file" ] &&
        ok "alerts that cannot be stopped keep the program" || bad "alerts that cannot be stopped keep the program"

    rm "$bin"
    install --uninstall && says "still start at login" && ok "alerts left without their program are told" ||
        bad "alerts left without their program are told"

    with_alerts "$file" /opt/other/haldir-dashboard 0
    install --uninstall && ! says "asked:" && [ ! -e "$bin" ] && [ -e "$home/$file" ] &&
        ok "alerts of another copy stay" || bad "alerts of another copy stay"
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
        test_uninstall_with_alerts
    done
fi

[ "$(wc -l <"$root/install.sh")" -le 180 ] && ok "install.sh is 180 lines or less" || bad "install.sh is 180 lines or less"
[ "$failed" = 0 ] || { echo "$failed failed"; exit 1; }
echo "All passed"
