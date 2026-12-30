#!/bin/sh
# Installs haldir-dashboard in ~/.haldir/bin. Run it again to upgrade.
#   curl -fsSL https://github.com/egeominotti/haldir-dashboard/releases/latest/download/install.sh | sh
#
#   sh install.sh --version 0.1.0    install that version
#   sh install.sh --uninstall        remove the program, keep the configuration
#
# No sudo, no questions, and nothing changes outside ~/.haldir.
set -eu

repo=https://github.com/egeominotti/haldir-dashboard
base=${HALDIR_DASHBOARD_BASE:-$repo} # Changed by the tests only.
name=haldir-dashboard
tmp=

fail() {
    echo "$name: $1" >&2
    exit 1
}

usage() {
    echo "Usage: install.sh [--version <version> | --uninstall]" >&2
    exit 2
}

# Also removes the directories when nothing is in them: a failed first install leaves no trace.
clean_up() {
    [ -z "$tmp" ] || rm -rf "$tmp"
    rmdir "$bin" "$home" 2>/dev/null || :
}

# Prints the target of this computer, as it appears in the archive names.
detect() {
    os=$(uname -s)
    arch=$(uname -m)
    # An Intel shell on an Apple chip reports x86_64.
    if [ "$os" = Darwin ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
        arch=arm64
    fi
    case $arch in
        arm64 | aarch64) cpu=aarch64 ;;
        x86_64 | amd64) cpu=x86_64 ;;
        *) cpu= ;;
    esac
    case $cpu:$os in
        ?*:Darwin) echo "$cpu-apple-darwin" ;;
        ?*:Linux) echo "$cpu-unknown-linux-musl" ;;
        *) fail "no build for $os $arch. There are builds for macOS and Linux, on arm64 and x86_64" ;;
    esac
}

download() { # $1 file name
    # HTTPS only, redirects included, except in the tests. No --retry: with it, curl on macOS hides a 404.
    case $base in https://*) only='=https' ;; *) only='=http,file' ;; esac
    curl -fsSL --proto "$only" --connect-timeout 20 --speed-time 30 -o "$tmp/$1" "$url/$1" ||
        fail "cannot download $url/$1. Published versions: $repo/releases"
}

sha256() {
    if command -v sha256sum >/dev/null; then
        sha256sum <"$1"
    elif command -v shasum >/dev/null; then
        shasum -a 256 <"$1"
    else
        fail "sha256sum or shasum is needed to verify the download"
    fi
}

# Stops unless SHA256SUMS holds exactly one checksum for the archive and it is the right one.
verify() { # $1 archive
    want=$(awk -v file="$1" '$2 == file || $2 == "*" file { print $1 }' "$tmp/SHA256SUMS")
    case $want in *[!0-9a-f]*) want= ;; esac
    [ "${#want}" -eq 64 ] || fail "no valid checksum for $1 in SHA256SUMS. Nothing was installed"
    got=$(sha256 "$tmp/$1") || exit 1
    [ "${got%% *}" = "$want" ] || fail "wrong checksum for $1. Nothing was installed. Try again later"
}

# Prints the file that starts the alerts at login, if they run the program in this directory.
service() {
    real=$(cd "$bin" 2>/dev/null && pwd -P) || real=$bin
    for file in "$HOME/Library/LaunchAgents/io.github.egeominotti.haldir-dashboard.watch.plist" \
        "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/haldir-dashboard-watch.service"; do
        ! grep -qsF -e "/.haldir/bin/$name" -e "$real/$name" "$file" || echo "$file"
    done
}

uninstall() {
    alerts=$(service)
    if [ -f "$bin/$name" ]; then
        # Only the program can stop them, so it goes last.
        [ -z "$alerts" ] || "$bin/$name" watch --uninstall </dev/null ||
            fail "the alerts in the background could not be stopped, so the program stays too"
        rm -f "$bin/$name"
        echo "Removed $bin/$name"
    else
        echo "$name is not installed in $bin"
        [ -z "$alerts" ] || echo "The service of its alerts is still there. Install it again, then uninstall it: $alerts"
    fi
    for left in dashboard.toml dashboard-actions.jsonl mesh; do
        [ ! -e "$home/$left" ] || echo "Your own files stay: $home/$left"
    done
    clean_up
}

install() { # $1 version, empty for the latest
    target=$(detect) || exit 1
    archive=$name-$target.tar.gz
    url=$base/releases/latest/download
    [ -z "$1" ] || url=$base/releases/download/v$1
    for tool in curl tar; do
        command -v "$tool" >/dev/null || fail "$tool is needed"
    done
    # On a Mac, sudo keeps the home: ~/.haldir would belong to root, and its owner could not write in it.
    if [ -n "${SUDO_USER:-}" ] && [ "$(id -u)" = 0 ]; then
        # shellcheck disable=SC2012 # stat has other options on every system.
        [ "$(ls -ldn "$HOME" | awk '{ print $3 }')" = 0 ] || fail "run it again without sudo. Nothing was installed"
    fi
    [ ! -d "$bin/$name" ] || fail "$bin/$name is a directory. Move it away first"

    # Next to the final place, so the last step is a rename.
    trap clean_up EXIT
    trap 'exit 1' HUP INT TERM
    mkdir -p "$bin" || fail "cannot create $bin"
    tmp=$(mktemp -d "$bin/.$name.XXXXXX") || fail "cannot write in $bin"

    echo "Downloading $url/$archive"
    download SHA256SUMS
    download "$archive"
    verify "$archive"

    new=$tmp/$name
    tar -xzOf "$tmp/$archive" "$name" >"$new" || fail "cannot unpack $archive. Nothing was installed"
    chmod 755 "$new"
    said=$("$new" --version </dev/null) || said=
    case $said in "$name "[0-9]*) ;; *) fail "the downloaded program does not run on this computer" ;; esac
    [ -z "$1" ] || [ "$said" = "$name $1" ] || fail "the download is $said, not $1. Nothing was installed"
    mv -f "$new" "$bin/$name"

    echo "Installed $said"
    [ ! -e "$home/watch.lock" ] || [ -s "$home/watch.lock" ] || echo "If alerts run in the background, start the new version: $name watch --install"
    case :$PATH: in
        *":$bin:"*) echo "Run: $name" ;;
        *)
            echo "Run: \"$bin/$name\""
            echo "To type just $name, add this line to your shell profile:"
            # shellcheck disable=SC2016 # The shell profile expands it.
            echo '  export PATH="$HOME/.haldir/bin:$PATH"'
            ;;
    esac
}

main() {
    [ -n "${HOME:-}" ] || fail "HOME is not set"
    home=$HOME/.haldir
    bin=$home/bin
    case $#:${1:-} in
        0:) install "" ;;
        1:--uninstall) uninstall ;;
        2:--version)
            version=${2#v}
            case $version in '' | [!0-9]* | *[!0-9A-Za-z.+-]*) fail "\"$2\" is not a version" ;; esac
            install "$version"
            ;;
        *) usage ;;
    esac
}

# The braces matter: a download cut anywhere, even inside this line, runs nothing.
{ main "$@"; }
