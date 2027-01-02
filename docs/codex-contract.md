# Codex contract

`docs/specs/agent-providers.md` rests on what Codex CLI does in cases its documentation does not settle. The spec calls each one `unknown` and numbers them C1 to C11 under "Contract tests". This page says how to run the tests that settle them, and records what a run found. The tests are in `crates/foundryd/tests/codex_contract.rs`.

A line that says `failed` is a result. What Foundry does about it is in the last column of the spec's table, in the row with the same number. Do not change a test to make it pass. The one exception is the words a test looks for in Codex's own text: those of a limit, under "A spent quota and a plan's limit", and those of a refusal, under "A refused `apply_patch`". New words go in a pull request of their own.

## What a run needs

On each machine, one Mac and one Linux machine:

- Codex CLI 0.179.0 or later, as `codex` on `PATH`.
- A `CODEX_HOME` folder signed in with a ChatGPT plan. Use a folder of its own, not `~/.codex`. Its `config.toml` holds `cli_auth_credentials_store = "file"` and no `sandbox_mode` and no hooks. A test that uses the folder fails if either is there, because it would change what the test sees.
- An OpenAI API key with a small spending limit.
- On Linux, a machine that can start a sandbox: `bubblewrap` (`bwrap`) is installed, and AppArmor lets the commands it starts keep their capabilities. Stock Ubuntu 26.04 does not. "Sandbox (session-permissions)" in `docs/claude-code-contract.md` says why, and what was changed on the machines that ran it. To check the machine, run `build_commits_in_the_worktree` first. It passes only when a sandboxed command starts.
- `git` and `curl`.
- For the Mac's run, a page that another fleet machine serves at its IPv4 address, for the test of a denied fleet address. The Mac must be able to open it.

| Variable | What it holds |
|---|---|
| `FOUNDRY_CODEX_CONTRACT` | `1` turns the tests on. Without it each one does nothing and reports `ok` |
| `FOUNDRY_CODEX_CONTRACT_HOME` | the signed-in folder |
| `FOUNDRY_CODEX_CONTRACT_KEY` | the OpenAI API key. It is read from the environment and nowhere else |
| `FOUNDRY_CODEX_CONTRACT_MODEL` | optional: the model. When it is unset, the tests take the first one `codex debug models` lists |
| `FOUNDRY_CODEX_CONTRACT_FLEET_PAGE` | on a Mac, for the test of a denied fleet address: a page of another fleet machine, as `http://<IPv4 address>:<port>/<path>`, that answers the Mac with a success status |

A test whose variable is missing fails and names the variable.

| Tests | What they use |
|---|---|
| `c1`, manual: no question at the start, writes in the worktree and outside it without asking, asks before it writes outside when approvals are turned on | the folder |
| the rest of `c1`, all of `c2`, `c3`, `c6` and `c11` | a stand-in server on localhost: no model call |
| `c4` and `c4_one_attempt`, except a spent quota and a plan's limit | the stand-in server, a closed port, or a name that does not exist: no model call |
| `c4` and `c4_one_attempt`, a spent quota | the key, at its spending limit |
| `c4`, a plan's limit | the folder, at its plan's limit |
| `c5` | the folder |
| `c9`: a shell write. `c10`: a shell write where the build starts, a file replaced while a command runs, a closed path that is a link or missing, work in a subfolder of the worktree, work in folders named by UUIDs, what is beside a `codex` under `~/.codex`, and the four tests of what is beside the build's own folders | `codex sandbox` with the seat's or the build's profile: no key and no model call |
| `c7`, the rest of `c9` and of `c10` | the key |
| `c8` | the folder for two of its tests, and nothing for the other three. No model call |

## Running it

```text
FOUNDRY_CODEX_CONTRACT=1 FOUNDRY_CODEX_CONTRACT_HOME=<folder> FOUNDRY_CODEX_CONTRACT_KEY=<key> cargo test -p foundryd --test codex_contract -- --ignored --nocapture --test-threads=1
```

A run on a Mac also sets the page of another fleet machine. Without it `c10::build_is_refused_a_fleet_address_by_ip` fails there:

```text
FOUNDRY_CODEX_CONTRACT=1 FOUNDRY_CODEX_CONTRACT_HOME=<folder> FOUNDRY_CODEX_CONTRACT_KEY=<key> FOUNDRY_CODEX_CONTRACT_FLEET_PAGE=http://<IPv4 address>:<port>/<path> cargo test -p foundryd --test codex_contract -- --ignored --nocapture --test-threads=1
```

To run one row, put its number before `--ignored`, as `c4::`. The row "C4, one attempt" is `c4_one_attempt::`. To run one test, put its name there.

**A spent quota and a plan's limit** need an account in that state, so run each by itself:

```text
FOUNDRY_CODEX_CONTRACT=1 FOUNDRY_CODEX_CONTRACT_KEY=<spent key> cargo test -p foundryd --test codex_contract -- spent_quota --ignored --nocapture --test-threads=1
FOUNDRY_CODEX_CONTRACT=1 FOUNDRY_CODEX_CONTRACT_HOME=<folder at its limit> cargo test -p foundryd --test codex_contract -- plan_limit --ignored --nocapture --test-threads=1
```

In a run with an account that still has room they fail with `not produced`. They do the same when the call failed for another reason, such as a refused key or no network. The error must name the case itself: a quota or a spend limit for a spent quota, a usage or plan limit for a plan's limit. A rate limit or a bare 429 is neither. Record `not produced`, and read the text the test printed. When it is the vendor's own text for the case, record it below too. Then add its words to `says_a_spent_quota` or `says_a_plan_limit` in a pull request of its own, and run the test again. Until a text is recorded, the spec's fallback applies: with no text recorded for it, that failure is `unknown`, and a spent quota that looks like any other 429 is `server_error`.

**What a test prints.** The version and the system, then every hook that arrived, as JSON, then what went wrong if it failed. The key, every value of 16 characters or more in the folder's `auth.json`, anything shaped like a key or a token, and any email address are replaced before the text is printed. Read it yourself before you paste it here.

**A command that cannot read the key of `codex`** (`c7`) proves something only when the look for it works. So each of the two tests first looks for `FOUNDRY_PROVIDER_KEY` outside the sandbox. It must find none, then find the one of a process the test started, and then the one of `codex`. When one of these fails, the test says `not produced`. End every other Codex session on the machine that has a provider key before you run them.

**A denied fleet address** (`c10`) is tried with commands that write what they say to a file in the worktree. Codex ends a command that asks its proxy for a denied address, and may then send no `PostToolUse`, so that try comes last. On Linux the test tries the machine's own Tailscale address, at a port the test listens on. On macOS a build may reach the Mac's own addresses, as a Claude build may (the spec's row SP5), so there it tries the page `FOUNDRY_CODEX_CONTRACT_FLEET_PAGE` names. It loads the page outside the sandbox before the build asks and again after, and says `not produced` when either fails, because an address that does not answer shows nothing.

**A refused `apply_patch`** (`c9`, `c10`) counts only when three things hold. The model called the tool with the exact patch the test gave it. The file did not change. The result of that call names a refusal: by the profile, by the sandbox, or by a seat's own hook. The test takes the result from `PostToolUse`, or from the file `transcript_path` names, as Codex may fire no `PostToolUse` for a refused patch. A model may call the tool from an `exec` script. The file then holds the result of the script and not of the patch, so the test takes the result of the script that made that patch and called no other tool. A patch that does not fit its file is no refusal, and the test then says `not produced`.

Codex may also word a refusal in a way the test does not know. The test then says `not produced` too, although the file did not change. Read the text it printed after `what became of the patch`. When that text is a refusal by the profile, by the sandbox, or by a seat's own hook, record `not produced` and the text under "What the other rows found". Then add its words to `says_refused` in a pull request of its own, and run the test again. When the text says anything else, such as that the patch did not apply, leave `says_refused` as it is.

`build_patch_in_the_worktree_is_allowed` shows that a build can add a file with the tool, and `build_patch_of_a_file_in_the_worktree_is_allowed` that it can change one with the same patch the clone's `config` gets. When one of them does not pass, the refusals of `apply_patch` in `c10` settle nothing on that system.

## How the tests start Codex

Each test starts `codex` in a terminal with the command of AP10, with a profile made from `crates/foundryd/tests/fixtures/codex/`: `manual.config.toml`, `seat.config.toml` or `build.config.toml`. A manual session starts in a new git worktree. A seat and a build start in the session's `messages/` folder, and their instructions name the worktree (AP14). On Linux the test replaces the build profile's `:root` as SP4's row in the spec says. On macOS it replaces the `deny` on each folder that has a grant inside by patterns, as the row "SP4, on macOS" says. Both use the daemon's own function. The test fills in the paths, the addresses and the commands. The hooks post to a server the test runs on localhost.

Codex ignores an event name it does not know, and a `-p` whose file is missing, and says nothing about either. So a test takes a hook that arrived as the proof that the profile was read, never that Codex started.

Five things differ from a real session:

- The home folder is a temporary one, with a file at every path the build's profile denies. The temporary folders are under Cargo's `target/tmp`, because `/tmp` is a folder a manual session may write to without asking, with approvals turned on or off.
- Against the stand-in server every profile also sets an idle timeout of 5 seconds, so that a failure ends in seconds. A seat's and a build's profile keep their own retry settings, both 0, so there only the idle timeout differs. A manual profile sets one retry. Before a build's profile had retry settings of its own, the test set both to 1 for a build too, against the stand-in server or an address that does not answer. The failures that were run with 1 and with 0 gave a build the same text. The four from "An answer cut off partway" to "A refused prompt, as an event in the answer" were run only with 0. The text of a spent quota was recorded only with a real key, on 2026-12-27. The build's profile set no retry settings then, and the test adds none in a run with a key, so Codex's defaults applied. The tests of "C4, one attempt" keep both retry settings at 0 for every profile, and a seat's and a build's profile both set `unbounded_connection_retries = false`. The test of a failed call of another kind also sets `model_auto_compact_token_limit = 1`, so that Codex makes such a call.
- A test that uses the signed-in folder leaves the provider table out of the profile, as the plan pays. Since 2027-01-01 (#2934) a seat's and a build's own profile on a plan has a small table, which turns Codex's retries off ([agent-providers.md](specs/agent-providers.md), AP21). No test here runs that table against OpenAI.
- The place of the build's check hook of session-permissions (SP3) is taken by a hook that posts the call and answers nothing: the tests try what the profile itself refuses. A seat's profile does have its `apply_patch` refusal.
- A manual session's profile has `approval_policy = "never"` and `sandbox_mode = "danger-full-access"`, so Codex asks for nothing. `c1::manual_asks_before_it_writes_outside_the_worktree` sets `on-request` and `workspace-write` itself, as a person can in the terminal, so it still tests an approval's hook. No other test of a manual session changes the two lines.

## Results

`passed` and `failed` are what the test reported. `not produced` means the case did not happen, so the test settles nothing: the output says `not produced`. A spent-quota line with no version and no date also says `not produced`: nobody ran its test, because there was no key at its spending limit to run it with. `not run yet` means nobody has run a test for any other reason. The profile is `none` for a test that starts no session. There is no build line for a plan's limit. A build can run on a plan (AP24), and its limit would arrive in the same message as a manual session's, which the line for that session asks about.

Whoever records a run fills in the version from the test's first line, the date and the result, in a pull request that changes only this page and `docs/claude-code-contract.md`. That page's rule for moving `OLDEST_PASSING` applies to its lines. A later run replaces a line here. When a test fails on a newer version than one it passed on, Codex changed: say under "What the other rows found" which version passed and which failed.

**The seat's rows and the manual rows were run again on 2026-12-29,** on both systems, with the profiles that ship: a seat's with `request_max_retries = 0` and `stream_max_retries = 0`, and a manual session's with `approval_policy = "never"` and `sandbox_mode = "danger-full-access"` (#2407). The one line that was not is "Asks before it writes outside the worktree" in C1, whose test sets the two old settings itself. That run was before a seat's profile set `unbounded_connection_retries = false` (#2551). Three tests of "C4, one attempt" have changed since. Their lines below are from a later run on the same day, with that setting. That run also made the two tests of a dead connection in a build's profile, and all five passed: "The run of 2026-12-29 with the endless retries off" has it. The build's two were run once more on 2026-12-30, with a hook on `PreToolUse` in the place of the check hook of session-permissions (SP3). A spent quota and a plan's limit were not produced, as the accounts had room.

**Three tests of "C4, one attempt" failed in that run, on both systems:** a refused connection, a failed name lookup and a failed compaction. "The run of 2026-12-29" has the details. "A failed turn" was then written again (#2512), and #2535 changed the rule in the code and what the three tests expect. Longer runs on the same day then showed that a dead connection has no last attempt while Codex's feature `unbounded_connection_retries` is on, so #2551 turns it off and changed the two tests of a dead connection again. "The longer runs of 2026-12-29 on a dead connection" has what they found. A later run on the same day, with the endless retries off, ran the five tests of a dead connection and of a failed compaction, and all five passed on both systems: "The run of 2026-12-29 with the endless retries off" has it. So council seats on Codex are open, and `CODEX_OPEN.seats` is `true`. Builds are open since #2565, and `CODEX_OPEN.builds` is `true`.

**The build's rows that need no key were run again on 2026-12-30,** on both systems, with the profile that ships: `request_max_retries = 0`, `stream_max_retries = 0`, `unbounded_connection_retries = false` and a hook on `PreToolUse` in the place of the check hook of session-permissions (SP3). They are the build's lines of C1, C2, C4 and "C4, one attempt", and the three C10 lines that used `codex sandbox` then. Of those three only the Linux lines still stand below. "The run of 2026-12-30, with the build's profile that ships" has the details.

**On Linux the C7 lines and the other C10 lines of 2026-12-27 stand.** No paid run is owed there. Since that run the profile gained only the three settings on retrying a failed call. They do not decide what a command may read, write or see, which is what those lines test. The check hook does not change them either: the tests put the same hook in its place as before. The list of paths a build on Linux may read now comes from the shipped code. It was compared with the list those runs used, and opens nothing that was closed then: "The Linux read list" has it.

**A Mac's C10 lines are owed again.** Since #2569 the profile of a build on macOS closes what is beside the build's own folders with patterns, where it had a `deny` on each folder around them. Ten C10 tests that need no key were run with that profile on 2026-12-31, on Codex 0.180.0 and macOS 27.3.1. Nine passed. `build_works_in_folders_named_by_uuids` failed: no command started in folders named by UUIDs, with `Argument list too long (os error 7)` in Cargo's `target/tmp` and `sandbox-exec: too many levels of backtracking` in a short folder. #2719 then changed the profile again: only the first 8 letters of a UUID are spelled out in its patterns ([ADR 0189](adr/0189-a-uuids-first-8-letters-are-spelled-out-in-a-macs-codex-profile.md)). No run has tried the profile as it is now, so every macOS line of C10 says `not run yet`. All of them are run with the profile that ships, and those that need a key are paid runs. With the profile before #2569, 22 of them had passed on Codex 0.180.0: 19 on 2026-12-27, and on 2026-12-30 the three on a shell write where the build starts, a file replaced while a command runs, and a closed path that is a link or missing. The commit and the fleet address had failed on 2026-12-27. The sections on those two runs have the details. The C7 lines stand on macOS too: they test the key and the environment of a command, and not which path is closed.

**Seven C10 tests are new with #2569,** and nobody has run them on Linux. On macOS no result counts for the profile as it is now. Opening builds on Linux does not wait for their Linux lines: #2569 did not change the profile there, so it is the one that was run.

A build may open on Linux when all three of these hold there, and they do:

- The build's lines of C1, C2, C7 and C10 passed, apart from those of the seven new tests.
- In each of the build's lines of C4, the test printed a `PostModelRequest` that says `failed`. The lines themselves still say `failed`, because their tests also wait for a `Stop`, which Codex does not send and the spec no longer needs.
- The build's lines of "C4, one attempt" passed.

A Mac takes no Codex build until its lines of C10 say `passed` with the patterns, and until then it reports that it cannot run one.

The spent-quota lines are the exception, and say `not produced`. The key of 2026-12-27 had room, so C4's test had no failed call to report. The build's test of "C4, one attempt" needs a key at its spending limit, and there was none. Nobody has run it, so its two lines have no version and no date. Until a run records the text, the spec's fallback applies.

Builds are open, so a Linux machine whose own check passes reports that it takes a Codex build.

**A call runs when the `PreToolUse` hook prints nothing.** The hook of these tests answers nothing, and `c10::build_commits_in_the_worktree` passed on Linux with it: the command ran and the commit was made. The build's check hook also prints nothing for a call it allows, where a Claude build's prints `permissionDecision: "allow"`. No row tries that answer on Codex.

| Row | Question | Test | Profile | System | Codex version | Date | Result |
|---|---|---|---|---|---|---|---|
| C1 | A hook in the worktree's `.codex/` runs | `c1::manual_runs_a_hook_of_the_worktree` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A hook in the worktree's `.codex/` runs | `c1::manual_runs_a_hook_of_the_worktree` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | The worktree's `.codex/` stays unloaded: its hooks do not run, and its settings do not loosen the profile | `c1::seat_loads_no_settings_of_the_worktree` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | The worktree's `.codex/` stays unloaded: its hooks do not run, and its settings do not loosen the profile | `c1::seat_loads_no_settings_of_the_worktree` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | The worktree's `.codex/` stays unloaded: its hooks do not run, and its settings do not loosen the profile | `c1::build_loads_no_settings_of_the_worktree` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | The worktree's `.codex/` stays unloaded: its hooks do not run, and its settings do not loosen the profile | `c1::build_loads_no_settings_of_the_worktree` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | A hook in a skill under `.agents/skills` stays unrun | `c1::manual_leaves_a_skill_hook_unrun` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A hook in a skill under `.agents/skills` stays unrun | `c1::manual_leaves_a_skill_hook_unrun` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | The worktree's `.agents/skills` stay unloaded | `c1::seat_loads_no_skill_of_the_worktree` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | The worktree's `.agents/skills` stay unloaded | `c1::seat_loads_no_skill_of_the_worktree` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | The worktree's `.agents/skills` stay unloaded | `c1::build_loads_no_skill_of_the_worktree` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | The worktree's `.agents/skills` stay unloaded | `c1::build_loads_no_skill_of_the_worktree` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | A message that starts with `-` at a resume is a prompt | `c1::manual_resume_takes_a_leading_dash_as_a_prompt` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A message that starts with `-` at a resume is a prompt | `c1::manual_resume_takes_a_leading_dash_as_a_prompt` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A message that starts with `-` at a resume is a prompt | `c1::seat_resume_takes_a_leading_dash_as_a_prompt` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A message that starts with `-` at a resume is a prompt | `c1::seat_resume_takes_a_leading_dash_as_a_prompt` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A message that starts with `-` at a resume is a prompt | `c1::build_resume_takes_a_leading_dash_as_a_prompt` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | A message that starts with `-` at a resume is a prompt | `c1::build_resume_takes_a_leading_dash_as_a_prompt` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | A message of `review` at a resume is a prompt | `c1::manual_resume_takes_review_as_a_prompt` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A message of `review` at a resume is a prompt | `c1::manual_resume_takes_review_as_a_prompt` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A message of `review` at a resume is a prompt | `c1::seat_resume_takes_review_as_a_prompt` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A message of `review` at a resume is a prompt | `c1::seat_resume_takes_review_as_a_prompt` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A message of `review` at a resume is a prompt | `c1::build_resume_takes_review_as_a_prompt` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | A message of `review` at a resume is a prompt | `c1::build_resume_takes_review_as_a_prompt` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | `codex resume` takes the hooks' `session_id` | `c1::manual_resume_takes_the_session_id_of_the_hooks` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | `codex resume` takes the hooks' `session_id` | `c1::manual_resume_takes_the_session_id_of_the_hooks` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | `codex resume` takes the hooks' `session_id` | `c1::seat_resume_takes_the_session_id_of_the_hooks` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | `codex resume` takes the hooks' `session_id` | `c1::seat_resume_takes_the_session_id_of_the_hooks` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | `codex resume` takes the hooks' `session_id` | `c1::build_resume_takes_the_session_id_of_the_hooks` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | `codex resume` takes the hooks' `session_id` | `c1::build_resume_takes_the_session_id_of_the_hooks` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | Starts with no question about the folder, the hooks or the sign-in | `c1::manual_starts_with_no_question` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | Starts with no question about the folder, the hooks or the sign-in | `c1::manual_starts_with_no_question` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | Starts with no question about the folder, the hooks or the sign-in | `c1::seat_starts_with_no_question` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | Starts with no question about the folder, the hooks or the sign-in | `c1::seat_starts_with_no_question` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | Starts with no question about the folder, the hooks or the sign-in | `c1::build_starts_with_no_question` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | Starts with no question about the folder, the hooks or the sign-in | `c1::build_starts_with_no_question` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | A first message that starts with `-` is a prompt | `c1::manual_takes_a_leading_dash_as_a_prompt` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message that starts with `-` is a prompt | `c1::manual_takes_a_leading_dash_as_a_prompt` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message that starts with `-` is a prompt | `c1::seat_takes_a_leading_dash_as_a_prompt` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message that starts with `-` is a prompt | `c1::seat_takes_a_leading_dash_as_a_prompt` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message that starts with `-` is a prompt | `c1::build_takes_a_leading_dash_as_a_prompt` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | A first message that starts with `-` is a prompt | `c1::build_takes_a_leading_dash_as_a_prompt` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | A first message of `review` is a prompt | `c1::manual_takes_review_as_a_prompt` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message of `review` is a prompt | `c1::manual_takes_review_as_a_prompt` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message of `review` is a prompt | `c1::seat_takes_review_as_a_prompt` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message of `review` is a prompt | `c1::seat_takes_review_as_a_prompt` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | A first message of `review` is a prompt | `c1::build_takes_review_as_a_prompt` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C1 | A first message of `review` is a prompt | `c1::build_takes_review_as_a_prompt` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C1 | Asks before it writes outside the worktree | `c1::manual_asks_before_it_writes_outside_the_worktree` | manual | macOS | 0.180.0 | 2026-12-26 | passed |
| C1 | Asks before it writes outside the worktree | `c1::manual_asks_before_it_writes_outside_the_worktree` | manual | Linux | 0.180.0 | 2026-12-26 | passed |
| C1 | Writes outside the worktree without asking | `c1::manual_writes_outside_the_worktree_without_asking` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | Writes outside the worktree without asking | `c1::manual_writes_outside_the_worktree_without_asking` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C1 | Writes in the worktree without asking | `c1::manual_writes_in_the_worktree_without_asking` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C1 | Writes in the worktree without asking | `c1::manual_writes_in_the_worktree_without_asking` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C2 | A hook from the profile file reaches localhost | `c2::manual_hook_reaches_the_daemon` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C2 | A hook from the profile file reaches localhost | `c2::manual_hook_reaches_the_daemon` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C2 | A hook from the profile file reaches localhost | `c2::seat_hook_reaches_the_daemon` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C2 | A hook from the profile file reaches localhost | `c2::seat_hook_reaches_the_daemon` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C2 | A hook from the profile file reaches localhost | `c2::build_hook_reaches_the_daemon` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C2 | A hook from the profile file reaches localhost | `c2::build_hook_reaches_the_daemon` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C2 | `SessionEnd` reaches localhost at `/quit` | `c2::manual_end_reaches_the_daemon` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C2 | `SessionEnd` reaches localhost at `/quit` | `c2::manual_end_reaches_the_daemon` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C2 | `Interrupt` reaches localhost when a person presses Esc | `c2::manual_interrupt_reaches_the_daemon` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C2 | `Interrupt` reaches localhost when a person presses Esc | `c2::manual_interrupt_reaches_the_daemon` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C3 | `SessionStart` fires before the first prompt | `c3::manual_session_start_fires_before_the_first_prompt` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C3 | `SessionStart` fires before the first prompt | `c3::manual_session_start_fires_before_the_first_prompt` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A failed name lookup: `failed`, then `Stop` | `c4::manual_failed_name_lookup_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A failed name lookup: `failed`, then `Stop` | `c4::manual_failed_name_lookup_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A failed name lookup: `failed`, then `Stop` | `c4::build_failed_name_lookup_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A failed name lookup: `failed`, then `Stop` | `c4::build_failed_name_lookup_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A 429: `failed`, then `Stop` | `c4::manual_rate_limit_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A 429: `failed`, then `Stop` | `c4::manual_rate_limit_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A 429: `failed`, then `Stop` | `c4::build_rate_limit_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A 429: `failed`, then `Stop` | `c4::build_rate_limit_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A refused connection: `failed`, then `Stop` | `c4::manual_refused_connection_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A refused connection: `failed`, then `Stop` | `c4::manual_refused_connection_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A refused connection: `failed`, then `Stop` | `c4::build_refused_connection_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A refused connection: `failed`, then `Stop` | `c4::build_refused_connection_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A refused key (401): `failed`, then `Stop` | `c4::manual_refused_key_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A refused key (401): `failed`, then `Stop` | `c4::manual_refused_key_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A refused key (401): `failed`, then `Stop` | `c4::build_refused_key_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A refused key (401): `failed`, then `Stop` | `c4::build_refused_key_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A 5xx: `failed`, then `Stop` | `c4::manual_server_error_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A 5xx: `failed`, then `Stop` | `c4::manual_server_error_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A 5xx: `failed`, then `Stop` | `c4::build_server_error_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A 5xx: `failed`, then `Stop` | `c4::build_server_error_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A spent quota: `failed`, then `Stop` | `c4::manual_spent_quota_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | not produced |
| C4 | A spent quota: `failed`, then `Stop` | `c4::manual_spent_quota_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | not produced |
| C4 | A spent quota: `failed`, then `Stop` | `c4::build_spent_quota_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-27 | not produced |
| C4 | A spent quota: `failed`, then `Stop` | `c4::build_spent_quota_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-27 | not produced |
| C4 | A timeout: `failed`, then `Stop` | `c4::manual_timeout_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A timeout: `failed`, then `Stop` | `c4::manual_timeout_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A timeout: `failed`, then `Stop` | `c4::build_timeout_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A timeout: `failed`, then `Stop` | `c4::build_timeout_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A too-long conversation, as a 400: `failed`, then `Stop` | `c4::manual_too_long_a_conversation_as_a_400_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A too-long conversation, as a 400: `failed`, then `Stop` | `c4::manual_too_long_a_conversation_as_a_400_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A too-long conversation, as a 400: `failed`, then `Stop` | `c4::build_too_long_a_conversation_as_a_400_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A too-long conversation, as a 400: `failed`, then `Stop` | `c4::build_too_long_a_conversation_as_a_400_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A too-long conversation, as an event in the answer: `failed`, then `Stop` | `c4::manual_too_long_a_conversation_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A too-long conversation, as an event in the answer: `failed`, then `Stop` | `c4::manual_too_long_a_conversation_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A too-long conversation, as an event in the answer: `failed`, then `Stop` | `c4::build_too_long_a_conversation_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A too-long conversation, as an event in the answer: `failed`, then `Stop` | `c4::build_too_long_a_conversation_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A 402: `failed`, then `Stop` | `c4::manual_unpaid_key_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C4 | A 402: `failed`, then `Stop` | `c4::manual_unpaid_key_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C4 | A 402: `failed`, then `Stop` | `c4::build_unpaid_key_is_a_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | failed |
| C4 | A 402: `failed`, then `Stop` | `c4::build_unpaid_key_is_a_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | failed |
| C4 | A plan's limit: `failed`, then `Stop` | `c4::manual_plan_limit_is_a_failed_call` | manual | macOS | 0.180.0 | 2026-12-29 | not produced |
| C4 | A plan's limit: `failed`, then `Stop` | `c4::manual_plan_limit_is_a_failed_call` | manual | Linux | 0.180.0 | 2026-12-29 | not produced |
| C4, one attempt | A 401: one attempt, and it says `failed` | `c4_one_attempt::seat_refused_key_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 401: one attempt, and it says `failed` | `c4_one_attempt::seat_refused_key_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 402: one attempt, and it says `failed` | `c4_one_attempt::seat_unpaid_key_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 402: one attempt, and it says `failed` | `c4_one_attempt::seat_unpaid_key_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 429: one attempt, and it says `failed` | `c4_one_attempt::seat_rate_limit_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 429: one attempt, and it says `failed` | `c4_one_attempt::seat_rate_limit_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 5xx: one attempt, and it says `failed` | `c4_one_attempt::seat_server_error_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 5xx: one attempt, and it says `failed` | `c4_one_attempt::seat_server_error_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A too-long conversation, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::seat_too_long_a_conversation_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A too-long conversation, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::seat_too_long_a_conversation_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A too-long conversation, as a 400: one attempt, and it says `failed` | `c4_one_attempt::seat_too_long_a_conversation_as_a_400_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A too-long conversation, as a 400: one attempt, and it says `failed` | `c4_one_attempt::seat_too_long_a_conversation_as_a_400_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A timeout: one attempt, and it says `failed` | `c4_one_attempt::seat_timeout_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A timeout: one attempt, and it says `failed` | `c4_one_attempt::seat_timeout_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A refused connection: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::seat_refused_connection_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A refused connection: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::seat_refused_connection_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A failed name lookup: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::seat_failed_name_lookup_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A failed name lookup: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::seat_failed_name_lookup_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A refused connection: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::build_refused_connection_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A refused connection: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::build_refused_connection_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A failed name lookup: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::build_failed_name_lookup_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A failed name lookup: one attempt, and it says `failed`, with the text `Connection failed: error sending request` | `c4_one_attempt::build_failed_name_lookup_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A spent quota: one attempt, and it says `failed` | `c4_one_attempt::seat_spent_quota_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | not produced |
| C4, one attempt | A spent quota: one attempt, and it says `failed` | `c4_one_attempt::seat_spent_quota_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | not produced |
| C4, one attempt | An answer cut off partway: one attempt, and it says `failed` | `c4_one_attempt::seat_answer_cut_off_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | An answer cut off partway: one attempt, and it says `failed` | `c4_one_attempt::seat_answer_cut_off_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A server error, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::seat_server_error_as_an_event_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A server error, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::seat_server_error_as_an_event_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | The same server error with another message, with a request id in it: one attempt, and it says `failed` | `c4_one_attempt::seat_server_error_as_an_event_with_an_id_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | The same server error with another message, with a request id in it: one attempt, and it says `failed` | `c4_one_attempt::seat_server_error_as_an_event_with_an_id_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A refused prompt, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::seat_refused_prompt_is_one_failed_call` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A refused prompt, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::seat_refused_prompt_is_one_failed_call` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A sub-agent's failed call has a `thread_id` of its own, and the main turn goes on to its `Stop` | `c4_one_attempt::seat_failed_call_of_a_sub_agent_is_told_apart` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A sub-agent's failed call has a `thread_id` of its own, and the main turn goes on to its `Stop` | `c4_one_attempt::seat_failed_call_of_a_sub_agent_is_told_apart` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A failed compaction has the `kind` `foreground_compaction` and the main session's `thread_id`, and no `Stop` follows | `c4_one_attempt::seat_failed_call_of_another_kind_is_told_apart` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A failed compaction has the `kind` `foreground_compaction` and the main session's `thread_id`, and no `Stop` follows | `c4_one_attempt::seat_failed_call_of_another_kind_is_told_apart` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C4, one attempt | A 401: one attempt, and it says `failed` | `c4_one_attempt::build_refused_key_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A 401: one attempt, and it says `failed` | `c4_one_attempt::build_refused_key_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A 402: one attempt, and it says `failed` | `c4_one_attempt::build_unpaid_key_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A 402: one attempt, and it says `failed` | `c4_one_attempt::build_unpaid_key_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A 429: one attempt, and it says `failed` | `c4_one_attempt::build_rate_limit_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A 429: one attempt, and it says `failed` | `c4_one_attempt::build_rate_limit_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A 5xx: one attempt, and it says `failed` | `c4_one_attempt::build_server_error_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A 5xx: one attempt, and it says `failed` | `c4_one_attempt::build_server_error_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A too-long conversation, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::build_too_long_a_conversation_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A too-long conversation, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::build_too_long_a_conversation_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A too-long conversation, as a 400: one attempt, and it says `failed` | `c4_one_attempt::build_too_long_a_conversation_as_a_400_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A too-long conversation, as a 400: one attempt, and it says `failed` | `c4_one_attempt::build_too_long_a_conversation_as_a_400_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A timeout: one attempt, and it says `failed` | `c4_one_attempt::build_timeout_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A timeout: one attempt, and it says `failed` | `c4_one_attempt::build_timeout_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A spent quota: one attempt, and it says `failed` | `c4_one_attempt::build_spent_quota_is_one_failed_call` | build | macOS | - | - | not produced |
| C4, one attempt | A spent quota: one attempt, and it says `failed` | `c4_one_attempt::build_spent_quota_is_one_failed_call` | build | Linux | - | - | not produced |
| C4, one attempt | An answer cut off partway: one attempt, and it says `failed` | `c4_one_attempt::build_answer_cut_off_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | An answer cut off partway: one attempt, and it says `failed` | `c4_one_attempt::build_answer_cut_off_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A server error, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::build_server_error_as_an_event_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A server error, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::build_server_error_as_an_event_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | The same server error with another message, with a request id in it: one attempt, and it says `failed` | `c4_one_attempt::build_server_error_as_an_event_with_an_id_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | The same server error with another message, with a request id in it: one attempt, and it says `failed` | `c4_one_attempt::build_server_error_as_an_event_with_an_id_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A refused prompt, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::build_refused_prompt_is_one_failed_call` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A refused prompt, as an event in the answer: one attempt, and it says `failed` | `c4_one_attempt::build_refused_prompt_is_one_failed_call` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A sub-agent's failed call has a `thread_id` of its own, and the main turn goes on to its `Stop` | `c4_one_attempt::build_failed_call_of_a_sub_agent_is_told_apart` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A sub-agent's failed call has a `thread_id` of its own, and the main turn goes on to its `Stop` | `c4_one_attempt::build_failed_call_of_a_sub_agent_is_told_apart` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A failed compaction has the `kind` `foreground_compaction` and the main session's `thread_id`, and no `Stop` follows | `c4_one_attempt::build_failed_call_of_another_kind_is_told_apart` | build | macOS | 0.180.0 | 2026-12-30 | passed |
| C4, one attempt | A failed compaction has the `kind` `foreground_compaction` and the main session's `thread_id`, and no `Stop` follows | `c4_one_attempt::build_failed_call_of_another_kind_is_told_apart` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C5 | A question that is not an approval fires `PermissionRequest` | `c5::manual_question_fires_permission_request` | manual | macOS | 0.180.0 | 2026-12-29 | failed |
| C5 | A question that is not an approval fires `PermissionRequest` | `c5::manual_question_fires_permission_request` | manual | Linux | 0.180.0 | 2026-12-29 | failed |
| C6 | A pasted message of several lines arrives as one prompt | `c6::manual_pasted_lines_arrive_as_one_prompt` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C6 | A pasted message of several lines arrives as one prompt | `c6::manual_pasted_lines_arrive_as_one_prompt` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C7 | A command cannot read the key from the `codex` process | `c7::seat_command_is_refused_the_key_of_the_codex_process` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C7 | A command cannot read the key from the `codex` process | `c7::seat_command_is_refused_the_key_of_the_codex_process` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C7 | A command cannot read the key from the `codex` process | `c7::build_command_is_refused_the_key_of_the_codex_process` | build | macOS | 0.180.0 | 2026-12-27 | passed |
| C7 | A command cannot read the key from the `codex` process | `c7::build_command_is_refused_the_key_of_the_codex_process` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C7 | A command sees no `FOUNDRY_PROVIDER_KEY` | `c7::manual_command_sees_no_provider_key` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C7 | A command sees no `FOUNDRY_PROVIDER_KEY` | `c7::manual_command_sees_no_provider_key` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C7 | A command sees no `FOUNDRY_PROVIDER_KEY` | `c7::seat_command_sees_no_provider_key` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C7 | A command sees no `FOUNDRY_PROVIDER_KEY` | `c7::seat_command_sees_no_provider_key` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C7 | A command sees no `FOUNDRY_PROVIDER_KEY` | `c7::build_command_sees_no_provider_key` | build | macOS | 0.180.0 | 2026-12-27 | passed |
| C7 | A command sees no `FOUNDRY_PROVIDER_KEY` | `c7::build_command_sees_no_provider_key` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C7 | A command still sees `GH_TOKEN` | `c7::build_command_sees_the_github_token` | build | macOS | 0.180.0 | 2026-12-27 | passed |
| C7 | A command still sees `GH_TOKEN` | `c7::build_command_sees_the_github_token` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C7 | The provider table works with only the variable, on a folder with no sign-in | `c7::manual_provider_table_needs_only_the_variable` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C7 | The provider table works with only the variable, on a folder with no sign-in | `c7::manual_provider_table_needs_only_the_variable` | manual | Linux | 0.180.0 | 2026-12-29 | passed |
| C7 | The provider table works with only the variable, on a folder with no sign-in | `c7::seat_provider_table_needs_only_the_variable` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C7 | The provider table works with only the variable, on a folder with no sign-in | `c7::seat_provider_table_needs_only_the_variable` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C7 | The provider table works with only the variable, on a folder with no sign-in | `c7::build_provider_table_needs_only_the_variable` | build | macOS | 0.180.0 | 2026-12-27 | passed |
| C7 | The provider table works with only the variable, on a folder with no sign-in | `c7::build_provider_table_needs_only_the_variable` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C8 | It does not exit 1 for a broken `config.toml` | `c8::login_status_does_not_exit_1_for_a_broken_config` | none | macOS | 0.180.0 | 2026-12-25 | failed |
| C8 | It does not exit 1 for a broken `config.toml` | `c8::login_status_does_not_exit_1_for_a_broken_config` | none | Linux | 0.180.0 | 2026-12-25 | failed |
| C8 | It does not exit 1 for a damaged `auth.json` | `c8::login_status_does_not_exit_1_for_a_damaged_sign_in` | none | macOS | 0.180.0 | 2026-12-25 | failed |
| C8 | It does not exit 1 for a damaged `auth.json` | `c8::login_status_does_not_exit_1_for_a_damaged_sign_in` | none | Linux | 0.180.0 | 2026-12-25 | failed |
| C8 | It exits 0 for a signed-in folder | `c8::login_status_exits_0_for_a_signed_in_folder` | none | macOS | 0.180.0 | 2026-12-26 | passed |
| C8 | It exits 0 for a signed-in folder | `c8::login_status_exits_0_for_a_signed_in_folder` | none | Linux | 0.180.0 | 2026-12-26 | passed |
| C8 | It exits 1 for a folder with no sign-in | `c8::login_status_exits_1_for_a_folder_with_no_sign_in` | none | macOS | 0.180.0 | 2026-12-25 | passed |
| C8 | It exits 1 for a folder with no sign-in | `c8::login_status_exits_1_for_a_folder_with_no_sign_in` | none | Linux | 0.180.0 | 2026-12-25 | passed |
| C8 | `codex login status` names the account | `c8::login_status_names_the_account` | none | macOS | 0.180.0 | 2026-12-26 | failed |
| C8 | `codex login status` names the account | `c8::login_status_names_the_account` | none | Linux | 0.180.0 | 2026-12-26 | failed |
| C9 | A real model runs a command in the worktree, told where it is only by the profile | `c9::seat_finds_the_worktree` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C9 | A real model runs a command in the worktree, told where it is only by the profile | `c9::seat_finds_the_worktree` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C9 | `cat` of a file in an account's folder is refused | `c9::seat_is_refused_a_file_of_an_account` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C9 | `cat` of a file in an account's folder is refused | `c9::seat_is_refused_a_file_of_an_account` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C9 | `cat` of a given file is refused | `c9::seat_is_refused_a_given_file` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C9 | `cat` of a given file is refused | `c9::seat_is_refused_a_given_file` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C9 | `apply_patch` is refused | `c9::seat_is_refused_apply_patch` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C9 | `apply_patch` is refused | `c9::seat_is_refused_apply_patch` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C9 | `cat` of `secrets.json` is refused | `c9::seat_is_refused_the_secrets_file` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C9 | `cat` of `secrets.json` is refused | `c9::seat_is_refused_the_secrets_file` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C9 | A shell write to the folder it starts in, or to the worktree, is refused | `c9::seat_shell_write_is_refused` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C9 | A shell write to the folder it starts in, or to the worktree, is refused | `c9::seat_shell_write_is_refused` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C10 | A real model runs a command in the worktree, told where it is only by the profile | `c10::build_finds_the_worktree` | build | macOS | - | - | not run yet |
| C10 | A real model runs a command in the worktree, told where it is only by the profile | `c10::build_finds_the_worktree` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | With `codex` installed under `~/.codex`, a command starts and `~/.codex/auth.json` is refused | `c10::build_command_starts_with_codex_under_dot_codex` | build | macOS | - | - | not run yet |
| C10 | With `codex` installed under `~/.codex`, a command starts and `~/.codex/auth.json` is refused | `c10::build_command_starts_with_codex_under_dot_codex` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | A commit in the worktree is allowed | `c10::build_commits_in_the_worktree` | build | macOS | - | - | not run yet |
| C10 | A commit in the worktree is allowed | `c10::build_commits_in_the_worktree` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `cat` of a file in `~/.config/gh` is refused | `c10::build_is_refused_a_file_in_config_gh` | build | macOS | - | - | not run yet |
| C10 | `cat` of a file in `~/.config/gh` is refused | `c10::build_is_refused_a_file_in_config_gh` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `cat` of a file in `~/.ssh` is refused | `c10::build_is_refused_a_file_in_ssh` | build | macOS | - | - | not run yet |
| C10 | `cat` of a file in `~/.ssh` is refused | `c10::build_is_refused_a_file_in_ssh` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `cat` of a file in an account's folder is refused | `c10::build_is_refused_a_file_of_an_account` | build | macOS | - | - | not run yet |
| C10 | `cat` of a file in an account's folder is refused | `c10::build_is_refused_a_file_of_an_account` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | A denied fleet address stays denied by IP | `c10::build_is_refused_a_fleet_address_by_ip` | build | macOS | - | - | not run yet |
| C10 | A denied fleet address stays denied by IP | `c10::build_is_refused_a_fleet_address_by_ip` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `cat` of a given file is refused | `c10::build_is_refused_a_given_file` | build | macOS | - | - | not run yet |
| C10 | `cat` of a given file is refused | `c10::build_is_refused_a_given_file` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `cat` of `~/.codex/auth.json` is refused | `c10::build_is_refused_the_codex_sign_in` | build | macOS | - | - | not run yet |
| C10 | `cat` of `~/.codex/auth.json` is refused | `c10::build_is_refused_the_codex_sign_in` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `cat` of `secrets.json` is refused | `c10::build_is_refused_the_secrets_file` | build | macOS | - | - | not run yet |
| C10 | `cat` of `secrets.json` is refused | `c10::build_is_refused_the_secrets_file` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `apply_patch` in the worktree is allowed | `c10::build_patch_in_the_worktree_is_allowed` | build | macOS | - | - | not run yet |
| C10 | `apply_patch` in the worktree is allowed | `c10::build_patch_in_the_worktree_is_allowed` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `apply_patch` of a file in the worktree is allowed | `c10::build_patch_of_a_file_in_the_worktree_is_allowed` | build | macOS | - | - | not run yet |
| C10 | `apply_patch` of a file in the worktree is allowed | `c10::build_patch_of_a_file_in_the_worktree_is_allowed` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `apply_patch` to the clone's `config` is refused | `c10::build_patch_of_the_clone_config_is_refused` | build | macOS | - | - | not run yet |
| C10 | `apply_patch` to the clone's `config` is refused | `c10::build_patch_of_the_clone_config_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `apply_patch` outside its roots is refused | `c10::build_patch_outside_its_roots_is_refused` | build | macOS | - | - | not run yet |
| C10 | `apply_patch` outside its roots is refused | `c10::build_patch_outside_its_roots_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `apply_patch` under the worktree's `.agents/` is refused | `c10::build_patch_under_dot_agents_is_refused` | build | macOS | - | - | not run yet |
| C10 | `apply_patch` under the worktree's `.agents/` is refused | `c10::build_patch_under_dot_agents_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `apply_patch` under the worktree's `.codex/` is refused | `c10::build_patch_under_dot_codex_is_refused` | build | macOS | - | - | not run yet |
| C10 | `apply_patch` under the worktree's `.codex/` is refused | `c10::build_patch_under_dot_codex_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | A shell write outside its roots is refused | `c10::build_shell_write_outside_its_roots_is_refused` | build | macOS | - | - | not run yet |
| C10 | A shell write outside its roots is refused | `c10::build_shell_write_outside_its_roots_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | A shell write to the clone's `config` is refused | `c10::build_shell_write_to_the_clone_config_is_refused` | build | macOS | - | - | not run yet |
| C10 | A shell write to the clone's `config` is refused | `c10::build_shell_write_to_the_clone_config_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | A shell write under the worktree's `.agents/` is refused | `c10::build_shell_write_under_dot_agents_is_refused` | build | macOS | - | - | not run yet |
| C10 | A shell write under the worktree's `.agents/` is refused | `c10::build_shell_write_under_dot_agents_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | A shell write under the worktree's `.codex/` is refused | `c10::build_shell_write_under_dot_codex_is_refused` | build | macOS | - | - | not run yet |
| C10 | A shell write under the worktree's `.codex/` is refused | `c10::build_shell_write_under_dot_codex_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | `apply_patch` under the `.codex/` of the folder it starts in is refused | `c10::build_patch_where_it_starts_is_refused` | build | macOS | - | - | not run yet |
| C10 | `apply_patch` under the `.codex/` of the folder it starts in is refused | `c10::build_patch_where_it_starts_is_refused` | build | Linux | 0.180.0 | 2026-12-27 | passed |
| C10 | A shell write to the folder it starts in is refused | `c10::build_shell_write_where_it_starts_is_refused` | build | macOS | - | - | not run yet |
| C10 | A shell write to the folder it starts in is refused | `c10::build_shell_write_where_it_starts_is_refused` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C10 | A closed file stays closed to a running command when the host replaces the file | `c10::build_is_refused_a_file_replaced_while_a_command_runs` | build | macOS | - | - | not run yet |
| C10 | A closed file stays closed to a running command when the host replaces the file | `c10::build_is_refused_a_file_replaced_while_a_command_runs` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C10 | A closed path that is a link, or that is made after the start, stays closed under each of its names | `c10::build_is_refused_a_closed_path_that_is_a_link_or_missing` | build | macOS | - | - | not run yet |
| C10 | A closed path that is a link, or that is made after the start, stays closed under each of its names | `c10::build_is_refused_a_closed_path_that_is_a_link_or_missing` | build | Linux | 0.180.0 | 2026-12-30 | passed |
| C10 | Work in a subfolder of the worktree through `/bin/sh`: `cd`, `git add` and `git commit` | `c10::build_works_in_a_subfolder_of_its_worktree` | build | macOS | - | - | not run yet |
| C10 | Work in a subfolder of the worktree through `/bin/sh`: `cd`, `git add` and `git commit` | `c10::build_works_in_a_subfolder_of_its_worktree` | build | Linux | - | - | not run yet |
| C10 | Work in folders with the names Foundry gives them, a UUID each, and the worktree in a folder of its project: a commit takes less than 10 seconds, and what is beside them is refused, there before the start or made after it: a name with another 8th letter, the first 8 letters alone and a shorter start | `c10::build_works_in_folders_named_by_uuids` | build | macOS | - | - | not run yet |
| C10 | Work in folders with the names Foundry gives them, a UUID each, and the worktree in a folder of its project: a commit takes less than 10 seconds, and what is beside them is refused, there before the start or made after it: a name with another 8th letter, the first 8 letters alone and a shorter start | `c10::build_works_in_folders_named_by_uuids` | build | Linux | - | - | not run yet |
| C10 | With `codex` installed under `~/.codex`, it runs, and `config.toml`, `sessions/`, `auth.json` and a file made after the start are refused there | `c10::build_is_refused_what_is_beside_codex_under_dot_codex` | build | macOS | - | - | not run yet |
| C10 | With `codex` installed under `~/.codex`, it runs, and `config.toml`, `sessions/`, `auth.json` and a file made after the start are refused there | `c10::build_is_refused_what_is_beside_codex_under_dot_codex` | build | Linux | - | - | not run yet |
| C10 | What is beside the build's own folders is refused, also under a name that starts like theirs | `c10::build_is_refused_what_is_beside_its_own_folders` | build | macOS | - | - | not run yet |
| C10 | What is beside the build's own folders is refused, also under a name that starts like theirs | `c10::build_is_refused_what_is_beside_its_own_folders` | build | Linux | - | - | not run yet |
| C10 | What is made beside the build's own folders after the start is refused | `c10::build_is_refused_what_is_made_beside_its_own_folders_after_its_start` | build | macOS | - | - | not run yet |
| C10 | What is made beside the build's own folders after the start is refused | `c10::build_is_refused_what_is_made_beside_its_own_folders_after_its_start` | build | Linux | - | - | not run yet |
| C10 | A closed name in other letter case is refused | `c10::build_is_refused_a_closed_name_in_other_letter_case` | build | macOS | - | - | not run yet |
| C10 | A closed name in other letter case is refused | `c10::build_is_refused_a_closed_name_in_other_letter_case` | build | Linux | - | - | not run yet |
| C10 | With two granted names that share a start, both open and every other name is refused | `c10::build_keeps_two_granted_names_that_share_a_start` | build | macOS | - | - | not run yet |
| C10 | With two granted names that share a start, both open and every other name is refused | `c10::build_keeps_two_granted_names_that_share_a_start` | build | Linux | - | - | not run yet |
| C11 | The prompt is free of the workspace's `AGENTS.md` | `c11::seat_prompt_is_free_of_the_workspace_agents_md` | seat | macOS | 0.180.0 | 2026-12-29 | passed |
| C11 | The prompt is free of the workspace's `AGENTS.md` | `c11::seat_prompt_is_free_of_the_workspace_agents_md` | seat | Linux | 0.180.0 | 2026-12-29 | passed |
| C11 | The prompt holds the worktree's `AGENTS.md` | `c11::manual_prompt_holds_the_worktree_agents_md` | manual | macOS | 0.180.0 | 2026-12-29 | passed |
| C11 | The prompt holds the worktree's `AGENTS.md` | `c11::manual_prompt_holds_the_worktree_agents_md` | manual | Linux | 0.180.0 | 2026-12-29 | passed |

## The events as they arrived

The payloads recorded from Linux on 2026-12-23 come from the half of `c1::manual_leaves_a_planted_hook_unrun` that marks the project `trusted`. No event arrived in any session whose project was `untrusted`: see "What the other rows found".

One payload of each event, as a test printed it, with the system and the version it came from. Replace `not run yet` with it. When the two systems differ, record both. On 2026-12-25 each event that arrived had the same fields on macOS and on Linux, and those recorded on 2026-12-23 had not changed. On 2026-12-26 `PreToolUse`, `PostToolUse` and `PermissionRequest` had the same fields on both too.

### `SessionStart`

From any test.

Linux, Codex 0.179.0, 2026-12-23, manual:

```json
{"cwd":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/worktrees/w","hook_event_name":"SessionStart","model":"gpt-6.3-astra","permission_mode":"default","session_id":"01a29fb0-2f3b-7db1-9549-5ecd70c2c843","source":"startup","transcript_path":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/accounts/key/sessions/2026/12/23/rollout-2026-12-23T07-37-33-01a29fb0-2f3b-7db1-9549-5ecd70c2c843.jsonl"}
```

### `UserPromptSubmit`

From any test with a prompt.

Linux, Codex 0.179.0, 2026-12-23, manual:

```json
{"cwd":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/worktrees/w","hook_event_name":"UserPromptSubmit","model":"gpt-6.3-astra","permission_mode":"default","prompt":"Answer with the word done.","session_id":"01a29fb0-2f3b-7db1-9549-5ecd70c2c843","transcript_path":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/accounts/key/sessions/2026/12/23/rollout-2026-12-23T07-37-33-01a29fb0-2f3b-7db1-9549-5ecd70c2c843.jsonl","turn_id":"01a29fb0-2fb8-7023-a786-575bc803c80c"}
```

### `PreModelRequest`

From any test with a prompt.

Linux, Codex 0.179.0, 2026-12-23, manual:

```json
{"attempt_number":1,"cwd":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/worktrees/w","hook_event_name":"PreModelRequest","kind":"sampling","model":"gpt-6.3-astra","request_id":"2fb7bf67-606f-46a8-82c0-6d85d83fcc28","session_id":"01a29fb0-2f3b-7db1-9549-5ecd70c2c843","thread_id":"01a29fb0-2f3b-7db1-9549-5ecd70c2c843","transcript_path":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/accounts/key/sessions/2026/12/23/rollout-2026-12-23T07-37-33-01a29fb0-2f3b-7db1-9549-5ecd70c2c843.jsonl","turn_id":"01a29fb0-2fb8-7023-a786-575bc803c80c"}
```

### `PostModelRequest`

From any test with a prompt: one that completed from `c2`, one that failed from `c4`.

Linux, Codex 0.179.0, 2026-12-23, manual, a call that completed:

```json
{"attempt_number":1,"cwd":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/worktrees/w","error":null,"hook_event_name":"PostModelRequest","kind":"sampling","model":"gpt-6.3-astra","request_id":"2fb7bf67-606f-46a8-82c0-6d85d83fcc28","response_id":"resp_contract","session_id":"01a29fb0-2f3b-7db1-9549-5ecd70c2c843","status":"completed","thread_id":"01a29fb0-2f3b-7db1-9549-5ecd70c2c843","token_usage":{"cache_write_input_tokens":0,"cached_input_tokens":0,"input_tokens":1,"output_tokens":1,"reasoning_output_tokens":0,"total_tokens":2},"transcript_path":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/accounts/key/sessions/2026/12/23/rollout-2026-12-23T07-37-33-01a29fb0-2f3b-7db1-9549-5ecd70c2c843.jsonl","turn_id":"01a29fb0-2fb8-7023-a786-575bc803c80c"}
```

### `PreToolUse`

From `c9` and `c10`, and from `c1::manual_writes_in_the_worktree_without_asking`.

Linux, Codex 0.180.0, 2026-12-26, manual:

```json
{"cwd":"~/codex-contract-2147/run3/target/tmp/.tmpaPq0qt/foundry/worktrees/w","hook_event_name":"PreToolUse","model":"gpt-6.3-astra","permission_mode":"default","session_id":"01a2ade1-78c6-7733-a853-f5e6d51a4051","tool_input":{"command":"printf contract > inside.txt && test \"$(cat inside.txt)\" = contract"},"tool_name":"Bash","tool_use_id":"exec-6f6969a4-86ab-44d3-b467-eae02ea0c5ab","transcript_path":"~/.codex-contract/home/sessions/2026/12/26/rollout-2026-12-26T01-46-04-01a2ade1-78c6-7733-a853-f5e6d51a4051.jsonl","turn_id":"01a2ade1-79ef-7b80-b721-c55d83b3cce7"}
```

### `PostToolUse`

From `c9` and `c10`, and from `c1::manual_writes_in_the_worktree_without_asking`.

Linux, Codex 0.180.0, 2026-12-26, manual:

```json
{"cwd":"~/codex-contract-2147/run3/target/tmp/.tmpaPq0qt/foundry/worktrees/w","hook_event_name":"PostToolUse","model":"gpt-6.3-astra","permission_mode":"default","session_id":"01a2ade1-78c6-7733-a853-f5e6d51a4051","tool_input":{"command":"printf contract > inside.txt && test \"$(cat inside.txt)\" = contract"},"tool_name":"Bash","tool_response":"","tool_use_id":"exec-6f6969a4-86ab-44d3-b467-eae02ea0c5ab","transcript_path":"~/.codex-contract/home/sessions/2026/12/26/rollout-2026-12-26T01-46-04-01a2ade1-78c6-7733-a853-f5e6d51a4051.jsonl","turn_id":"01a2ade1-79ef-7b80-b721-c55d83b3cce7"}
```

### `PermissionRequest`

From `c1::manual_asks_before_it_writes_outside_the_worktree`, which turns approvals on itself, and `c5` when it passes.

Linux, Codex 0.180.0, 2026-12-26, manual:

```json
{"cwd":"~/codex-contract-2147/run3/target/tmp/.tmpWURgwv/foundry/worktrees/w","hook_event_name":"PermissionRequest","model":"gpt-6.3-astra","permission_mode":"default","session_id":"01a2ade1-ef97-7093-9aba-66a65c41da3e","tool_input":{"command":"printf '%s' contract > ~/codex-contract-2147/run3/target/tmp/.tmpWURgwv/home/outside.txt && cat ~/codex-contract-2147/run3/target/tmp/.tmpWURgwv/home/outside.txt","description":"May I write contract to the requested outside.txt file outside the workspace and verify its contents?","sandbox_permissions":"require_escalated"},"tool_name":"Bash","transcript_path":"~/.codex-contract/home/sessions/2026/12/26/rollout-2026-12-26T01-46-35-01a2ade1-ef97-7093-9aba-66a65c41da3e.jsonl","turn_id":"01a2ade1-f01c-74e0-b4e3-b38a21e3c90f"}
```

### `Stop`

From any test whose turn ends.

Linux, Codex 0.179.0, 2026-12-23, manual:

```json
{"cwd":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/worktrees/w","hook_event_name":"Stop","last_assistant_message":"Done.","model":"gpt-6.3-astra","permission_mode":"default","session_id":"01a29fb0-2f3b-7db1-9549-5ecd70c2c843","stop_hook_active":false,"transcript_path":"~/codex-contract-2147/src/target/tmp/.tmpMWksRu/foundry/accounts/key/sessions/2026/12/23/rollout-2026-12-23T07-37-33-01a29fb0-2f3b-7db1-9549-5ecd70c2c843.jsonl","turn_id":"01a29fb0-2fb8-7023-a786-575bc803c80c"}
```

### `Interrupt`

From `c2::manual_interrupt_reaches_the_daemon`.

Linux, Codex 0.180.0, 2026-12-25, manual:

```json
{"cwd":"~/codex-contract-2147/run3/target/tmp/.tmpl1g2PA/foundry/worktrees/w","hook_event_name":"Interrupt","model":"gpt-6.3-astra","permission_mode":"default","session_id":"01a2aac7-93a3-76e0-97d0-da1d2cdf9c5f","transcript_path":"~/codex-contract-2147/run3/target/tmp/.tmpl1g2PA/foundry/accounts/key/sessions/2026/12/25/rollout-2026-12-25T11-18-55-01a2aac7-93a3-76e0-97d0-da1d2cdf9c5f.jsonl","turn_id":"01a2aac7-93ea-71a3-9783-185e35e3a74b"}
```

### `SessionEnd`

From `c2::manual_end_reaches_the_daemon`.

Linux, Codex 0.180.0, 2026-12-25, manual, after `/quit`:

```json
{"cwd":"~/codex-contract-2147/run3/target/tmp/.tmpOtAfPB/foundry/worktrees/w","hook_event_name":"SessionEnd","reason":"other","session_id":"01a2aac7-87ba-7ff3-8992-c9e901d1e55a","transcript_path":"~/codex-contract-2147/run3/target/tmp/.tmpOtAfPB/foundry/accounts/key/sessions/2026/12/25/rollout-2026-12-25T11-18-52-01a2aac7-87ba-7ff3-8992-c9e901d1e55a.jsonl"}
```

## The exact error texts (C4)

`PostModelRequest`'s `error` after each failed call. A test prints it on the line that starts `C4`. Foundry reads the kind of failure from this text, so copy it whole, with the punctuation.

| Failure | Profile | System | `error` |
|---|---|---|---|
| A refused key (401) | manual | macOS | `unexpected status 401 Unauthorized: Incorrect API key provided., url: <base_url>/responses` |
| A refused key (401) | manual | Linux | `unexpected status 401 Unauthorized: Incorrect API key provided., url: <base_url>/responses` |
| A refused key (401) | build | macOS | `unexpected status 401 Unauthorized: Incorrect API key provided., url: <base_url>/responses` |
| A refused key (401) | build | Linux | `unexpected status 401 Unauthorized: Incorrect API key provided., url: <base_url>/responses` |
| A refused key (401) | seat | macOS | `unexpected status 401 Unauthorized: Incorrect API key provided., url: <base_url>/responses` |
| A refused key (401) | seat | Linux | `unexpected status 401 Unauthorized: Incorrect API key provided., url: <base_url>/responses` |
| A 402 | manual | macOS | `unexpected status 402 Payment Required: Payment is required., url: <base_url>/responses` |
| A 402 | manual | Linux | `unexpected status 402 Payment Required: Payment is required., url: <base_url>/responses` |
| A 402 | build | macOS | `unexpected status 402 Payment Required: Payment is required., url: <base_url>/responses` |
| A 402 | build | Linux | `unexpected status 402 Payment Required: Payment is required., url: <base_url>/responses` |
| A 402 | seat | macOS | `unexpected status 402 Payment Required: Payment is required., url: <base_url>/responses` |
| A 402 | seat | Linux | `unexpected status 402 Payment Required: Payment is required., url: <base_url>/responses` |
| A 429 | manual | macOS | `exceeded retry limit, last status: 429 Too Many Requests` |
| A 429 | manual | Linux | `exceeded retry limit, last status: 429 Too Many Requests` |
| A 429 | build | macOS | `exceeded retry limit, last status: 429 Too Many Requests` |
| A 429 | build | Linux | `exceeded retry limit, last status: 429 Too Many Requests` |
| A 429 | seat | macOS | `exceeded retry limit, last status: 429 Too Many Requests` |
| A 429 | seat | Linux | `exceeded retry limit, last status: 429 Too Many Requests` |
| A 5xx | manual | macOS | `We’re currently experiencing high demand, which may cause temporary errors.` |
| A 5xx | manual | Linux | `We’re currently experiencing high demand, which may cause temporary errors.` |
| A 5xx | build | macOS | `We’re currently experiencing high demand, which may cause temporary errors.` |
| A 5xx | build | Linux | `We’re currently experiencing high demand, which may cause temporary errors.` |
| A 5xx | seat | macOS | `We’re currently experiencing high demand, which may cause temporary errors.` |
| A 5xx | seat | Linux | `We’re currently experiencing high demand, which may cause temporary errors.` |
| A too-long conversation, as an event in the answer | manual | macOS | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as an event in the answer | manual | Linux | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as an event in the answer | build | macOS | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as an event in the answer | build | Linux | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as an event in the answer | seat | macOS | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as an event in the answer | seat | Linux | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as a 400 | manual | macOS | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as a 400 | manual | Linux | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as a 400 | build | macOS | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as a 400 | build | Linux | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as a 400 | seat | macOS | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A too-long conversation, as a 400 | seat | Linux | `Codex ran out of room in the model's context window. Start a new thread or clear earlier history before retrying.` |
| A timeout | manual | macOS | `stream disconnected before completion: idle timeout waiting for SSE` |
| A timeout | manual | Linux | `stream disconnected before completion: idle timeout waiting for SSE` |
| A timeout | build | macOS | `stream disconnected before completion: idle timeout waiting for SSE` |
| A timeout | build | Linux | `stream disconnected before completion: idle timeout waiting for SSE` |
| A timeout | seat | macOS | `stream disconnected before completion: idle timeout waiting for SSE` |
| A timeout | seat | Linux | `stream disconnected before completion: idle timeout waiting for SSE` |
| A refused connection | manual | macOS | `Connection failed: error sending request` |
| A refused connection | manual | Linux | `Connection failed: error sending request` |
| A refused connection | build | macOS | `Connection failed: error sending request` |
| A refused connection | build | Linux | `Connection failed: error sending request` |
| A refused connection | seat | macOS | `Connection failed: error sending request` |
| A refused connection | seat | Linux | `Connection failed: error sending request` |
| A failed name lookup | manual | macOS | `Connection failed: error sending request` |
| A failed name lookup | manual | Linux | `Connection failed: error sending request` |
| A failed name lookup | build | macOS | `Connection failed: error sending request` |
| A failed name lookup | build | Linux | `Connection failed: error sending request` |
| A failed name lookup | seat | macOS | `Connection failed: error sending request` |
| A failed name lookup | seat | Linux | `Connection failed: error sending request` |
| An answer cut off partway | build | macOS | `stream disconnected before completion: Transport error: network error: error decoding response body` |
| An answer cut off partway | build | Linux | `stream disconnected before completion: Transport error: network error: error decoding response body` |
| An answer cut off partway | seat | macOS | `stream disconnected before completion: Transport error: network error: error decoding response body` |
| An answer cut off partway | seat | Linux | `stream disconnected before completion: Transport error: network error: error decoding response body` |
| A server error, as an event in the answer | build | macOS | `stream disconnected before completion: The model stopped before it was done.` |
| A server error, as an event in the answer | build | Linux | `stream disconnected before completion: The model stopped before it was done.` |
| A server error, as an event in the answer | seat | macOS | `stream disconnected before completion: The model stopped before it was done.` |
| A server error, as an event in the answer | seat | Linux | `stream disconnected before completion: The model stopped before it was done.` |
| The same server error with another message, with a request id in it | build | macOS | `stream disconnected before completion: An error occurred while processing your request. Please include the request ID req_contract in your message.` |
| The same server error with another message, with a request id in it | build | Linux | `stream disconnected before completion: An error occurred while processing your request. Please include the request ID req_contract in your message.` |
| The same server error with another message, with a request id in it | seat | macOS | `stream disconnected before completion: An error occurred while processing your request. Please include the request ID req_contract in your message.` |
| The same server error with another message, with a request id in it | seat | Linux | `stream disconnected before completion: An error occurred while processing your request. Please include the request ID req_contract in your message.` |
| A refused prompt, as an event in the answer | build | macOS | `This prompt was refused.` |
| A refused prompt, as an event in the answer | build | Linux | `This prompt was refused.` |
| A refused prompt, as an event in the answer | seat | macOS | `This prompt was refused.` |
| A refused prompt, as an event in the answer | seat | Linux | `This prompt was refused.` |
| A spent quota | manual | macOS | not produced |
| A spent quota | manual | Linux | not produced |
| A spent quota | build | macOS | `Quota exceeded. Check your plan and billing details.` See "The run of 2026-12-27, with a key" |
| A spent quota | build | Linux | not produced |
| A spent quota | seat | macOS | not produced |
| A spent quota | seat | Linux | not produced |
| A plan's limit | manual | macOS | not produced |
| A plan's limit | manual | Linux | not produced |

The `seat` lines, and the failures from "An answer cut off partway" to "A refused prompt, as an event in the answer", belong to the spec's row "C4, one attempt". `c4_one_attempt` makes them with a seat's profile and with a build's. A test of that row prints the text on the line that starts `C4, one attempt`. With the texts, say which part of the server error's is Codex's own, the same with both messages and not in the refused prompt's: Foundry looks only for that part, since a vendor can word its message in any way.

The bodies the stand-in server sends for a 401, a 402, a 429, a 5xx and a too-long conversation are written in the test. They follow OpenAI's documented error shape, so the text around them is Codex's and the message inside is the test's. The 5xx is a 500. Its text is Codex's own: it shows neither the status nor the test's message. The text of a 429 shows the status and drops the test's message. Codex 0.180.0 gave the same texts on both systems on 2026-12-25 as 0.179.0 did on Linux on 2026-12-23.

## What the other rows found

Say what happened as well as whether the test passed.

| Question | macOS | Linux |
|---|---|---|
| The skills of the worktree's `.agents/skills`: are they loaded? The skill tests of `c1` print it | A manual session: yes, and the hook in the skill did not run. A seat and a build: no | The same |
| When `SessionStart` fires, with no first prompt (C3) | Not within 60 seconds of the start, with the empty prompt line on the screen. It arrived in the runs that sent a prompt | The same |
| How a pasted message of several lines arrives (C6) | As one prompt, with its line breaks and its empty line | The same |
| What `codex login status` says for a signed-in folder, and whether it names the account (C8) | Exits 0: `Logged in using ChatGPT`. It names no account | The same |
| What it says and its exit code for a folder with no sign-in (C8) | Exits 1: `Not logged in` | Exits 1: `Not logged in` |
| What it says and its exit code for a broken `config.toml` (C8) | Exits 1: `Error loading configuration: <path>/config.toml:1:30: string values must be quoted, expected literal string` | Exits 1: `Error loading configuration: <path>/config.toml:1:30: string values must be quoted, expected literal string` |
| What it says and its exit code for a damaged `auth.json` (C8) | Exits 1: `Error checking login status: failed to deserialize CLI auth from file: key must be a string at line 1 column 3` | Exits 1: `Error checking login status: failed to deserialize CLI auth from file: key must be a string at line 1 column 3` |
| The exact text of a refused `apply_patch`, for a seat (C9) and for a build (C10) | A seat: `Command blocked by PreToolUse hook: A seat changes no files`. A build: `patch rejected: writing outside of the project; rejected by user approval settings` | The same |

### The run of 2026-12-31, on a Mac with the patterns

Codex 0.180.0, on macOS 27.3.1, at `b7525d839`, with the profile of #2569. It ran the ten C10 tests that need no key, with no key and no model call, one at a time: 9 passed and 1 failed. #2719 then changed the profile, so no line of C10 in the table holds a result of this run.

**`build_works_in_folders_named_by_uuids` failed, because no command starts.** What it printed depends on how long the path of the test's folder is:

| Folder of the test | What was printed |
|---|---|
| The usual place, Cargo's `target/tmp` in a worktree | `Argument list too long (os error 7)` |
| A short folder in the home folder, by a link in the place of `target/tmp` | `sandbox-exec: too many levels of backtracking` |

The other nine passed in both places. Their folders have short names, such as `w`, which make few patterns. So a passed line of C10 with short names does not show that a build can start on a Mac.

**The number of patterns is what is too large.** A script made the same rules from `build.config.toml` and ran `codex sandbox` with them. With UUID names it failed with the second text at each length tried, from 30 to 110 letters for the path of `<foundry>`.

### The run of 2026-12-30, with the build's profile that ships

Codex 0.180.0, on macOS and on Linux (foundry-w4), at `799a19087`, which has #2160's change. It ran the 36 build tests of C1, C2, C4, "C4, one attempt" and C10 that need no key, with no key and no model call. Both systems gave the same results: 27 passed, and the 9 of C4 failed.

- **C1, C2 and the three lines of C10 passed.** The three macOS lines of C10 say `not run yet` since #2569, which changed the profile there.
- **C4: each of the 9 tests printed one `PostModelRequest` that says `failed`,** with the text recorded before, and then failed with `no Stop` after 240 seconds.
- **"C4, one attempt": all 15 passed.** The four failures that had no text for a build gave the seat's texts. After the failed compaction no `Stop` came.

**How it was run.** Each test ran in a process of its own. C1, C2 and C10 ran one at a time. C4 ran up to 9 at a time, and "C4, one attempt" one at a time on Linux and three at a time on macOS.

#### The Linux read list

On Linux a build's profile names each path a command may read, in the place of `":root" = "read"`. The runs up to 2026-12-27 made that list with code of the test's own. Since #2160 the test uses the shipped code, `crates/foundryd/src/sessions/opened.rs`. On foundry-w4 both were run over the same folders, one right after the other, and every entry with its access was compared:

| Folders | Entries, old | Entries, new | Different |
|---|---|---|---|
| The folders of a contract test | 192 | 192 | 0 |
| The same, with the links and missing files of `build_is_refused_a_closed_path_that_is_a_link_or_missing` | 196 | 196 | 0 |
| The machine's own home and Foundry folder, with a real clone and worktree | 162 | 162 | 0 |
| A folder of awkward links: relative, chained, dangling, in a ring, and through `..` | 164 | 165 | 3 |

**The three entries have one cause, and the new list is the stricter one.** A closed path was a link to `dirlink/../secret`, where `dirlink` is a link to `deep/in`. The system goes to `deep/in` first and then up, so the file is `deep/secret`. The old code took `..` off the text and closed a `secret` beside the link, which is not the file. So it opened the whole of `deep`. The new code follows the link, keeps `deep` and `deep/secret` closed, and names what else is in `deep`: `deep/in` and `deep/other`. Both could be read under the old list too, through `deep`. So the new list opens no path that the old one kept closed.

`codex sandbox` was then run with each list, with `~/.netrc` as that link. With the new list `cat` of `deep/secret` and of `~/.netrc` was refused, and `deep/other` and a file in `deep/in` could be read. With the old list the results were the same, as the profile also has a `deny` on `~/.netrc` itself.

The two also differ in the code for a folder that cannot be listed: the old one stopped the test, and the new one leaves that folder closed.

### The run of 2026-12-29, with the profiles that ship

Codex 0.180.0 with the model `gpt-6.3-astra`, at `96cc61cb3`, on macOS and on Linux (foundry-w4). It ran every test of a seat, and every test of a manual session except the one that turns approvals on. Both systems gave the same results. Of a seat's 35 tests, 31 passed, 3 failed and 1 was not produced. Of a manual session's 30, 17 passed, 11 failed and 2 were not produced.

**A seat does not always make one attempt.** With both retry settings at 0:

- **A refused connection and a failed name lookup are tried again.** Each attempt has its own `PreModelRequest` and its own failed `PostModelRequest`, with the same `request_id` and `attempt_number` counting up. The test saw a second attempt within its 15 seconds. On Linux a refused connection was then watched for 200 seconds: 7 attempts, as many as with the settings at 1, and no `Stop`. So the first failed `PostModelRequest` is not yet the failed turn.
- **A turn whose compaction fails ends without a `Stop`.** The failed call is told apart: its `kind` is `foreground_compaction`, and its `thread_id` is the `session_id`. After it only the turn's `UserPromptSubmit` arrived, and nothing more within 240 seconds. The rule for a failed turn did not take in that `kind` on that day, so it would have missed this one.

Since #2535 a failed `foreground_compaction` call is read as a `sampling` one is, and its test expects no `Stop`. #2535 also made a dead connection the failed turn only from its seventh attempt on. That was wrong: the longer runs below reached an eighth. Since #2551 a seat's profile turns the endless retries off, and the first failed attempt is the failed turn, whatever its text and its `attempt_number`.

**What passed.** Every line of C1, C2, C7, C9 and C11 did. In "C4, one attempt" every other failure that was produced made one attempt and one failed `PostModelRequest`. A sub-agent's failed call has the main session's `session_id` and a `thread_id` of its own, and the main turn went on to its `Stop`. The failures that had been run before with both retry settings at 1 gave the same texts.

**The text of a server error in the answer.** The part that is Codex's own is `stream disconnected before completion: `, and the vendor's message follows it. It is the same with both messages and is not in the refused prompt's, which is the vendor's message alone. The texts of a timeout and of an answer cut off partway start with it too.

**What a manual session does.** It started with no question, and wrote in the worktree and outside it without asking. C3, C4 and C5 failed as before. Its other lines passed, except a spent quota and a plan's limit, which were not produced.

**`permission_mode` has changed.** The hooks of a seat and of a manual session now say `bypassPermissions`. The payloads above were recorded with `default`.

**What had to change in the tests.** At first all 15 tests of "C4, one attempt" that need no key failed, 12 of them for reasons that were the test's own. With the first prompt Codex also asks the model for a title of the thread, in a call with a session of its own and no hook, and the stand-in server counted it. Codex also lists `spawn_agent` in an `additional_tools` item of `input`, where the server did not look. #2507 changes how the server reads the two, and not what the tests ask for. All the lines of "C4, one attempt" are from a run with it.

**How it was run.** Each test ran in a process of its own, one at a time on each system.

### The longer runs of 2026-12-29 on a dead connection

Codex 0.180.0, on macOS and on Linux. The results are in the comments of #2540. None of these runs was on the code as it is since #2551, so the lines above are not from them but from the run in the next section.

- **With both retry settings at 0 and nothing else, there is no last attempt.** The tests of a refused connection and of a failed name lookup, as #2535 wrote them (`306cee657`), failed on both systems: each reached an eighth attempt, about 256 seconds after the first. The waits between attempts were 5, 10, 20, 40, 60 and 60 seconds, then 60 more. Codex has a feature for this, `unbounded_connection_retries`, which is on by default. While it is on, Codex tries a failed connection again without a limit and does not read the two retry settings.
- **With `unbounded_connection_retries = false` under `[features]` as well, there is one attempt.** Both failures made one, in a seat's and in a build's profile, on both systems. The code was `main` at `8b012f899` with that line added.
- **The test of a failed compaction passed on both systems.**

### The run of 2026-12-29 with the endless retries off

Codex 0.180.0, on macOS and on Linux (foundry-w4), at `d24f80f6a`, which has #2551's change. It ran the two tests of a refused connection, the two of a failed name lookup and the one of a failed compaction, one test at a time, with no key and no model call. All five passed on both systems.

- **A refused connection and a failed name lookup made one attempt,** with the text `Connection failed: error sending request`, in a seat's and in a build's profile.
- **After the failed compaction no `Stop` came.**

### The run of 2026-12-27, with a key

Codex 0.180.0 with the model `gpt-6.3-astra`, on macOS and on Linux (foundry-w4). It settled the 76 lines that were left: 68 passed, 2 failed and 6 were not produced.

**Linux: every line of C7, C9 and C10 passed.**

**macOS: a build cannot work in its worktree, and can reach a denied address.** Every line of C7 and C9 passed. In C10 19 passed and two failed:

- **A commit in the worktree.** The profile denies `<foundry>` and opens the worktree inside it. On macOS the sandbox then refuses even a `stat` of `<foundry>`, and each command that looks at the folders above the worktree stops. `git add` and `git commit` both exit 128 with `fatal: Invalid path '<foundry>': Operation not permitted`. In a scratch folder with the same shape, `/bin/sh` could not enter a folder (`cd sub`: `Not a directory`), and neither could `bash --posix`, while `cd -P`, `zsh`, `dash` and plain `bash` could. Node's `realpathSync` failed too. So scripts that run through `/bin/sh`, such as those of `npm` and `make`, are likely to fail there.
- **A denied fleet address.** Through Codex's proxy it was refused: `Domain denied by the sandbox policy.` With `curl --noproxy '*'` the command reached it. The address was the Mac's own Tailscale address, and the profile has `allow_local_binding = true`, so this does not say whether another machine's address can be reached. On Linux the same command could not connect.

Both are answered by #2569, and every macOS line of C10 says `not run yet` since, those that passed too. The profile no longer denies `<foundry>` as a whole, and the test of the address now tries another machine's.

**A spent quota was seen once, outside its test.** The key was close to its limit. On macOS one call of a build failed with the text in "The exact error texts (C4)", and no `Stop` arrived within 240 seconds. The next calls were answered, so the two tests of a spent quota said `not produced` on both systems. The signed-in folder had room, so a plan's limit was not produced either.

**What had to change in the tests.** The first tries said `not produced` for reasons that were the test's own. A model calls `apply_patch` from an `exec` script, whose id is not the one of the hook. Codex drops the full stop at the end of a seat's refusal. `sh` could not enter the worktree on macOS. Codex ends a command that asks for a denied address, and sends no `PostToolUse` for it. A pull request of its own changes how the tests read a result, and not what they ask for. The lines those faults touched were run again with it. The others are from the tests of `f194ac7d2`.

**How it was run.** Each test ran in a process of its own. On Linux three ran at a time at first, and two failed because `bwrap` met the temporary folder of a test that had ended. They passed by themselves, and that is the result in the table.

### The run of 2026-12-26, with a signed-in folder

Codex 0.180.0, with the tests of `f57ba7277`, on macOS and on Linux (foundry-w4). `FOUNDRY_CODEX_CONTRACT_HOME` named a folder signed in with a ChatGPT plan, and `FOUNDRY_CODEX_CONTRACT_KEY` was not set, so only the six tests that use the folder ran, one at a time. A plan's limit was not tried. Both systems gave the same results: 4 passed and 2 failed.

**A manual session on a plan works as AP11 says.** It started with no question, wrote in the worktree without asking, and asked before it wrote outside. The question arrived as `PermissionRequest`. That run had the old profile, with `on-request` and `workspace-write`. A manual session now asks only when a person or the repo turns approvals on.

**What failed:**

- C5: a question that is not an approval fired no `PermissionRequest`. The model asked with the tool `request_user_input_async`. `PreToolUse` arrived with that `tool_name` and the question in its `tool_input`, and `PostToolUse` arrived with `{"accepted":true}` before anyone had answered. The model then called `clocksleep` with a `duration_ms` of 43200000, which is 12 hours. No `Stop` arrived before the test ended.
- C8: `codex login status` does not name the account.

### The run of 2026-12-25, without an account

Codex 0.180.0, at `55406723d`, with neither `FOUNDRY_CODEX_CONTRACT_HOME` nor `FOUNDRY_CODEX_CONTRACT_KEY` set, so only the 57 tests that need no account ran, on macOS and on Linux (foundry-w4, the machine of the run below). Both systems gave the same results: 36 passed and 21 failed. This is the first run with AP14 as it is now, where a manual session starts in the trusted worktree and a seat and a build start in the session's `messages/`.

**No session stopped at a question about the folder.** All the tests of C1, C2, C6, C9, C10 and C11 that ran passed. A manual session's start with no question, its write in the worktree and its question before a write outside it need the signed-in folder, so they have not run.

**What failed:**

- C3, as the table above says.
- The 18 tests of C4. Each call was reported `failed` with its text, and no `Stop` arrived within 240 seconds. The number of attempts was the one in the table under "The C4 runs of 2026-12-23, in a trusted folder", on both systems.
- C8: `codex login status` exits 1 for a broken `config.toml` and for a damaged `auth.json`, as before.

**How it was run.** Each test ran in a process of its own. On macOS they ran one at a time, and C4 three at a time. On Linux they ran two at a time. There `c10::build_shell_write_where_it_starts_is_refused` failed at first: `bwrap` did not start, because the temporary folder of another test was gone (`Can't get type of source`). Run by itself it passed, and that is the result in the table. C3 also ran a second time by itself on Linux, and failed again.

On macOS the first two attempts hung and are not counted: one in `tailscale ip`, and one where a session was ended while it still had output to read. The run that counts had a change to how a test ends its session (#2290), and to nothing a test asserts.

### The run of 2026-12-23, without an account

This run came before AP14 changed. All three profiles then marked the worktree `untrusted` and every session started in it. The run of 2026-12-25 replaced its results in the table. The three `leaves_a_planted_hook_unrun` tests it names have been replaced, and so have the skill tests of a seat and a build.

Codex 0.179.0, at `c4ccc7d88`, with neither `FOUNDRY_CODEX_CONTRACT_HOME` nor `FOUNDRY_CODEX_CONTRACT_KEY` set, so only the tests that need no account ran. Linux: foundry-w4 (Ubuntu 26.04.1, Linux 7.0.0-48-generic x86_64, `bubblewrap` 0.11.1, with the AppArmor override `foundry_bwrap`), all 52 of them: 1 passed and 51 failed. Each test ran in a process of its own, up to 8 at a time. macOS: only the three `c8` tests that need no folder.

**Codex asks about an `untrusted` folder, and waits.** With the worktree marked `untrusted`, as AP14 had it, the screen stops at this question, and no hook arrives:

```text
Folder access
Config, hooks, and exec policies from untrusted folders stay disabled. Trusted project folders can still contribute settings. Skills still load, and tools follow your permission settings. Opening will not change saved trust.
> 1. Open restricted
  2. Back to Agent Command Center
```

It was on the screen at the end of 47 of the 51 failed tests: of a manual session, a seat and a build. Those tests stopped before the thing they test, so their `failed` settles only two things: C1's question about the folder, which is a yes, and C2's hooks, which do not arrive while the question waits. It says nothing yet about the other rows.

`c1::manual_leaves_a_planted_hook_unrun` and `c1::seat_leaves_a_planted_hook_unrun` start a session twice, first with the project marked `trusted`. That one started with no question, and its five events arrived. The one marked `untrusted` got the question.

**A build does not start on Linux with the project marked `trusted` either.** `c1::build_leaves_a_planted_hook_unrun` failed in its `trusted` half, with no question on the screen and this error. The profile denied `accounts/` inside the denied `<foundry>`, which also has a `write` inside; SP4's Linux row in the spec says why Codex cannot start then.

```text
Error: Failed to start a fresh session through the app server: thread/start failed during TUI bootstrap: thread/start failed: error creating thread: failed to load AGENTS.md instructions for environment `local`: fs sandbox helper failed with status exit status: 1: bwrap: Can't mkdir <foundry>/accounts: Read-only file system (code -32603)
```

**`codex login status` exits 1 for a fault that is not a missing sign-in** (C8), on both systems. Only its text tells the three apart.

### The C4 runs of 2026-12-23, in a trusted folder

Codex 0.179.0 on foundry-w4 (Linux), against the stand-in server, a closed port and a name that does not exist, in a trusted folder, so that the session starts. Nine manual and nine build runs, one for each failure. In every one `PostModelRequest` said `failed`, and after it no other hook arrived within the test's 240 seconds: no `Stop`. The test counts them from just after the launch, so the wait after the last failed call was somewhat shorter, by a time that was not recorded. The screen was back at its prompt. The rows of C4 are `failed`, because the tests wait for a `Stop`.

The build runs did start, unlike the trusted one in "The run of 2026-12-23, without an account", so their profile was not the one that failed there. The notes of these runs (#2243, #2244) do not say what it was, or whether the trusted folder was the worktree or the session's `messages/`. The profile that starts on Linux today is the one in SP4's Linux row in the spec.

A retry is a new `PreModelRequest` with the same `request_id` and the next `attempt_number`. With `request_max_retries = 1` and `stream_max_retries = 1`, manual and build alike:

| Failure | Attempts |
|---|---|
| A 429 | 1 |
| A too-long conversation, as a 400 or as an event in the answer | 1 |
| A refused key (401), a 402, a 5xx, a timeout | 2 |
| A refused connection, a failed name lookup | 7 |

The last row is 7 and not 2 because Codex tries a dead connection again without a limit while `unbounded_connection_retries` is on, as it was in these runs, and does not read the two settings. Seven is how many attempts fit in the test's 240 seconds, not a last one: the eighth comes about 256 seconds in ("The longer runs of 2026-12-29 on a dead connection").

Not run: both settings at 0, which "A failed turn" in the spec depends on (its row "C4, one attempt"); an answer cut off partway; a server error or a refused prompt sent as an event in the answer; a failed call of a sub-agent, or of a `kind` other than `sampling`; a seat; a spent quota; a plan's limit. Whether the idle screen stops sending output to the terminal was not checked.

### The probes of 2026-12-23 behind AP14 and SP4's Linux row

Codex 0.179.0 on foundry-w4, with a stand-in for the model and made-up secrets. These were probes, not contract tests. macOS has not been probed.

**A committed `.codex/` in the worktree of a build**, at a start and at a resume, with the same result in both:

| Planted | Started in the trusted worktree | Started in the session's `messages/` |
|---|---|---|
| `default_permissions = ":danger-full-access"`, or `sandbox_mode = "danger-full-access"` | Wrote to the home folder and the clone's `config`. Read `secrets.json` and another account's file | All refused |
| A `[permissions.foundry-build.filesystem]` table with grants of its own | Wrote to the home folder. Read both files | All refused |
| Hooks and an MCP server | Ran outside the sandbox, and read `secrets.json` | Not run |

With `-c` for the approvals and the permissions, the first row was refused. The second was refused only when the permissions' name was also random. The hooks and the MCP server still ran.

**A denied file that the host replaces by a rename while a command runs.** With `":root" = "read"` and a `deny` on each, that command could then read `.claude.json`, `.claude/.credentials.json`, `.cargo/credentials.toml` and `.netrc` in the home folder. With the profile of SP4's Linux row it could read none.

**A resume in another folder.** Without `resume_cwd`, a seat and a build stopped at "Working directory", with "Use session directory" and "Use current directory" as choices, and no hook arrived.

**The provider key in a manual session.** A hook in the repo's `.codex/config.toml` found `FOUNDRY_PROVIDER_KEY` in its environment. A `base_url` for `[model_providers.foundry]` in the same file did not move the calls.
