# Follows Haldir's audit log and its rotated copies (`$path`, `$path.1`, `$path.2`, ...), and
# prints their bytes in order. Read only. Runs in any POSIX `sh`; while nothing is logged it only
# uses shell built-ins, so an idle node starts no process.
#
# Set by the caller:
#   path     the log
#   id, off  the file to continue from and how much of it was already read; empty the first time
#   since    the first time only: older lines are not needed
#   budget   the most bytes of past lines to send
#
# A file is known by the timestamp of its first line, which survives being renamed. Before the
# bytes of a file comes `#at <id> <offset> <size> <flag>`: size is `-` for a rotated file, and the
# flag is `ok` when nothing is missing since the previous bytes, `gap` when something is, `new`
# the first time, and `none` while the log is there and may not be read.
#
# Each line received on standard input asks for what is new. When the input ends, so does this.

LC_ALL=C
export LC_ALL

stamp() {
  s=
  case $1 in
  '{"timestamp":"'*'"'*)
    s=${1#*:\"}
    s=${s%%\"*}
    ;;
  esac
}

# The name of file $1 in $s. A cut or empty first line has no time: then a later one gives it.
named() {
  s= tries=0
  while [ -z "$s" ] && [ $tries -lt 50 ] && IFS= read -r seen; do
    stamp "$seen"
    tries=$((tries + 1))
  done <"$1"
}

# Finds an offset in $file shortly before the first line that is recent enough.
search() {
  low=0 high=$size
  while [ $((high - low)) -gt 65536 ]; do
    middle=$(((low + high) / 2))
    stamp "$(tail -c +$middle "$file" | sed -n '2{p;q;}')"
    if [ -n "$s" ] && [ "$s" \< "$since" ]; then low=$middle; else high=$middle; fi
  done
  # The log may have been rotated meanwhile; then the offset belongs to another file.
  named "$file"
  [ "$s" = "$name" ] || low=0
}

# Moves descriptor 5, which is just after the first line, to offset $1.
forward() {
  skip=$(($1 - ${#line} - 1))
  [ $skip -le 0 ] || dd bs=1 skip=$skip count=0 <&5 2>/dev/null
}

# Leaves on descriptor 3 the file to print, just after the line held in $line.
pick() {
  n=-1 total=0 next=
  while :; do
    n=$((n + 1))
    file=$path
    [ $n -eq 0 ] || file=$path.$n
    if ! [ -r "$file" ] || ! command exec 5<"$file"; then
      # During a rotation the log is missing for an instant.
      [ $n -eq 0 ] && continue
      break
    fi
    line= whole=
    IFS= read -r line <&5 && whole=1
    stamp "$line"
    [ -n "$s" ] || named "$file"
    name=$s
    [ -n "$name" ] || continue
    size=$(wc -c <"$file")
    size=$((${size:-0}))
    cut=$((total + size - budget))
    # Only the newest one still grows.
    until=-
    [ -n "$next" ] || until=$size
    # Shorter than what was read: the node lost the end of it, and other lines took its place.
    [ "$name" != "$id" ] || [ "$off" = all ] || [ "$off" -le "$size" ] || id=lost

    if [ "$name" = "$id" ]; then
      if [ "$off" != all ] && [ $cut -le "$off" ]; then
        at=$off
        if [ "$off" -gt 0 ]; then
          forward "$off"
          line= whole=
          IFS= read -r line <&5 && whole=1
        fi
        if [ -n "$line$whole" ] || [ -z "$next" ]; then
          [ -n "$line$whole" ] || until=$at
          exec 3<&5
          return
        fi
      fi
      if [ "$off" = all ] || [ $cut -le "$off" ]; then
        # Nothing follows a file that was replaced: the log is moving, so start over.
        [ -n "$next" ] || exit 0
        break
      fi
    fi

    start=0 stop=
    if [ -n "$since" ] && [ "$name" \< "$since" ]; then
      search
      start=$low stop=1
    fi
    if [ $cut -ge 0 ]; then
      stop=1
      [ $cut -le $start ] || start=$cut
    fi
    if [ -n "$stop" ]; then
      [ -z "$id" ] || flag=gap
      id=$name at=0
      if [ $start -gt 0 ]; then
        at=$((${#line} + 1))
        if [ $start -gt $at ]; then
          forward $start
          line=
          IFS= read -r line <&5
          at=$((start + ${#line} + 1))
        fi
        line= whole=
      fi
      exec 3<&5
      return
    fi

    exec 4<&5
    next=$name next_line=$line next_whole=$whole next_until=$until
    total=$((total + size))
    name=
  done

  at=0
  if [ -z "$next" ]; then
    [ -z "$id" ] || flag=gap
    id= line= whole= until=0
    exec 3</dev/null
    return
  fi
  # Reached only without having found the file to continue from.
  [ -z "$id" ] || [ "$name" = "$id" ] || flag=gap
  id=$next line=$next_line whole=$next_whole until=$next_until
  exec 3<&4
}

# True when another file took the place of the one being read, whose last lines are then printed.
replaced() {
  s=
  [ -r "$path" ] && named "$path"
  [ -n "$s" ] && [ "$s" != "$id" ] || return 1
  # The same file with other contents was emptied in place: what it now holds is read as new.
  [ "$path" -ef /dev/fd/3 ] || cat <&3
}

# Prints what is added to the file until another one takes its place.
follow() {
  replaced && return
  while IFS= read -r _; do
    replaced && return
    line=
    if IFS= read -r line <&3; then
      printf '%s\n' "$line"
      cat <&3
    elif [ -n "$line" ]; then
      printf %s "$line"
      cat <&3
    fi
  done
  exit 0
}

flag=new
while :; do
  if [ -e "$path" ] && ! [ -r "$path" ]; then
    printf '\n#at - 0 0 none\n'
    while ! [ -r "$path" ]; do IFS= read -r _ || exit 0; done
  fi
  pick
  printf '\n#at %s %s %s %s\n' "${id:--}" "$at" "$until" "$flag"
  printf %s "$line"
  [ -z "$whole" ] || echo
  cat <&3
  flag=ok since=
  follow
  off=all
done
