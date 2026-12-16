# 97. A machine without a gateway uses its own login

Status: accepted, 2026-12-05. Superseded in part by [112](0112-foundry-never-holds-a-model-credential.md) and [ai-accounts.md](../specs/ai-accounts.md), 2026-12-16: the gateway URL is `FOUNDRY_GATEWAY_URL` or the machine's stored `gateway-url` (A12), so the install environment is no longer the only switch, and a start with no gateway runs on the account it chose (A6), where this record says Claude Code's own login. The rest stands.

## Context

A session could not start without a model gateway: every start, manual or factory, was refused when `FOUNDRY_GATEWAY_URL` or the `gateway` secret was missing, and every child got `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`, which override any login Claude Code has. Someone with plain Claude Code and no gateway could not use Foundry. [optional-gateway.md](../specs/optional-gateway.md) is the spec. These choices sit behind it.

## Decision

- A machine's mode is its install environment: it uses the gateway when `FOUNDRY_GATEWAY_URL` is set and not empty, and Claude Code's own login otherwise. There is no other switch, and nothing about the mode crosses the wire.
- A URL with no `gateway` key, or a secret store that cannot read it, refuses the start with the text it always had. A half-set gateway is a mistake, and falling back to the login would put the work on a different account without saying so. A key with no URL is not used, and the daemon says so once at start.
- A start with no gateway first runs the session's `claude` command with `auth status --json`, in the daemon's environment, with stdin from `/dev/null`, its output captured and a 10-second limit, before any session file is written. Only `"loggedIn": true` with exit 0 starts. `false` refuses as not logged in whatever the exit code, since a logged-out Claude Code exits 1. Anything else refuses as not checked. The log names only which case it was, never the command's output, which can quote an account name. Without the check a logged-out session would sit on Claude Code's login screen in `Starting`, which never turns stuck.
- With no URL the gateway's health is not read, its management key is not read, and no item is raised. The health task waits forever rather than returning, since a service task that returns ends the daemon.

## Code

- `crates/foundryd/src/sessions/mod.rs`: `gateway`
- `crates/foundryd/src/sessions/claude.rs`: `logged_in`
- `crates/foundryd/src/gateway.rs`: `Reader`
