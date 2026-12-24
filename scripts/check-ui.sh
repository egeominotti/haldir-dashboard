#!/bin/sh
# Patterns that must never reach the interface: raw HTML, and anything loaded from another site.
set -eu
cd "$(dirname "$0")/.."

set -- ui/index.html ui/src
[ ! -d ui/public ] || set -- "$@" ui/public
found=0
ban() { # $1 what it is, $2 pattern, the rest is where to look
    what=$1
    pattern=$2
    shift 2
    status=0
    hits=$(grep -rnIE --exclude='LICENSE*' "$pattern" "$@") || status=$?
    # 1 means no match. Anything above is an error, such as a folder that moved.
    [ "$status" -le 1 ] || exit "$status"
    # The SVG namespace is a name, not an address.
    hits=$(printf '%s\n' "$hits" | sed 's|http://www\.w3\.org/[0-9A-Za-z/]*||g' | grep -E "$pattern") || return 0
    printf '%s:\n%s\n' "$what" "$hits"
    found=1
}

ban 'raw HTML ({@html})' '(\{|^|:)[[:space:]]*@html' "$@"
ban 'external URL' "(https?|wss?)://|[\"'(=]//[0-9A-Za-z]" "$@"
[ "$found" = 0 ] || exit 1
echo "No banned patterns"
