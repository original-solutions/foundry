#!/bin/sh
cat >/dev/null
{
  printf '%s\n' "${FOUNDRY_GROK_SHIM-none}"
  ps -o args= -p "$PPID"
  echo
} >"${0%/*}/events/$1.$$"
