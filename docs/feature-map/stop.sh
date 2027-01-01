#!/usr/bin/env bash
set -uo pipefail
RUN="${1:?usage: stop.sh <run-dir>}"
. "$RUN/state"
for id in $(curl -fsS "http://127.0.0.1:$API_PORT/api/state" 2>/dev/null \
  | python3 -c 'import json,sys; [print(r["body"]["id"]) for r in json.load(sys.stdin)["records"] if r["kind"]=="terminal" and not r["deleted"]]' 2>/dev/null); do
  curl -fsS -X POST "http://127.0.0.1:$API_PORT/api/terminals/$id/close" > /dev/null || true
done
kill ${UI_PID:+"$UI_PID"} ${GITHUB_PID:+"$GITHUB_PID"} "$DAEMON_PID" 2>/dev/null
for _ in $(seq 100); do kill -0 "$DAEMON_PID" 2>/dev/null || break; sleep 0.1; done
rm -rf "$DATA" "$RUN/home"
echo stopped
