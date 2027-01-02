#!/bin/sh
name=${0##*/}
here=${0%/*}
before=$(umask)
umask 077
call=$(mktemp -d "${here%/*}/record/call.XXXXXX") || exit 127
printf '%s' "${here##*/}" >"$call/way"
printf '%s' "$name" >"$call/shell"
printf '%s' "$$" >"$call/pid"
printf '%s' "$PPID" >"$call/ppid"
printf '%s' "$FOUNDRY_SHIM_CALL" >"$call/outer"
ps -o comm= -p "$PPID" >"$call/parent"
printf '%s\0' "$@" >"$call/words.new"
mv "$call/words.new" "$call/words"
umask "$before"
FOUNDRY_SHIM_CALL=${call##*/}
export FOUNDRY_SHIM_CALL
exec "/bin/$name" "$@"
