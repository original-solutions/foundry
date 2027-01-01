#!/bin/sh
cat >/dev/null
{
  printf '%s\n' "${FOUNDRY_GROK_SHIM-none}"
  printf '%s' 'the hook may have replaced its shell, so this parent can be Grok itself: '
  ps -o args= -p "$PPID"
  echo
} >"${0%/*}/events/$1.$$"
