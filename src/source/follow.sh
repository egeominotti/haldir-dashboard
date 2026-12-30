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
# the first time, `none` while the log is there and may not be read, and `again` when this has to be
# run anew: what happened to the log meanwhile is not known here, but the reader knows where it is.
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
  # A line that a power cut left without its end has the next one right behind it.
  case $s in
  *[!0-9TZ:.-]*) s= ;;
  ????-??-??T??:??:??*Z) ;;
  *) s= ;;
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

# Leaves the file on descriptor 3, at byte $at.
give() {
  [ "$at" -eq 0 ] || dd bs=1 skip="$at" count=0 <&6 2>/dev/null
  exec 3<&6
}

# Reading stopped at the end of a line, so if a line does not end there, it is another text: the node
# lost the end of the file, and other lines took its place.
ends_line() {
  [ "$off" -eq 0 ] && return
  [ "$off" -le "$size" ] && [ -z "$(tail -c "+$off" "$file" | head -c 1)" ]
}

# Leaves on descriptor 3 the file to print, from byte $at. Of the two descriptors on each file 5 is
# for looking, and 6 for printing from an exact byte. What passes through `read` can lose bytes,
# because after a power cut a file can hold zeros.
pick() {
  n=-1 total=0 next= newer=0
  while :; do
    n=$((n + 1))
    file=$path
    [ $n -eq 0 ] || file=$path.$n
    # bash 3.2 would keep a copy of what is open now, one more at every rotation.
    exec 5<&- 6<&-
    # Not in a function of its own: bash 3.2, which macOS has, crashes on that.
    if ! [ -r "$file" ] || ! command exec 5<"$file" || ! command exec 6<"$file"; then
      # During a rotation the log is missing for an instant.
      [ $n -eq 0 ] && continue
      break
    fi
    # Renamed in between.
    if [ -e /dev/fd/5 ] && ! [ /dev/fd/5 -ef /dev/fd/6 ]; then
      n=$((n - 1))
      continue
    fi
    line=
    IFS= read -r line <&5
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
    [ "$name" != "$id" ] || [ "$off" = all ] || ends_line || id=lost

    if [ "$name" = "$id" ]; then
      if [ "$off" = all ] || [ $cut -le "$off" ]; then
        if [ "$off" != all ] && { [ "$off" -lt "$size" ] || [ -z "$next" ]; }; then
          at=$off
          give
          return
        fi
        # Nothing follows a file that was replaced: the log is moving, so start over.
        [ -n "$next" ] || exit 0
        break
      fi
    elif [ "$off" = all ] && [ -n "$next" ] && [ "$name" \< "$id" ]; then
      # Older than the one that was read.
      break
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
      # Most likely inside a line. The rest of it is not one, and is left out by who reads this.
      id=$name at=$start
      give
      return
    fi

    exec 4<&6
    next=$name next_until=$until newer=$((newer + 1))
    total=$((total + size))
    name=
  done

  at=0
  if [ -z "$next" ]; then
    [ -z "$id" ] || flag=gap
    id= until=0
    exec 3</dev/null
    return
  fi
  # Without the file to continue from something is missing, unless it was read to its end and only one
  # came after it: then it is gone because it was compressed, for example.
  [ -z "$id" ] || [ "$name" = "$id" ] || { [ "$off" = all ] && [ $newer -eq 1 ]; } || flag=gap
  id=$next until=$next_until
  exec 3<&4
}

# Whether the log is the file being read. macOS compares only what is open.
same() {
  [ /dev/fd/7 -ef /dev/fd/3 ]
}

again() {
  printf '\n#at - 0 0 again\n'
  exit 0
}

# True when another file took the place of the one being read, whose last lines are then printed.
replaced() {
  if [ -e "$path" ] && ! [ -r "$path" ] && ! [ "$path" -ef /dev/fd/3 ]; then
    cat <&3
    return 0
  fi
  s=
  [ -r "$path" ] && named "$path"
  # The same file, empty or with other contents, was emptied in place. A copy may hold what it had.
  if [ -z "$s" ]; then
    [ -n "$id" ] && [ -r "$path" ] && ! [ -s "$path" ] && same 7<"$path" && again
    return 1
  fi
  [ "$s" != "$id" ] || return 1
  same 7<"$path" && again
  cat <&3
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
    again
  fi
  pick
  # The space of an old log that is removed is free only once nobody has it open.
  exec 4<&- 5<&- 6<&-
  printf '\n#at %s %s %s %s\n' "${id:--}" "$at" "$until" "$flag"
  cat <&3
  flag=ok since=
  follow
  off=all
done
