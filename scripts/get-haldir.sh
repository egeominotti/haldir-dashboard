#!/bin/sh
# Downloads Haldir for Linux, for the tests that need a real one, and prints the path of the program.
#
#   scripts/get-haldir.sh <dir>            the version named here, by the checksums named here
#   scripts/get-haldir.sh <dir> --latest   the newest one, by the checksums published with it
set -eu

version=0.3.18
x64=2daf40d343df7bf13e4656d69cb5ae0b37c4a86c72fa276c4e9d3db6f081f3ad
arm64=53f68eeb8a90b7743c25aa57459f0f1f6f196bfe89264385b876fd1a8324ab3a

usage() {
    echo "usage: $0 <dir> [--latest]" >&2
    exit 2
}

fetch() { curl -fsSL --proto '=https' --connect-timeout 20 --retry 3 -o "$dir/$1" "$url/$1"; }

[ $# -ge 1 ] || usage
dir=$1
case $(uname -s):$(uname -m) in
    Linux:x86_64) cpu=x64 want=$x64 ;;
    Linux:aarch64) cpu=arm64 want=$arm64 ;;
    *) echo "Haldir has no release for this computer. Build it, and set HALDIR_BIN yourself" >&2; exit 1 ;;
esac
file=haldir-linux-$cpu-musl
url=https://github.com/egeominotti/haldir/releases/download/v$version
mkdir -p "$dir"
case $#:${2:-} in
    1:) ;;
    2:--latest)
        url=https://github.com/egeominotti/haldir/releases/latest/download
        fetch SHA256SUMS
        want=$(awk -v file="$file.tar.gz" '$2 == file { print $1 }' "$dir/SHA256SUMS")
        ;;
    *) usage ;;
esac
fetch "$file.tar.gz"
echo "$want  $dir/$file.tar.gz" | sha256sum --check --strict --quiet - >&2
tar -xzf "$dir/$file.tar.gz" -C "$dir" "$file"
"$dir/$file" --version >&2
echo "$dir/$file"
