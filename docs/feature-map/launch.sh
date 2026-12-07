#!/usr/bin/env bash
set -euo pipefail

ROOT="${1:?usage: launch.sh <checkout> <run-dir>}"
RUN="${2:?usage: launch.sh <checkout> <run-dir>}"
ROOT="$(cd "$ROOT" && pwd)"
mkdir -p "$RUN"
RUN="$(cd "$RUN" && pwd)"
BIN="$ROOT/target/debug"

(cd "$ROOT" && cargo build --locked -q -p foundryd -p foundry-holder -p foundry-fake-agent)
(cd "$ROOT/web" && node_modules/.bin/vite build --logLevel error)

free_port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1]); s.close()'; }

DATA="$(mktemp -d /tmp/fdfm.XXXX)"
chmod 700 "$DATA"
HOMEDIR="$RUN/home"
rm -rf "$HOMEDIR"
mkdir -p "$HOMEDIR/bin"

cat > "$HOMEDIR/agent.yaml" <<'YAML'
- hook: {event: SessionStart}
- print: "fake agent ready"
- wait_prompt
- hook: {event: Stop}
YAML
for _ in $(seq 50); do echo "- wait_input" >> "$HOMEDIR/agent.yaml"; done

printf '#!/bin/sh\nexec %s --script %s "$@"\n' "$BIN/foundry-fake-agent" "$HOMEDIR/agent.yaml" > "$HOMEDIR/bin/claude"
cat > "$HOMEDIR/tailscale" <<'SH'
#!/bin/sh
case "$*" in
ip) echo 127.0.0.1 ;;
"status --self --json") echo '{"Self": {"DNSName": "fm-machine.fm.invalid.", "TailscaleIPs": ["127.0.0.1"]}}' ;;
*) exit 1 ;;
esac
SH
chmod 755 "$HOMEDIR/bin/claude" "$HOMEDIR/tailscale"

API_PORT="$(free_port)"
UI_PORT="$(free_port)"

run_env() {
  exec env -u CLAUDE_CONFIG_DIR \
    FOUNDRY_HOME="$DATA" FOUNDRY_PORT="$API_PORT" FOUNDRY_SECRETS=file \
    FOUNDRY_TAILSCALE="$HOMEDIR/tailscale" FOUNDRY_GATEWAY_URL="http://gateway.invalid:8317" \
    HOME="$HOMEDIR" SHELL=/bin/sh PATH="$HOMEDIR/bin:$PATH" "$@"
}

printf 'sk-fm-not-a-real-key\n' | (run_env "$BIN/foundryd" secret set gateway) >/dev/null

REMOTE="$HOMEDIR/remote"
mkdir -p "$REMOTE"
g() { git -c user.name="Feature Map" -c user.email=fm@foundry.invalid -c commit.gpgsign=false -c init.defaultBranch=main "$@"; }
g -C "$REMOTE" init -q --bare remote.git
g -C "$REMOTE" clone -q remote.git src 2>/dev/null
echo demo > "$REMOTE/src/README"
g -C "$REMOTE/src" add .
g -C "$REMOTE/src" commit -q -m first
g -C "$REMOTE/src" push -q origin main

run_env "$BIN/foundryd" run > /dev/null 2> "$RUN/daemon.log" < /dev/null &
DAEMON_PID=$!

for _ in $(seq 600); do
  curl -fsS -o /dev/null "http://127.0.0.1:$API_PORT/api/state" 2>/dev/null && break
  kill -0 "$DAEMON_PID" 2>/dev/null || { tail -40 "$RUN/daemon.log"; exit 1; }
  sleep 0.1
done

curl -fsS -X POST -H 'content-type: application/json' \
  -d "{\"name\":\"demo\",\"repo\":\"$REMOTE/remote.git\"}" \
  "http://127.0.0.1:$API_PORT/api/projects" > /dev/null

(cd "$ROOT/web" && FOUNDRY_API="http://127.0.0.1:$API_PORT" exec node_modules/.bin/vite preview --port "$UI_PORT" --strictPort) > "$RUN/ui.log" 2>&1 < /dev/null &
UI_PID=$!

for _ in $(seq 300); do
  curl -fsS -o /dev/null "http://localhost:$UI_PORT/" 2>/dev/null && break
  sleep 0.1
done

cat > "$RUN/state" <<STATE
API_PORT=$API_PORT
UI_PORT=$UI_PORT
DAEMON_PID=$DAEMON_PID
UI_PID=$UI_PID
DATA=$DATA
UI=http://localhost:$UI_PORT
STATE
cat "$RUN/state"
