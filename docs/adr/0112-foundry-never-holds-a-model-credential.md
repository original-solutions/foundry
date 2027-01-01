# 112. Foundry never holds a subscription's credential

Status: accepted, 2026-12-16; amended 2026-12-24, 2026-12-28, 2026-12-29 and 2027-01-01

## Context

A person with more than one Claude subscription, or with a subscription on some machines and not on others, wants Foundry to run sessions on those accounts (`docs/specs/ai-accounts.md`). Until then a machine with no gateway ran every session on the one login of the user foundryd runs as ([97](0097-a-machine-without-a-gateway-uses-its-own-login.md)); this record replaces that part of 97. The easy builds all break a vendor's terms: Foundry could store each account's token and hand it to the session that needs it, or move a start to a second account when the first hits its limit.

The spec re-fetched the terms on 2026-12-13 (its "Terms this rests on"):

- Anthropic, Claude Code legal and compliance: "developers may not collect, store, or intermediate Claude.ai credentials or session tokens — sign-in to a Claude account must complete through Anthropic's own flow." The same page does not prevent "an end user from signing in to the unmodified Claude Code binary with their own Claude subscription, including where a platform hosts Claude Code".
- Anthropic, authentication: "To stay signed in to multiple accounts at once, such as work and personal accounts, give each account its own configuration directory."
- Anthropic, Usage Policy: prohibits "create multiple accounts, to avoid detection, circumvent product guardrails", and reselling or proxying access "including services that route requests through consumer subscriptions".
- OpenAI, Google and xAI each prohibit getting around their rate limits. OpenAI's Codex CI guide says of `auth.json`: "Do not share the same file across concurrent jobs or multiple machines."

The spec's conclusion: "So an account is signed in on each machine through the vendor's flow, Foundry holds no token, and no rule picks a second account because the first hit its limit."

An API key is not a subscription. The vendor issues it to be put in a program, and OpenAI names it as the way to authenticate automation. Foundry already kept one kind, the `gateway` key, as a machine secret. `docs/specs/agent-providers.md` extends that to a provider's own key.

## Decision

- The vendor's CLI holds a subscription's credential (A2). Each sign-in is its own Claude Code configuration directory, `$FOUNDRY_HOME/accounts/<local id>`, made by the unmodified `claude auth login` in an ordinary terminal with `CLAUDE_CONFIG_DIR` set to it. The person finishes the sign-in in Anthropic's flow, in their browser. Foundry starts the sign-in and reads the status. It never reads, copies or sends a token.
- Codex holds its own credential in the same way. Each sign-in is a folder with `CODEX_HOME` set to it, made by the unmodified `codex login`. Foundry reads only the exit code of `codex login status`, and never opens `auth.json`. When an account is signed in again, Foundry also compares the file's inode and time of change from before and after, because a sign-in the person cancelled leaves the old login, which still passes the status check. A cancel makes the same comparison once it has closed the terminal. When Codex had already replaced the login, the cancel is answered 409 and the sign-in goes on to its status check, because Foundry holds no copy of the old login to put back. A cancel after that check has failed is answered 200, and the failure keeps its reason (amended 2026-12-28).
- Antigravity holds its own credential, and Foundry reads only the exit code of `agy login --status`. A machine has one sign-in, made by the unmodified `agy --no-server` in an ordinary terminal, and the person finishes it in Google's flow. Foundry never opens the file that holds the sign-in, and drops the text the status command prints, because it has the person's email address. It writes no `AccountRecord` for that sign-in: a machine says only whether it is signed in.
- An added Antigravity account is a sign-in beside the machine's own, and has an `AccountRecord` (amended 2027-01-01, `docs/specs/antigravity-accounts.md`, AN1, AN6, AN7). Its folder is `agy`'s `HOME`, because `agy` has no variable of its own for where it keeps a sign-in. On Linux its environment is also kept away from the person's keyring, so the sign-in lands in that folder and not in a place two accounts share. The account is Ready when `agy login --status` ends with exit code 0 and a token file that is not empty is in the folder. Foundry reads that file's name and its details (device, inode, size, mode and times of change, as `FileStamp` holds them), and never opens it. When the account is signed in again, Foundry compares these from before and after, because a sign-in that was not finished leaves the old login, which still passes the status check. Any difference counts as a new login, also when only the file's mode was set again. Without opening the file, Foundry cannot tell that from a token written in place with its old size and old time: both move only the time of the last metadata change. Reading a new login as the old one would leave the account stopped after its person signed in. Reading the old one as new makes an account At limit or Failed Ready too early, and `agy` then shows its own message in the terminal when Google refuses a turn. The record holds the label the person typed and no address from Google.
- Grok holds its own sign-in, and Foundry reads only the file's details and never its content. Each sign-in is a folder with `GROK_HOME` set to it, made by the unmodified `grok login`. The sign-in is Ready when the command ended with exit code 0 and `auth.json` is there and is not the file that was there before. Grok has no command that says whether a sign-in works, so every five minutes Foundry looks whether `auth.json` is there and how long it is, and a turn that Grok's vendor refuses makes the account Failed. Remove marks the record and leaves the folder (`docs/specs/grok.md`, GK2, GK3, GK10).
- What Foundry reads from `claude auth status --json` is an allowlist: `loggedIn`, `email`, `orgId`, `subscriptionType` and `planTier`. The raw JSON is never stored or logged, and no field of an `AccountRecord` holds a secret.
- A start uses one account, picked by one rule (A6): the account the person picked, if any. Otherwise the first identity in the preference order that is not Disabled and has a sign-in on the target machine. That sign-in must be Ready, or the start is refused with the reason. A sign-in that is Signed out, At limit or Failed is never skipped, so no start moves to a second account because the first cannot be used. The factory follows the same rule with no pick, and a refusal pauses its run.
- At limit (A10) is set when a session on that sign-in sends `StopFailure` with `"error": "rate_limit"`, and cleared by the next completed model turn on that sign-in. "Try again" lets one start go ahead on the same account and leaves At limit in place until that turn completes. An `auth status` check never clears it. Nothing supplies a reset time, so there is no timed clear.
- A gateway stays a per-machine mode outside the account list (A12). Its settings page says the gateway is for upstreams the person is permitted to call, and that Anthropic's Usage Policy prohibits services that route requests through consumer subscriptions.
- An API key may be kept as a machine secret, as the `gateway` key is: in the secret store of the machine that uses it, added there by a person, and given to a session in its environment only. No record, log line, error or API response holds it. It is an account of kind `api_key` or `endpoint`. A subscription's token, a `CLAUDE_CODE_OAUTH_TOKEN`, a Codex access token and an `auth.json` are never kept this way.
- A start never moves from a subscription to a key by itself.

## Code

- `crates/foundryd/src/secrets.rs`: `storable`, `is_hidden_name`
- `crates/foundryd/src/accounts.rs`: `SignIns`, `start_codex`, `start_antigravity`, `start_antigravity_account`, `start_grok`, `remove_account`, `works_again`, `live_of`, `removed_of`, `sweep`
- `crates/foundry-proto/src/factory.rs`: `read_auth_status`, `RawAuthStatus`, `AuthStatus`, `SignIn`, `AccountRecord`, `AtLimit`, `AccountKind`
- `crates/foundryd/src/claude_auth.rs`: `CONFIG_DIR_VAR`
- `crates/foundryd/src/antigravity.rs`: `agy_env`, `AgyEnv`, `account_env`, `AccountEnv`, `account_signed_in`, `account_sign_ins`
- `crates/foundryd/src/grok_auth.rs`: `sign_in_file`, `signed_in`, `after_check`
- `crates/foundryd/src/codex_auth.rs`: `HOME_VAR`, `CONFIG`, `login_argv`, `login_file`, `signed_in`
- `crates/foundryd/src/sessions/account_choice.rs`: `rule`, `chosen`, `judged`, `barred`, `Refusal`, `Refusal::AtLimit`, `TurnEnd`, `after_turn`, `status_after`, `labelled_answer`, `check_codex`, `check_grok`
- `crates/foundryd/src/sessions/hooks.rs`: `RATE_LIMIT`, `limit_by`
- `web/src/MachineGateway.tsx`: `WARNING`
