#!/usr/bin/env bash
set -euo pipefail

unset FOUNDRY_GIT_TOKEN GH_TOKEN GITHUB_TOKEN GIT_ASKPASS GIT_ALLOW_PROTOCOL GIT_CONFIG_COUNT GIT_CONFIG_KEY_0 GIT_CONFIG_VALUE_0

ROOT="${1:?usage: launch.sh <checkout> <run-dir>}"
RUN="${2:?usage: launch.sh <checkout> <run-dir>}"
ROOT="$(cd "$ROOT" && pwd)"
mkdir -p "$RUN"
RUN="$(cd "$RUN" && pwd)"
BIN="$ROOT/target/debug"
FRESH="${FOUNDRY_E2E_FRESH:-}"
HOMEDIR="$RUN/home"

READY=0
MADE_HOME=0
DATA=""
DAEMON_PID=""
UI_PID=""
GITHUB_PID=""
cleanup() {
  [ "$READY" = 1 ] && return
  [ -n "$UI_PID" ] && { kill "$UI_PID" 2>/dev/null || true; }
  if [ -n "$DAEMON_PID" ]; then
    kill "$DAEMON_PID" 2>/dev/null || true
    for _ in $(seq 100); do kill -0 "$DAEMON_PID" 2>/dev/null || break; sleep 0.1; done
  fi
  [ -n "$GITHUB_PID" ] && { kill "$GITHUB_PID" 2>/dev/null || true; }
  [ -n "$DATA" ] && rm -rf "$DATA"
  [ "$MADE_HOME" = 1 ] && rm -rf "$HOMEDIR" "$RUN/state"
  echo "launch.sh: failed; stopped what it started and deleted the data dir" >&2
}
trap cleanup EXIT
trap 'exit 1' INT TERM HUP

fail() {
  echo "launch.sh: $1" >&2
  [ -f "$2" ] && tail -40 "$2" >&2
  exit 1
}

wait_for() {
  local what="$1" log="$2" pid="$3"
  shift 3
  for _ in $(seq 600); do
    kill -0 "$pid" 2>/dev/null || fail "exited while waiting for $what" "$log"
    "$@" && return 0
    sleep 0.1
  done
  fail "timed out waiting for $what" "$log"
}

write_state() {
  cat > "$RUN/state" <<STATE
API_PORT=$API_PORT
UI_PORT=$UI_PORT
DAEMON_PID=$DAEMON_PID
UI_PID=$UI_PID
GITHUB_PID=$GITHUB_PID
DATA=$DATA
STATE
}

(cd "$ROOT/web" && node_modules/.bin/vite build --logLevel error)
(cd "$ROOT" && cargo build --locked -q -p foundryd -p foundry-holder -p foundry-fake-agent)

free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'; }

DATA="$(mktemp -d /tmp/fdfm.XXXX)"
chmod 700 "$DATA"
rm -rf "$HOMEDIR"
mkdir -p "$HOMEDIR/bin"
MADE_HOME=1

session_steps() {
  cat <<'YAML'
- hook: {event: SessionStart}
- print: "fake agent ready"
- wait_prompt
YAML
  [ "$FRESH" != 1 ] || echo "- sleep_ms: 5000"
  echo "- hook: {event: Stop}"
  for _ in $(seq 50); do echo "- wait_input"; done
}
if [ "$FRESH" = 1 ]; then
  {
    echo 'login: {"loggedIn": true, "authMethod": "claude.ai", "email": "first-run@example.com", "orgId": "4c1f0e1a-0000-4000-8000-0000000000e2", "subscriptionType": "pro"}'
    echo 'steps:'
    session_steps | sed 's/^/  /'
  } > "$HOMEDIR/agent.yaml"
else
  session_steps > "$HOMEDIR/agent.yaml"
fi

printf '#!/bin/sh\nexec %s --script %s "$@"\n' "$BIN/foundry-fake-agent" "$HOMEDIR/agent.yaml" > "$HOMEDIR/bin/claude"
{
  echo '- sign_in'
  echo '- print: "fake agy ready"'
  for _ in $(seq 50); do printf -- '- wait_prompt\n- stop: {last_assistant_message: "fake agy done"}\n'; done
} > "$HOMEDIR/agy.yaml"
printf '#!/bin/sh\nexec %s agy --script %s "$@"\n' "$BIN/foundry-fake-agent" "$HOMEDIR/agy.yaml" > "$HOMEDIR/bin/agy"
{
  echo '- print: "fake grok ready"'
  for _ in $(seq 50); do printf -- '- wait_prompt\n- stop: {last_assistant_message: "fake grok done"}\n'; done
} > "$HOMEDIR/grok.yaml"
printf '#!/bin/sh\nexec %s grok --script %s "$@"\n' "$BIN/foundry-fake-agent" "$HOMEDIR/grok.yaml" > "$HOMEDIR/bin/grok"
cat > "$HOMEDIR/tailscale" <<'SH'
#!/bin/sh
case "$*" in
ip) echo 127.0.0.1 ;;
"status --self --json") echo '{"Self": {"DNSName": "fm-machine.fm.invalid.", "TailscaleIPs": ["127.0.0.1"]}}' ;;
*) exit 1 ;;
esac
SH
cat > "$HOMEDIR/bin/codex" <<'SH'
#!/bin/sh
case "$*" in
--version) echo "codex-cli 0.179.0" ;;
login|"login --device-auth") echo '{}' > "$CODEX_HOME/auth.json" ;;
"login status") [ -f "$CODEX_HOME/auth.json" ] ;;
*) exit 1 ;;
esac
SH
chmod 755 "$HOMEDIR/bin/claude" "$HOMEDIR/bin/codex" "$HOMEDIR/bin/agy" "$HOMEDIR/bin/grok" "$HOMEDIR/tailscale"

API_PORT="$(free_port)"
UI_PORT="$(free_port)"

if [ "$FRESH" = 1 ]; then
  GITHUB_PORT="$(free_port)"
  GATEWAY=(-u FOUNDRY_GATEWAY_URL FOUNDRY_GITHUB_API="http://127.0.0.1:$GITHUB_PORT")
  node "$ROOT/web/e2e/github-stand-in.mjs" "$HOMEDIR" "$GITHUB_PORT" > /dev/null 2> "$RUN/github.log" < /dev/null &
  GITHUB_PID=$!
  github_answers() { [ "$(curl -sS -o /dev/null -w '%{http_code}' "http://127.0.0.1:$GITHUB_PORT/user" 2>/dev/null)" = 401 ]; }
  wait_for "the GitHub stand-in to answer" "$RUN/github.log" "$GITHUB_PID" github_answers
else
  GATEWAY=(FOUNDRY_GATEWAY_URL="http://gateway.invalid:8317")
fi

run_env() {
  exec env -u CLAUDE_CONFIG_DIR "${GATEWAY[@]}" \
    FOUNDRY_HOME="$DATA" FOUNDRY_PORT="$API_PORT" FOUNDRY_SECRETS=file \
    FOUNDRY_TAILSCALE="$HOMEDIR/tailscale" \
    HOME="$HOMEDIR" SHELL=/bin/sh PATH="$HOMEDIR/bin:$PATH" "$@"
}

[ "$FRESH" = 1 ] || printf 'sk-fm-not-a-real-key\n' | (run_env "$BIN/foundryd" secret set gateway) >/dev/null

REMOTE="$HOMEDIR/remote"
mkdir -p "$REMOTE"
g() { git -c user.name="Feature Map" -c user.email=fm@foundry.invalid -c commit.gpgsign=false -c init.defaultBranch=main "$@"; }
g -C "$REMOTE" init -q --bare remote.git
CLONED="$(g -C "$REMOTE" clone -q remote.git src 2>&1)" || fail "cloning the demo repo failed: $CLONED" ""
echo demo > "$REMOTE/src/README"
g -C "$REMOTE/src" add .
g -C "$REMOTE/src" commit -q -m first
g -C "$REMOTE/src" push -q origin main

run_env "$BIN/foundryd" run > /dev/null 2> "$RUN/daemon.log" < /dev/null &
DAEMON_PID=$!
write_state

API="http://127.0.0.1:$API_PORT"
daemon_answers() { curl -fsS -o /dev/null "$API/api/state" 2>/dev/null; }
machine_listed() {
  curl -fsS "$API/api/machines" 2>/dev/null \
    | python3 -c 'import json,sys; d=json.load(sys.stdin); sys.exit(0 if any(m["id"]==d["me"] for m in d["machines"]) else 1)' 2>/dev/null
}
wait_for "the daemon to answer" "$RUN/daemon.log" "$DAEMON_PID" daemon_answers
wait_for "this machine in the machine list" "$RUN/daemon.log" "$DAEMON_PID" machine_listed

if [ "$FRESH" != 1 ]; then
  ADDED="$(curl -sS -o "$RUN/project.out" -w '%{http_code}' -X POST -H 'content-type: application/json' \
    -d "{\"name\":\"demo\",\"repo\":\"$REMOTE/remote.git\"}" "$API/api/projects")" || ADDED=000
  [ "$ADDED" = 201 ] || fail "adding the project answered $ADDED: $(cat "$RUN/project.out" 2>/dev/null)" "$RUN/daemon.log"
fi

(cd "$ROOT/web" && FOUNDRY_API="http://127.0.0.1:$API_PORT" exec node_modules/.bin/vite preview --port "$UI_PORT" --strictPort) > "$RUN/ui.log" 2>&1 < /dev/null &
UI_PID=$!
write_state

ui_answers() { curl -fsS -o /dev/null "http://localhost:$UI_PORT/" 2>/dev/null; }
wait_for "the UI to answer" "$RUN/ui.log" "$UI_PID" ui_answers

echo "UI=http://localhost:$UI_PORT" >> "$RUN/state"
READY=1
cat "$RUN/state"
