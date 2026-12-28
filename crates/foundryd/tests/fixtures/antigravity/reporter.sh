#!/bin/sh
umask 077
exec 2>/dev/null
dir=${0%/*}

lock() {
  tries=0
  until mkdir "$dir/$1"; do
    tries=$((tries + 1))
    [ "$tries" -gt 300 ] && return
    sleep 0.01
  done
}

lock ticket.lock
start=$(($(cat "$dir/ticket" || echo 0) + 1))
echo "$start" >"$dir/ticket"
rmdir "$dir/ticket.lock"

seen=$(tr -d '\n')
says() {
  printf '%s' "$seen" | grep -q "\"$1\": *\"$2\""
}

waited=false
if [ "$1" = status ] && [ -f "$dir/slow" ] && ! says agent_state idle; then
  waited=true
  sleep 2
fi
if [ "$1" = hook ] && says hookEventName Stop; then
  transcript=$(printf '%s' "$seen" | sed -n 's/.*"transcriptPath": *"\([^"]*\)".*/\1/p')
  tail -n 1 "$transcript" >"$dir/last.$start"
fi

lock journal.lock
printf '{"start":%s,"kind":"%s","waited":%s,"seen":%s}\n' "$start" "$1" "$waited" "${seen:-null}" >>"$dir/journal"
rmdir "$dir/journal.lock"

if [ "$1" = hook ]; then
  if [ -f "$dir/lessons.json" ] && says hookEventName SessionStart; then
    cat "$dir/lessons.json"
  else
    echo '{}'
  fi
fi
exit 0
