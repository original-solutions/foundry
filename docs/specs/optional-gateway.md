# Optional gateway

Product: Foundry. A change to P1's sessions and models (D9), and the first step towards running other agent CLIs.

Status: approved 2026-12-03. Drafted from a brainstorm the same day. Claude, Gemini and Grok said ready after three rounds (Sol was not run). After the council, a measurement changed the login check's order (logged out exits 1), and the gateway health task's no-URL rule was added. See [docs/specs/README.md](README.md) for build status.

## Why

Foundry is open source, but a session cannot start without a model gateway. `Sessions::gateway_now` refuses every start, manual or factory, when `FOUNDRY_GATEWAY_URL` or the `gateway` secret is missing (`crates/foundryd/src/sessions/mod.rs:910`). `launch` then sets `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` on every child (`mod.rs:946`), and those override any login Claude Code has. Someone with plain Claude Code and no CLIProxyAPI cannot use Foundry at all.

This is step 1 of three. Step 2 adds Codex CLI, and its spec is [agent-providers.md](agent-providers.md). Step 3 adds Grok Build, and its spec is [grok.md](grok.md). Gemini (`agy`) waits for its own spec: it says when it needs a person ([antigravity-contract.md](../antigravity-contract.md)). Each later step gets its own spec. This one changes Claude only.

## Goal

A machine with no gateway runs Claude Code on an account signed in on that machine, for manual sessions and factory runs alike. [ai-accounts.md](ai-accounts.md) (A6) says which account a start uses; this spec was written when a machine had one login. A machine with a gateway works exactly as it does today.

Exit criterion: on a machine installed without `FOUNDRY_GATEWAY_URL`, where `claude auth login` has been run as the service user, a manual session and a factory run both start, reach idle and run to the end. Neither child has `ANTHROPIC_BASE_URL` or `ANTHROPIC_AUTH_TOKEN` from Foundry, and the machine shows no "Gateway unhealthy" item.

## Scope

In:

- Starting Claude Code with no gateway variables when the machine has no gateway URL.
- Refusing that start, with a sentence that says how to fix it, when Claude Code is not logged in.
- No "Gateway unhealthy" item on a machine with no gateway URL.
- The docs and invariants that say every session goes through the gateway.

Out:

- Any CLI other than Claude Code. Steps 2 and 3.
- Choosing the agent per session. The `agent` field and its `*_SINCE` constant come with step 2.
- Choosing gateway or no gateway in the UI. A machine's mode follows its install environment, as `FOUNDRY_GATEWAY_URL` does today.
- Showing other machines' modes. Each machine's mode is local. Showing it fleet-wide needs a wire field, and nothing needs it yet.
- Passing more variables from the installing shell into the service (`ANTHROPIC_API_KEY`, `CLAUDE_CODE_USE_BEDROCK` and the like). A person who wants them sets them in the service's environment by hand. `service.rs` keeps copying only `PATH`, `FOUNDRY_GATEWAY_URL`, `FOUNDRY_PORT` and `CLAUDE_CONFIG_DIR`.
- Counting usage or limits of a machine on its own login. The gateway's cooldown view does not cover it.
- A provider's own API key. A person adds one as an account ([agent-providers.md](agent-providers.md), AP19). Foundry runs vendors' CLIs and never calls a model API itself.

## Decisions

| # | Question | Decision |
|---|---|---|
| G1 | Which mode a machine is in | Gateway when the URL is set and not empty. The URL is `FOUNDRY_GATEWAY_URL`, or the machine's `gateway-url` value stored from its settings page; `FOUNDRY_GATEWAY_URL` wins when both are set ([ai-accounts.md](ai-accounts.md), A12). Otherwise each start runs on the account it chose ([ai-accounts.md](ai-accounts.md), A6). G2 and G3 read "the URL" as either source |
| G2 | A URL with no `gateway` key, or a store that cannot read it | Refused, with today's sentence. A half-set gateway is a mistake. Falling back to the login would put the work on a different account without saying so |
| G3 | A `gateway` key with no URL | The account the start chose. The key is not used, and the daemon logs once at start that it is set but unused |
| G4 | What a start without a gateway adds to the child's environment | Nothing for models. The child inherits the daemon's environment, as it does today, so anything set in the service's environment reaches Claude Code. Factory variables (`GH_TOKEN` and the rest) are added as today. Two Anthropic credentials the child inherits are hidden as the gateway key is: a non-empty `ANTHROPIC_API_KEY` on every start, and a non-empty `ANTHROPIC_AUTH_TOKEN` on a start with no gateway (see "What a session was given"). No other inherited variable is held, so a `CLAUDE_CODE_OAUTH_TOKEN` set in the service's environment is not hidden |
| G5 | A machine where Claude Code is not logged in | Each start on a machine with no gateway first runs the session's `claude` command with `auth status --json`, in the environment the session gets minus the factory variables. Only `"loggedIn": true` with exit 0 lets the start go ahead. Measured on Claude Code 2.1.322 with an empty config directory and no Anthropic variables: it prints `"loggedIn": false` and exits 1, so a `false` answer is read whatever the exit code. Without this check the session would sit on Claude Code's login screen in `Starting` forever, because `Starting` never turns stuck (`sessions/state.rs:122`), and a factory run would wait on it (`factory/runs/building.rs:303`). The check fails closed: any answer it cannot read refuses the start. Only a CLI that prints `true` while logged out would get past it, and the first contract test rules that out before any code is written. The same check also runs at daemon start and every 5 minutes, and while the last check did not answer logged in (`true` with exit 0) the machine lists a "Claude Code logged out" item (see Health) |
| G6 | Gateway health | No URL means no read and no item. With a URL and a `gateway-management` key, health works as today. A URL with no `gateway-management` key reads no health and raises no item: Foundry takes it as a gateway that is not CLIProxyAPI ([onboarding-personas.md](onboarding-personas.md), OP7). With no URL the login check of G5 raises its own item instead; with a URL that check never runs |
| G7 | Factory runs on a machine with no gateway | Same as on one with a gateway: the factory's model through `--model`, its effort through the flags it gives today. They run on the account A6 chooses with no pick, and on its limits ([ai-accounts.md](ai-accounts.md), A8) |
| G8 | A fleet that mixes the two | Allowed. Nothing about the mode crosses the wire, so there is no protocol change |

The `Starting` hole in G5 also exists for any other reason a session never sends `SessionStart`. Making `Starting` turn stuck after 10 minutes would close it for good, but it changes P1's state table for every session. It stays out of this change. The login check covers the cause this change adds.

## How it works

### The gateway a start uses

`gateway()` (`sessions/mod.rs:183`) returns one of three outcomes:

- a gateway, when the URL and the key are both there, as today;
- no gateway, when the URL is missing or empty, whatever the key;
- refused, when the URL is there and the key is missing or cannot be read, with today's text.

`gateway_now` passes that on, and `start` carries an `Option<Gateway>`. `launch` adds `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` only from `Some`.

At daemon start (`daemon.rs:250`) the same function decides what is logged. No URL and no key logs "sessions run on Claude Code's own login: FOUNDRY_GATEWAY_URL is not set". No URL with a key logs "the secret gateway is set but FOUNDRY_GATEWAY_URL is not, so the key is not used". A refusal logs as today.

### The login check

Before writing any session file, a start with no gateway runs `config.claude` followed by `auth status --json`. It runs per account directory: under the sign-in directory the start chose, with `CLAUDE_CONFIG_DIR` set to it (nothing is set for a default-login account), and the 5-minute check runs once for each directory the machine holds ([ai-accounts.md](ai-accounts.md), A6 and "The account record"). The child gets the environment the session would get, with the factory variables left out, and stdin from `/dev/null`. Its stdout and stderr are captured, never inherited, so nothing it prints reaches the daemon's own output. It is killed if it has not exited within 10 seconds.

The answer is read in this order, and the first match decides:

1. The command could not be started, or was killed at 10 seconds: refused, "sessions cannot start: Claude Code's login could not be checked; see the daemon log".
2. Stdout is not a JSON object, or its `loggedIn` is missing or not a boolean: refused with the same sentence, whatever the exit code.
3. `loggedIn` is `false`, whatever the exit code: refused, "sessions cannot start: Claude Code is not logged in on this machine (run `claude auth login` as the user foundryd runs as)".
4. `loggedIn` is `true` and the exit code is not 0: refused with the could-not-be-checked sentence.
5. `loggedIn` is `true` and the exit code is 0: the start goes ahead.

Both refusals are `SessionError::Refused`. The log line for case 1, 2 or 4 names the case (spawn failed, timed out, not JSON, no `loggedIn`, exit code with `true`) and nothing else. It never holds stdout, stderr or a `serde_json` error message, since each can quote an account name.

A manual start shows the sentence where a refused start shows it today. A factory start that is refused goes the way one refused for a missing gateway key goes today.

### What a session was given

`claude::given_json` (`sessions/claude.rs`) takes the gateway key as an `Option`. With none, and no inherited credential (below), the given file holds only `GH_TOKEN` on a factory session, and `{}` on a manual one. `read_given` already reads any object of strings, so adoption and the hiding of secrets in factory text change only in what they are handed.

Each start also reads two Anthropic credentials from the daemon's own environment, as the child inherits it, that the child gets from there and not from Foundry. A non-empty `ANTHROPIC_API_KEY` on every start, and a non-empty `ANTHROPIC_AUTH_TOKEN` on a start with no gateway, join the session's given values and its given file, each under its own name, beside the gateway key and `GH_TOKEN`. An unset or empty variable adds nothing, and nor does one that is only white space, since a held space would hide every space in the session's text. So a manual session with no gateway and neither variable still writes `{}`, and a factory one only `GH_TOKEN`. With a gateway, `ANTHROPIC_AUTH_TOKEN` in the given file stays the gateway key, since the child's own is the gateway's. A daemon that adopts the session holds them again from the given file. No other inherited variable is held: a `CLAUDE_CODE_OAUTH_TOKEN`, or a Bedrock or Vertex credential, set in the service's environment still shows in the clear. What the child inherits does not change (G4).

### Health

`gateway::Reader` reads nothing and reports no health while it has no URL, an empty one included, and it does not read the `gateway-management` secret then. Its `run` task stays running in that case: a service task that returns ends the daemon (`daemon.rs:443`). Its `Source::items` returns no item for that case. A URL that is set with no `gateway-management` key is `NotSet`: no request is sent and `Source::items` returns no item for it either, since Foundry takes it as a gateway that is not CLIProxyAPI. Its pool still reads as unknown, not as no gateway ([pool-pressure.md](pool-pressure.md), PP2).

A machine with no URL watches its login instead, so a lapsed or revoked login is seen before a start fails. `sessions::claude::Login` runs the start's check (`logged_in`: the same command, environment, 10-second limit and five-case reading) once at daemon start and then every 5 minutes, not every 10 seconds as the gateway is read, since each check starts a `claude` process. Each 5-minute check is awaited before the next is due, so two of them never overlap. A start's own check counts as one too and may run alongside a 5-minute one; the answer of the check that began last is kept.

While the kept answer is "not logged in" or "could not be checked", the machine lists one item of kind `claude_logged_out`, id `claude_logged_out:<machine id>`. Its text names the machine's default login, the one `claude auth login` makes for the user foundryd runs as, and is not the start refusal's sentence, since the item is about that login only: "Claude Code's default login on this machine, the one `claude auth login` makes for the user foundryd runs as, is not logged in", or "Claude Code's default login on this machine, the one `claude auth login` makes for the user foundryd runs as, could not be checked; see the daemon log". What to do is to run `claude auth login` as the user foundryd runs as, or to read the daemon log. The item is raised by the machine it is about and shows in that machine's list only, as "Gateway unhealthy" does. It carries `no_account` when the login is out and the machine lists no other Claude account, and the default login is not disabled; only then does the task box say that none is signed in. A disabled account is brought back with Enable, not with a sign-in. It has no retry action. It clears at the next check that answers logged in, whether the 5-minute one or a start's. It is not listed while a start with no account picked would run on another account of the machine that is Ready or At limit, such as one signed in from Settings › AI accounts. An account that is signed out, disabled or removed does not hide it, and neither does one At limit whose own login the last check found logged out. With a URL the check never runs and the item is never listed. The page names the kind "Claude Code logged out" ("machines logged out" for several) and shows it on one line. An older page shows the raw kind, so a mixed fleet needs no wire change.

## Changes to other documents

This list is what this spec changed when it landed, quoted as it was then. [ai-accounts.md](ai-accounts.md) has since reworded the `AGENTS.md` invariant, D9, the `P3-settings.md` line and the install line: where they said the machine's own login, they now say the account the start chose (A6). The line this spec added to the ADR folder's list is left out below, because that list no longer exists.

- `AGENTS.md`, Invariants: "every model call it makes goes through the gateway: `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` are set on every session" becomes "every model call it makes goes through the gateway when the machine has one (`ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` are set on the session), and through that machine's own Claude Code login when it has none".
- `P1-core.md`:
  - D9 becomes "A machine with a gateway runs every session through it (`ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`), as the `ccp` alias does. A machine without one runs Claude Code on its own login. See [optional-gateway.md](optional-gateway.md)".
  - Under Sessions, "started in the workspace's worktree with the gateway variables set" gains "when the machine has a gateway".
  - Under Security, the line on the gateway keys starts "A machine with a gateway keeps…".
  - Acceptance criterion 4 becomes "A session started in a workspace on a machine with a gateway runs Claude Code through it. One on a machine without a gateway runs it with neither `ANTHROPIC_BASE_URL` nor `ANTHROPIC_AUTH_TOKEN` set by Foundry, and anything the daemon's own environment holds, those two names included, still reaches it. Both are checked by the environment of the running process".
- `P3-settings.md`, under "Gateway key at each start": "A missing URL refuses the start" becomes "A missing URL means the machine runs Claude Code on its own login (see [optional-gateway.md](optional-gateway.md))".
- `docs/install.md`: the gateway steps become optional, with one line for the other path: "No gateway: run `claude auth login` as the user foundryd runs as, and leave `FOUNDRY_GATEWAY_URL` unset". `install` keeps the variable from an existing service file when the shell does not set it, so the section also says that taking a machine off its gateway means removing `FOUNDRY_GATEWAY_URL` from that file and restarting the service.
- `docs/specs/README.md`: a row for this spec.
- A new ADR, with the next free number on `main` (0097 today), named `a-machine-without-a-gateway-uses-its-own-login`, records G1, G2 and G5. Its `## Code` list names `crates/foundryd/src/sessions/mod.rs` and `crates/foundryd/src/gateway.rs`.
- `crates/foundryd/tests/claude_contract.rs`: the file's opening says every test needs `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` set. It gains that the tests for this spec run with both removed from their child.

The README section from #940 says Foundry drives each vendor's CLI. It needs no change here.

## Testing

Tests come first, as for every change.

- `gateway()`: no URL gives no gateway whether the key is set, missing or unreadable. URL and key give the gateway. URL with no key, or an unreadable store, refuses with today's text.
- `test_env.rs`: `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` join `VARS`, so a test run from a gateway shell or a factory build session inherits neither. Without this the no-gateway test below fails there, and the fake agent prints the live gateway key into the failure. The `sessions/factory.rs` test helper whose doc comment (~line 4391) says the gateway variables are kept is updated to match.
- Sessions, with the fake agent (`sessions/tests.rs` already prints the child's environment):
  - a start with no gateway, from a daemon whose environment lacks both variables, gives a child with neither;
  - a start with a gateway is unchanged;
  - a fake `claude` whose `auth status --json` prints `"loggedIn": false` and exits 1 refuses the start with the not-logged-in sentence, writes no session file and no record, and so does one that prints `false` and exits 0;
  - one that prints `true` starts;
  - one that prints `"loggedIn": true` and exits non-zero, prints text that is not JSON, prints `{}` or a non-boolean `loggedIn`, or does not exit within 10 seconds refuses with the could-not-be-checked sentence, and the log line holds none of its output;
  - a start with a gateway never runs `auth status`.
- Factory sessions (`sessions/factory.rs`): a start with no gateway writes a given file with only `GH_TOKEN`, and a final message holding that token is still hidden. A refused login check ends the run's start the way a missing gateway key does.
- Adoption: a session started with no gateway, adopted by a restarted daemon, holds the values its given file names and no gateway key.
- `gateway.rs`: no URL raises no item, whether `gateway-management` is set or not. A URL with no management key raises no item and sends no request.
- `crates/foundryd/tests/daemon.rs`: a `foundryd` started with no URL and with `ANTHROPIC_BASE_URL` set to a test value in its own environment (through `Fixture`, which sets variables on the child it spawns) starts a session whose fake `claude` sees that same value, so Foundry neither sets nor strips it. This test lives here, not in `sessions/tests.rs`, because there the daemon is the test process and setting the variable would need a process-wide `set_var`.
- `crates/foundryd/tests/daemon.rs`: two tests assert the old rule and change.
  - `a_session_start_without_a_gateway_is_refused_naming_what_is_missing` becomes a start with no URL and a fake `claude` on `PATH` whose `auth status` says `false`, refused with the not-logged-in sentence.
  - `a_daemon_with_no_gateway_url_lists_gateway_unhealthy_naming_it` becomes `a_daemon_with_no_gateway_url_or_no_management_key_lists_no_gateway_item_and_one_with_a_key_does`: a daemon with no URL, and one with a URL and no `gateway-management`, list no `gateway_unhealthy` item, and one with a URL and a stored `gateway-management` still lists it.
- Contract (`crates/foundryd/tests/claude_contract.rs`, `#[ignore]`, `FOUNDRY_CONTRACT=1`), written and run before the code. Each removes `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` from its child:
  - `claude auth status --json` with an empty `CLAUDE_CONFIG_DIR` reports `"loggedIn": false` and exits 1;
  - with the machine's logged-in config it reports `true`;
  - Claude Code started through the holder, as the file's other tests start it, with a logged-in config, sends `SessionStart` to its hook.

  If the first test shows anything but `false`, the build stops and asks on the issue before writing code.

## Acceptance criteria

1. On a machine with no `FOUNDRY_GATEWAY_URL` and a logged-in Claude Code, a manual session starts and reaches idle. Foundry set neither `ANTHROPIC_BASE_URL` nor `ANTHROPIC_AUTH_TOKEN` in its process.
2. On that machine a factory run starts, builds and opens its pull request.
3. On a machine with no gateway and no login, a manual start shows "Claude Code is not logged in on this machine". A factory run does not start there, and no session sits in `Starting`.
4. That machine shows no "Gateway unhealthy" item.
5. A machine with a gateway behaves as before. A machine with a URL and no key still refuses starts.

## Cut

One issue. Code: `crates/foundryd/src/sessions/mod.rs`, `sessions/claude.rs`, `gateway.rs` and `daemon.rs`. Tests: `sessions/tests.rs`, `sessions/factory.rs`, `gateway.rs`, `src/test_env.rs`, `tests/daemon.rs` and `tests/claude_contract.rs`. Documents: every file under "Changes to other documents". The contract tests are run by hand and pasted into the pull request, as `AGENTS.md` asks.
