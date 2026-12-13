# AI accounts

Product: Foundry. A change to P1's sessions (D9), to P3's settings, and to the machine mode set by [optional-gateway.md](optional-gateway.md).

Status: draft 2026-12-13. Drafted from a brainstorm the same day. A council of five models (Claude Fable, Gemini, Grok, Astra, GLMu) said ready after three rounds, with no blocker standing. The vendor terms it rests on were re-fetched on 2026-12-13 (see "Terms this rests on"). See [docs/specs/README.md](README.md) for build status.

## Why

A machine runs Claude Code on one login: the CLIProxyAPI gateway when `FOUNDRY_GATEWAY_URL` is set at install, otherwise the service user's own `claude auth login`. Nothing in the UI shows or changes which. A person with two Claude subscriptions, or with a subscription on some machines and not on others, cannot say so anywhere, and the gateway, which most people will not have, is the only way to use more than one account.

Hosted tools show the alternative. Vims has an "AI accounts" page with a list of accounts for each provider. T3 Code gives each account its own CLI home on a host. Foundry should let a person add their subscriptions in Settings, see which machines hold each one and whether it is ready, choose a default model, and pick an account and model when starting a session.

## Goal

A person adds a Claude subscription from Settings by signing in through Anthropic's own flow on the machines they choose. Each new session runs on the preferred account signed in on its machine, or on one the person picks. When that account cannot be used, the start says why and never moves the work to another account on its own. Foundry never reads, stores, copies or sends a model credential.

Exit criterion: on a fleet of two machines with no gateway, a person:

- adds two Claude accounts, one signed in on both machines and one on the first machine only;
- starts a manual session on each machine with no account chosen, and sees it run on the first account in the preference order;
- starts one on the first machine with the second account chosen, and sees it run on that account;
- disables the first account, and sees a new session on the second machine refused because no enabled account is signed in there;
- resumes the earlier session and sees it run on the account it started on.

No file Foundry writes, and no record, log line or API response, holds a token.

## Scope

In:

- Claude accounts: adding, signing in on more machines, Disable, Remove, status, and the preference order.
- The account a session starts on, for manual sessions and factory runs.
- Default provider, model and effort for manual sessions, and a picker in New Session.
- The gateway as a per-machine mode that can be set from the UI.
- A registry and picker built so later providers fit without reshaping them.

Out:

- Codex, Grok and Gemini accounts. Each comes with the spec that adds its CLI (step 2 and on, in [optional-gateway.md](optional-gateway.md)). That spec also decides, for its vendor, whether unattended factory work may run on a subscription. OpenAI and xAI point automation at API keys.
- Usage bars and reset times. See "Later: usage from the status line".
- Switching to another account when one hits its limit, at start or during a session.
- Deleting an account's directory from the UI.
- A per-project default account or model.
- Any change to what is behind a gateway.

## Terms this rests on

Re-fetched on 2026-12-13. The full report, with sources, is kept with the brainstorm.

- Anthropic, [Claude Code legal and compliance](https://code.claude.com/docs/en/legal-and-compliance): "developers may not collect, store, or intermediate Claude.ai credentials or session tokens — sign-in to a Claude account must complete through Anthropic's own flow." The same page does not prevent "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription, including where a platform hosts Claude Code".
- Anthropic, [authentication](https://code.claude.com/docs/en/authentication): "To stay signed in to multiple accounts at once, such as work and personal accounts, give each account its own configuration directory."
- Anthropic, [Usage Policy](https://www.anthropic.com/legal/aup): prohibits "create multiple accounts, to avoid detection, circumvent product guardrails", and reselling or proxying access "including services that route requests through consumer subscriptions".
- OpenAI, Google and xAI each prohibit getting around rate limits. OpenAI's Codex CI guide says of `auth.json`: "Do not share the same file across concurrent jobs or multiple machines."

So an account is signed in on each machine through the vendor's flow, Foundry holds no token, and no rule picks a second account because the first hit its limit.

## Decisions

| # | Question | Decision |
|---|---|---|
| A1 | What an account is | One vendor identity, signed in on one or more machines. Each sign-in is a Claude Code configuration directory, `$FOUNDRY_HOME/accounts/<local id>`, on the machine that holds it, made by the unmodified `claude auth login` |
| A2 | Who holds the credential | Claude Code, in that directory, as it does for any login. Foundry starts the sign-in and reads the status. It never reads, copies or sends a token |
| A3 | The identity key | The pair (organisation id, email) that `claude auth status --json` prints as `orgId` and `email`, carried on the wire as one string, `<orgId>/<email>`, so it can be a set member and a start's account pick. Two sign-ins with one email in different organisations are two identities. The output has no account id: measured on 2026-12-13 with Claude Code 2.1.336, a claude.ai login prints `loggedIn`, `authMethod`, `apiProvider`, `analyticsDisabled`, `projectsDirectory`, `configDirectory`, `loginExpiresAt`, `consoleProfileSignInOffered`, `email`, `orgId`, `orgName`, `subscriptionType`, `storedClaudeAiLogin`, `planTier` and `storedLoginOrganizationUuid`. A login through `ANTHROPIC_AUTH_TOKEN` prints no `email`, so it has no identity. Plan is a display field |
| A4 | What Foundry reads from `auth status` | An allowlist: `loggedIn`, `email`, `orgId`, `subscriptionType` and `planTier`. Every other field is ignored. The raw JSON is never stored or logged |
| A5 | Where the account list lives | Each sign-in is a record written by the machine that holds it (`AccountRecord`). The preference order, the Disabled set, the Removed set and the manual-session defaults are `SharedSettings` fields, numbered by the acting coordinator like every shared setting |
| A6 | Which account a start uses | The account the person picked, if any. Otherwise the first identity in the preference order that is not Disabled and has a sign-in on the target machine. That identity's sign-in on the machine must be Ready, or the start is refused with the reason. A sign-in that is Signed out, At limit or Failed is never skipped |
| A7 | No account at all | A machine with no account and no gateway refuses manual starts and factory runs with "no Claude account is signed in on <machine>". A machine whose service user was already signed in keeps working, because that sign-in is listed as an account (A13) |
| A8 | The factory | Follows A6 with no pick. A refused start pauses the run with the reason, as a missing gateway key does today. It never starts on another account |
| A9 | Status of a sign-in | Ready, Signed out, At limit or Failed, observed by the machine that holds it. The start rule (A6) reads only that machine's own row. The fleet page shows every machine's status beside the identity, naming the machine |
| A10 | At limit | Set when a session on that sign-in sends `StopFailure` with `"error": "rate_limit"`. Cleared by the next completed model turn on that sign-in. "Try again" lets one start go ahead and leaves At limit in place until that turn completes. An `auth status` check never clears it. Nothing in v1 supplies a reset time (`StopFailure` documents none), so v1 has no timed clear |
| A11 | A session's account | Every session records its identity and its directory. A resume uses that directory, and is refused with the reason if the directory is gone or now holds another identity. Changing account means a new session |
| A12 | The gateway | A per-machine mode, outside the account list. When it is on, every Claude session on that machine goes through it, as today, and the account list does not apply there. The model and effort defaults still do |
| A13 | Upgrade | A machine installed with `FOUNDRY_GATEWAY_URL` keeps its gateway, unchanged. A machine whose service user is signed in to Claude Code in its default location gets that sign-in listed as an account ("default login"), placed by identity in the order. New installs have no gateway |
| A14 | Remove | Removes the identity from Foundry: it joins the Removed set, and each machine marks its rows removed. The directories stay, with their sign-in and transcripts, and running sessions are untouched. An offline machine marks its rows when it next joins. Disable is the immediate fleet-wide stop. The default location (`~/.claude` or `CLAUDE_CONFIG_DIR` from the service) is never deleted |
| A15 | Re-adding | Signing in to an identity that has a kept directory on that machine reuses that directory, and the identity leaves the Removed set |
| A16 | The same identity twice on one machine | Refused. The new directory, which was never used, is deleted, and the person is told which existing sign-in holds that identity |
| A17 | A separate home | Each account directory is its own Claude Code home. User-level `CLAUDE.md`, MCP servers and commands in the default location do not follow into it. Settings says so beside "Add account". Hooks do not depend on it: Foundry registers them through the per-session `--settings` file |
| A18 | Defaults and picker | Manual sessions take the default provider, model and effort from `SharedSettings`. New Session has a picker: a provider rail (Claude only until another provider exists, with no empty sections), a model list from a static per-provider catalogue plus free text, and effort. The factory keeps its own model and effort settings |
| A19 | Mixed fleets | The account record and the new settings fields come under `ACCOUNTS_SINCE`. A machine below it runs as today. A start with an explicit account choice sent to it is refused, not run on its legacy login |

## How it works

### Adding an account and signing in

Settings › AI accounts lists providers. Claude's section has "Add Claude account", which asks for a machine. The machine must be online. Foundry makes a new directory there, `$FOUNDRY_HOME/accounts/<local id>`, mode `0700`, and opens an ordinary terminal session on that machine running `claude auth login` with `CLAUDE_CONFIG_DIR` set to it. The person finishes the sign-in in Anthropic's flow, in their browser.

When the terminal exits, the machine runs the start's login check (`claude auth status --json`, the five-case reading in [optional-gateway.md](optional-gateway.md), G5) under that directory. Only a logged-in answer writes an `AccountRecord`, and only after A15 and A16 are applied. Any other answer writes nothing. A directory that never produced a record is swept at the next daemon start. A directory a record names, including a removed one, is never swept.

The terminal's output is not kept for replay, since the sign-in prints a one-time code and URL.

"Sign in on another machine" on an identity's row does the same on the machine the person picks. When it finishes on a different identity than the row's, A16 applies to that machine, and the new sign-in is listed under the identity it actually is.

### The account record

`AccountRecord`, written only by its machine: owner (that machine), local id, provider (`claude`), identity key, email, plan, directory, `default_login`, status, `at_limit` (the session's id and name, while the status is At limit), `removed`, and its version. No field holds a secret. Each machine runs the 5-minute login check from optional-gateway.md once per directory it holds, and writes a new version when the status changes. A check that cannot be read leaves the status as it was (G5 case 1, 2 or 4 does not turn Ready into Signed out). An answer of not logged in does.

### Choosing the account at start

A start carries an optional account pick (identity key). Without one, the machine applies A6 against its own records and the shared order. The refusal sentences are:

- "<email> is signed out on <machine>. Sign in again from Settings › AI accounts, or pick another account."
- "<email> hit its usage limit on <machine>. Try again, or pick another account."
- "<email> could not be checked on <machine>; see the daemon log."
- "No Claude account is signed in on <machine>."

A manual start shows the sentence where a refused start shows it today, with "Pick another account" and, for At limit, "Try again". A factory start that is refused pauses its run the way a missing gateway key does today. The factory never offers a pick.

The chosen directory is set as `CLAUDE_CONFIG_DIR` on the child, and written to the session's record beside its identity (A11). A start on a default-login account sets nothing, as today.

### The gateway

A machine's settings page gets "Model gateway": off, or a URL and key. The URL is a machine-local value stored with the machine's secrets through `POST /api/machines/{id}/secrets` under a new name, `gateway-url`. It is not a secret, but it belongs to that machine alone, and the page shows it as set or not set, as it does the key. The key uses the existing `gateway` name. `FOUNDRY_GATEWAY_URL` in the service's environment still counts, and wins when both are set, so an installed machine is unchanged. G1 to G3 of optional-gateway.md otherwise stand, with "the URL" meaning either source.

The page says, under the switch: "A gateway is for upstreams you are permitted to call. Anthropic's Usage Policy prohibits services that route requests through consumer subscriptions. Foundry does not check what is behind it."

### Settings and the picker

`SharedSettings` gains `accounts: AccountSettings`: per provider, `order: Vec<IdentityKey>`, `disabled: BTreeSet<IdentityKey>`, `removed: BTreeSet<IdentityKey>`, and `defaults: { provider, model, effort }`. An identity seen in a record and missing from the order is added at its end by the machine that saw it first, through a normal edit.

Settings › AI accounts shows each identity with its email, plan, the machines it is signed in on with each one's status, drag to reorder, Disable and Remove. It shows the defaults above the list, and the A17 note beside "Add account".

New Session replaces the free-text model field with the picker (A18), starting on the defaults. An "Account" line reads "<email> (automatic)" and opens a list of the identities signed in on the session's machine, each with its status. On a gateway machine the line reads "Gateway" and cannot be changed.

### Later: usage from the status line

Claude Code's status line input has `rate_limits.five_hour` and `rate_limits.seven_day`, each with `used_percentage` and `resets_at`, for Pro, Max and Ultra subscribers after the first API response ([status line docs](https://code.claude.com/docs/en/statusline)). A `statusLine` command in the per-session `--settings` file could send these to the daemon, which would give usage bars and a timed clear for A10 without a credential. It is left out of v1 because it replaces the person's own status line. It can come in once a wrapper runs the person's command and prints its output unchanged, with a test that `--settings` takes precedence over user configuration. Adopting it also widens "a session's state comes from Claude Code's hooks" to documented structured interfaces, which needs its own decision.

## Changes to other documents

- `AGENTS.md`, Invariants: the session line gains "on the account its start chose ([ai-accounts.md](docs/specs/ai-accounts.md)) when the machine has no gateway".
- `P1-core.md`, D9: "A machine without one runs Claude Code on its own login" becomes "...on the account chosen at start (see [ai-accounts.md](ai-accounts.md))".
- `optional-gateway.md`: G1 notes that the URL may also come from the machine's `gateway-url` value. The login check runs per account directory.
- `P3-settings.md`: the secrets route accepts `gateway-url`.
- `docs/install.md`: "No gateway: sign in from Settings › AI accounts" joins the existing `claude auth login` line.
- `docs/specs/README.md`: a row for this spec.
- A new ADR, with the next free number on `main`, named `foundry-never-holds-a-model-credential`, records A2, A6 and A10 and quotes the terms they rest on.
- `docs/feature-map/`: a new area file for AI accounts, written from a driven build.

## Testing

Tests come first.

- Selection (unit): A6 over every combination of picked or not, Disabled, Removed, absent on the machine, and each status. The case that matters most: the first identity is At limit and the second Ready, and the start is refused, not moved.
- Status (unit): `StopFailure` with `rate_limit` sets At limit. A completed turn clears it. Try again does not clear it. An unreadable check keeps the previous status. "Not logged in" sets Signed out.
- Identity (unit, fixture): the `auth status` parser reads the allowlist only, builds the key per A3, and drops every other field. A second sign-in of one identity on one machine is refused and its new directory deleted. Re-adding a removed identity reuses its directory.
- Removal (unit): Remove keeps directories, marks rows, leaves running sessions alone, and never touches the default location. The sweep deletes only directories that never produced a record.
- Resume (sessions, fake agent): a resume uses the session's recorded directory, and is refused when that directory is gone or now reports another identity.
- Environment (sessions, fake agent): a start on an account directory gives the child that `CLAUDE_CONFIG_DIR`, and a start on the default login gives none. A gateway machine is unchanged. No session file, record or log line holds a value from the fixture's token field.
- Mixed versions (unit): a start with an explicit account sent to a machine below `ACCOUNTS_SINCE` is refused.
- Wire: every new field round-trips, is skipped when empty, and parses from a copy written before the change.
- Web: the picker starts on the defaults; the Account line lists only identities signed in on the session's machine; a refused start shows its sentence with "Pick another account", and "Try again" for At limit; there are no empty provider sections.
- Contract (`crates/foundryd/tests/claude_contract.rs`, `#[ignore]`, `FOUNDRY_CONTRACT=1`), written and run before the code: `claude auth status --json` under a fresh `CLAUDE_CONFIG_DIR` after a sign-in reports the fields A3 needs, and two directories on one machine (macOS keychain included) report two separate identities. If either fails, the build stops and asks on the issue.

## Cut

Each line is one issue. The first comes first. The others can run side by side once it has landed.

| # | Issue | Depends on |
|---|---|---|
| 1 | Contract test (A3, A17). Proto: `AccountRecord`, `SharedSettings.accounts`, `ACCOUNTS_SINCE`, `wire.ts` | none |
| 2 | Daemon: sign-in session, the per-directory check, records, sweep, A14 to A16 | 1 |
| 3 | Daemon: selection at start (A6 to A11), refusals, the factory pause, resume binding | 1 |
| 4 | Daemon and web: `gateway-url`, the machine's gateway switch and warning (A12, A13) | 1 |
| 5 | Web: Settings › AI accounts and the New Session picker | 2, 3 |
| 6 | Docs: AGENTS.md, P1, optional-gateway, P3, install, the ADR, the feature-map area | 2, 3, 4 |
