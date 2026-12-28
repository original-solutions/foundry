#!/bin/sh
p=$(cat)
[ -n "$FOUNDRY_HOOK_CONFIG" ] || exit 0
printf '%s' "$p" | curl -q -sS -m 2 -K "$FOUNDRY_HOOK_CONFIG" -X POST --data-binary @- >/dev/null 2>&1
exit 0
