#!/bin/sh
folder=${0%/*}
name=${0##*/}
line=$$
for argument in "$name" "$@"; do
  line="$line$(printf '\037%s' "$argument" | LC_ALL=C tr '\n' ' ')"
done
printf '%s\n' "$line" >>"$folder/record"
PATH=${PATH#"$folder":}
FOUNDRY_GROK_SHIM=$$
export PATH FOUNDRY_GROK_SHIM
for real in "/bin/$name" "/usr/bin/$name"; do
  [ -x "$real" ] && exec "$real" "$@"
done
printf 'there is no %s on this machine\n' "$name" >&2
exit 127
