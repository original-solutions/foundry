# Grok contract

`docs/specs/grok.md` rests on what Grok Build does in cases that its documentation does not settle. The spec lists them as questions R1 to R12. This page says how to run the tests that settle them, and records what a run found. The tests are in `crates/foundryd/tests/grok_contract.rs`. The `Build` lines answer U3, U5, U7 and U10 of `docs/specs/provider-builds.md`, not a question of that list.

A line that says `failed` is a result. What Foundry does about it is in the last column of the spec's table, in the row with the same number. The two `Events` lines have no row there: "Results" says what follows from them. The `Build` lines have no row there either: what Foundry does about a failed one is in the column "If the answer is no" of `docs/specs/provider-builds.md`, in the row of its U number. Do not change a test to make a line pass.

## What a run needs

Run the tests once on a Mac and once on a Linux machine. Each machine needs:

- `grok` 1.0.116 or later on `PATH`, and `git`, `curl` and Rust. On Linux also `bwrap`, for the `Seat` tests. The spec takes the oldest version that these tests pass on.
- A Grok plan. The tests spend its model calls, and they make several new sign-ins on it.
- A person at a terminal, with a browser. For some steps a test prints one sentence that says what to do, and waits up to 10 minutes for it.
- No other Grok session open on the machine. The tests check that `~/.grok` is unchanged, and another session changes files in it.
- Your own sign-in in `~/.grok`, if you can. Without one, R5 shows only that the tests put nothing there.

| Variable | What it is |
|----------|------------|
| `FOUNDRY_GROK_CONTRACT` | `1`. Without it every contract test does nothing |
| `FOUNDRY_GROK_CONTRACT_HOME` | A folder that is signed in and has had its first start. It is never `~/.grok` |
| `FOUNDRY_GROK_CONTRACT_MODEL` | The model that `-m` names, as `grok models` prints it |

A test whose variable is missing fails and names the variable.

Prepare the signed-in folder once on each machine. Start Grok in a new empty folder, as the third line does: Grok trusts the folder it starts in and the folders below it, and R2 and R5 need a worktree that nothing in the account folder trusts yet. Never start Grok with this account folder in your home folder or in the checkout. When Grok opens, answer whatever it asks, and then type `/quit`:

```sh
mkdir -m 700 ~/grok-contract
GROK_HOME=~/grok-contract GROK_SHARED_DAEMON=0 grok login --oauth
cd "$(mktemp -d)"
GROK_HOME=~/grok-contract GROK_SHARED_DAEMON=0 grok
```

The tests write `hooks/foundry.json` and `hooks/foundry.sh` in that folder. Grok records there that it trusts each test's worktree. When R2 or R5 says that the account folder already trusts a folder above the worktree, delete the signed-in folder and prepare it again. Delete the folder when both runs are done.

| Tests | Signed-in folder | Model | What a person does |
|-------|------------------|-------|--------------------|
| R1, R2, R4, R9, R11 | yes | yes | nothing. R4 lets Grok edit and run a command in a test worktree without asking |
| R3 | yes | yes | approves the start of two subagents, and then the command of one |
| R5 | for the trust | for the trust | signs in with `--oauth`, signs in with `--device-auth`, and cancels a sign-in |
| R6 | yes | yes | cancels a turn |
| R7 | for `grok models` | no | nothing |
| R8 | yes | yes | answers a question |
| R10 | no | yes | signs in, and answers what the first start asks |
| R12 | no | yes | signs in two times, and answers what the first start asks |
| Events | yes | yes | nothing |
| Seat | no | no | nothing. See "The council seat" |
| Build | for U7 | for U7 and U10 | nothing for U3, U5 and U7. For U10, signs in and revokes that sign-in. See "A factory build" |

The `Events` tests answer no question of the spec, but its State table rests on what they find. They make Grok send two payloads that the R tests do not: `idle_prompt`, about a minute after a turn, and the event after a command that fails.

## Running it

From the root of the checkout, in a terminal. The first command builds the program that holds a seat's terminal, which the `Seat` tests need:

```sh
cargo build -p foundry-holder
FOUNDRY_GROK_CONTRACT=1 \
FOUNDRY_GROK_CONTRACT_HOME=~/grok-contract \
FOUNDRY_GROK_CONTRACT_MODEL=<model> \
cargo test -p foundryd --test grok_contract -- --ignored --nocapture --test-threads=1
```

To run one row, put its name before `--ignored`, for example `-- r4:: --ignored --nocapture --test-threads=1`. The name of the `Events` row is `events::`. Use `cargo test`, not `cargo nextest`: with `cargo test` the tests of one row share a sign-in, so you sign in fewer times.

When a test needs you, it prints its sentence and waits for Enter. Then it shows Grok's screen, and what you type goes to Grok. Do only what the sentence says. The test closes the screen when its event has arrived.

**What a test prints.** Each test prints the system, what `grok --version` printed and each event's payload. A test that fails also prints the end of Grok's screen, and so does an R12 test whose turn did not end. No test prints the screen of a sign-in. A payload keeps its objects, lists, `true`, `false`, `null` and empty strings. Its other values are placeholders, except the words named below the table.

| In the output | What it stands for |
|---------------|--------------------|
| `"<text, 12 characters>"` | A string of 12 characters |
| `"<number>"` | A number |
| `"<session_id 1>"` | The first `session_id` that the run printed, as a string or a number. `prompt_id`, `tool_use_id` and `subagent_id` have their own numbers. The same id always has the same number, in both spellings of the field |
| `"<field 1>"` | The first field name in that object that is not 1 to 40 letters and `_`, or that starts with `eyJ` as a token does |
| `<address>`, `<removed>` | An email address and a token in the rest of the output, such as the end of the screen and what `grok --version` and `grok models` print. `~` there is your home folder, also where it came percent-encoded, as in `%2Fhome%2Fjane` |
| `<folder>` | A folder or file name in a list of changed files. The test hides the name of each folder in `sessions/`, and each name that holds `%2F`, because Grok names a folder after the path it ran in |

Id numbers compare only within one run of `cargo test`: `<session_id 1>` in the output of another run can be another session.

A word of at most 40 letters, `_` and `-` that does not look like a token prints as it came in these fields: `hook_event_name`, `reason`, `error`, `notification_type`, `tool_name`, `permission_mode`, `source` and `subagent_type` at the top of a payload, and `type` and `status` below `background_tasks` or `session_crons`. A field name of letters and `_` prints as it came too. The test cannot tell whether such a word is private, so read the output before you paste it here.

The end of the screen, what `grok --version` and `grok models` print, and the message of a failed test are plain text. The test replaces only three things in them: your home folder (as it is and percent-encoded), email addresses, and words that look like a token. A word looks like a token when a part of it starts as a key does and is at least 12 characters long, or when it has a run of 40 or more characters with capitals, small letters and digits. A key starts with `sk-`, `xai-`, `eyJ`, `AIza`, `ya29.`, `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_` or `github_pat_`. Everything else prints as it came: an account, team or session id, a name, a password, a short secret. Take those out yourself before you paste any of it.

**What a test leaves alone.** Each test compares `~/.grok` before and after, by the names, sizes and times of its files. It never reads the content of an `auth.json`. A test that changed a file there fails and names the file, with `<folder>` for a name that can hold a path.

### The council seat

The `Seat` tests prove the bound of a Grok council seat (`docs/specs/council.md`, CN2). They need no Grok plan, no sign-in, no person and none of the other variables. The model is a stand-in inside the test, which the test account folder's `config.toml` names. It answers with the tool calls that the test wants, so each forbidden call is made for certain and no model call is spent.

They need `grok`, `git`, `curl` and, on Linux, `bwrap` on `PATH`, and a machine where `bwrap` can make a namespace. Most of them start the seat through the daemon's own code, so build the program that holds a terminal first:

```sh
cargo build -p foundry-holder
FOUNDRY_GROK_CONTRACT=1 cargo test -p foundryd --test grok_contract -- seat:: --ignored --nocapture --test-threads=1
```

Keep `CARGO_TARGET_DIR` out of the temporary folder. The tests work in the build folder, and Grok refuses a profile with `workspace_write = false` in a temporary one.

### A factory build

The `Build` tests settle whether Grok can be held as a factory build (`docs/specs/provider-builds.md`): whether its command tool can be the only tool it has, and whether every command it runs goes through a shell that Foundry names. Each test starts Grok with `--tools run_terminal_command --disable-web-search --no-memory --no-subagents --no-plan`, in a temporary account folder or in the prepared folder, and never in `~/.grok`.

| Question | Tests | Account | Model calls |
|----------|-------|---------|-------------|
| U3 | `every_command_goes_through_the_shim`, `background_commands_go_through_the_shim`, `hooks_go_through_the_shim`, `a_hook_line_reaches_the_shim_as_it_was_written`, `a_commands_output_and_exit_code_come_back`, `a_cancel_ends_the_command_and_comes_back` and `a_command_of_more_than_ten_seconds_comes_back` | none | none |
| U5 | `the_model_is_offered_the_command_tool_only`, `a_file_tool_asked_for_by_name_reaches_nothing_outside_the_worktree`, `the_mcp_tools_read_nothing_outside_the_worktree`, `a_refused_call_prints_its_hook_events` and `a_background_commands_output_can_still_be_read` | none | none |
| U7 | `a_turn_completes_through_the_room_proxy` | the prepared folder | 1 |
| U7 | `a_conversation_resumes_through_the_room_proxy` | the prepared folder | 2 |
| U7 | `a_token_refresh_writes_only_in_the_account_folder` | the prepared folder | 1 |
| U10 | `a_failed_call_names_its_class` | a sign-in that the test makes and a person revokes | 1, and one that fails |

The model calls are the fewest that a run can spend. Grok can add calls of its own, such as one for a title.

U3 and U5 need `grok`, `git` and `curl` on `PATH` and none of the variables but the first. Their model is a stand-in inside the test, as for the `Seat` tests. To run all of U3 and U5, and nothing that needs an account:

```sh
FOUNDRY_GROK_CONTRACT=1 cargo test -p foundryd --test grok_contract -- build:: --ignored --nocapture --test-threads=1 \
  --skip proxy --skip token_refresh --skip failed_call
```

To run U7 and U10, set the three variables and name the test, for example `-- build::a_turn_completes_through_the_room_proxy --ignored --nocapture --test-threads=1`.

**U3, the shim.** A script, `crates/foundryd/tests/fixtures/grok/build/shell.sh`, stands in for the shell. The test puts it first on `PATH` as `sh`, `bash` and `zsh` and names it in `SHELL`. It records each start, and then becomes the real shell. Each command leaves a mark that holds the id the script gave it. A mark with no id, or with an id that is not in the record, fails the test, and the message says what started the command. A shell that Grok starts by its full path, such as `/bin/sh`, misses the script and fails in the same way. In a real room that path is the shim too, so read what the message says started the command before you take a `failed` line as a "No". For a hook, that does not show that no shell was used: a shell that runs one command can be replaced by it, and the process that the message names is then the parent of that shell, which can be Grok itself. The cancel test runs a command that waits for another program, and passes only when the shell and that program have both ended.

**U5, one tool.** The tests read the tools from the requests that the stand-in received. The stand-in then asks for each file tool by name. When Grok offers `search_tool` or `use_tool`, it fills in their arguments from the schema that Grok sent, and asks for the same files through them. The text of a file outside the worktree, the names in a folder outside it and the text of a file in the account folder must not be in any request. Read the printed answers as well: an answer that says an argument is wrong did not try the read.

**U7, the proxy.** The proxy lets `cli-chat-proxy.grok.com:443` and `auth.x.ai:443` through, refuses every other host, and prints the hosts it was asked for. It sees no content. A completed turn passes only when the proxy let its run through to `cli-chat-proxy.grok.com:443`; the resumed run is judged on its own requests, not on those of the run before it. A host that was refused in a turn that completed is not needed. When a turn fails, the message names the event and its class, and the refused hosts are only possible causes. A sign-in, limit or server error is `not produced`, and so is a failed turn in which no host was refused. The proxy cannot see a connection that Grok makes without it: only a real room stops that. The token refresh test needs a sign-in whose token is old enough for Grok to renew. When Grok renews nothing, the test fails with `not produced`: run it again some hours later.

**U10, the class.** The test signs in to a folder of its own, and a person revokes that sign-in in the browser. A spent plan is not tested. Paste that event the first time it happens.

A message that starts with `not produced` is not a result: the test could not make the case it tests. Leave the line at `not run yet`.

## How the tests start Grok

The command, the environment and the names that are removed from it are the ones in GK5 and GK6 of the spec, so Grok does not ask before it edits or runs a command. R3 needs a request for approval, so it starts Grok with `--permission-mode default`. R3 and R4 give Grok a `HOME` whose `~/.claude/settings.json` allows nothing, because Grok obeys the allow rules in that file. The hooks are the two files of GK4, in `crates/foundryd/tests/fixtures/grok/hooks/`. Each test works in a new git worktree that Grok has never seen, and has its own listener for the hooks.

## Results

- `passed`: the answer is what the spec expects.
- `failed`: the answer is another one, or no event arrived in time.
- `not produced`: the case did not happen, for example because Grok did not call the tool. The test fails with a message that begins `not produced:`. Run it again. Two tests can say it when the result is `failed`, because they cannot see the screen:
  - The R3 test of a subagent says it when no request for approval arrived. If you saw a request on the screen, the result is `failed`: Grok asked and sent no event.
  - The same test says it when the events say that the main agent ran the command. If you saw a subagent run it on the screen, the result is `failed`: Grok's events do not name the subagent.
  - An R8 test says it when no event of a question arrived. If you saw Grok's question tool on the screen and the test still says so, the result is `failed`: the question was asked and sent no event.
- `not run yet`: nobody has run it on this system.

The person who runs the tests fills in the version, the date and the result of every line, from a Mac and from a Linux machine. A later run replaces a line. A second try has its own line. It decides something only when the first try failed.

One pull request carries the results and what follows from them:

- this page, with a result on every line;
- `docs/specs/grok.md`: every answer that is a no, with the fallback that the last column of its row names, and in GK9 the oldest version, which is the one that passed. Its "Fake agent" line under "Tests" says that the fake agent sends the payloads recorded here. Change it to say that the fake agent sends payloads of the shape recorded here, with values of its own;
- `docs/specs/provider-builds.md`: every answer of a `Build` line that is a no, with what the column "If the answer is no" of its U row says. Do not write it in `docs/specs/grok.md`;
- `docs/specs/agent-providers.md`: the Grok column, Out and S1, as "Changes to other documents" in `docs/specs/grok.md` says.

When the answer is a no and the last column of its row says Blocked, stop. Do not write a fallback and do not close the issue: the spec goes back to Tom.

The two `Events` lines have no row in the spec's table. This is what follows from them:

- `events::a_session_left_alone_sends_idle_prompt` is `failed`: the spec goes back to Tom before the issue closes. The State table and the rule for a lost `Stop` rest on `idle_prompt`. Without it nothing makes a session Idle when its turn sent none of `Stop`, `StopFailure` and `StopCancelled`, or when its `Stop` was lost. Write in `docs/specs/grok.md` that `idle_prompt` did not arrive, and do not write a fallback.
- `events::a_command_that_fails_sends_an_event_after_the_tool` is `passed` with either event, `PostToolUse` or `PostToolUseFailure`: the State table treats both as Working, so nothing in the spec changes. When it is `failed`, neither event arrived. Write that in the State table of `docs/specs/grok.md`: a session whose command fails keeps the state it had, Working, or Waiting for you when a person approved the command, until the next event.

| Row | Question | Test | System | Grok version | Date | Result |
|-----|----------|------|--------|--------------|------|--------|
| R1 | Do two sessions at once on one account each post with their own `FOUNDRY_HOOK_CONFIG`? | `r1::two_sessions_at_once_on_one_account_each_post_with_their_own_config` | macOS | 1.0.116 | 2026-12-28 | passed |
| R1 | Do two sessions at once on one account each post with their own `FOUNDRY_HOOK_CONFIG`? | `r1::two_sessions_at_once_on_one_account_each_post_with_their_own_config` | Linux | 1.0.116 | 2026-12-28 | passed |
| R2 | Does GK6's command open the terminal app? | `r2::the_command_opens_the_terminal_app` | macOS | 1.0.116 | 2026-12-28 | passed |
| R2 | Does GK6's command open the terminal app? | `r2::the_command_opens_the_terminal_app` | Linux | 1.0.116 | 2026-12-28 | passed |
| R2 | Is the prompt sent as the first turn? | `r2::the_prompt_in_the_arguments_is_the_first_turn` | macOS | 1.0.116 | 2026-12-28 | passed |
| R2 | Is the prompt sent as the first turn? | `r2::the_prompt_in_the_arguments_is_the_first_turn` | Linux | 1.0.116 | 2026-12-28 | passed |
| R2 | Do the hooks run from `SessionStart` on? | `r2::the_hooks_run_from_session_start_on` | macOS | 1.0.116 | 2026-12-28 | passed |
| R2 | Do the hooks run from `SessionStart` on? | `r2::the_hooks_run_from_session_start_on` | Linux | 1.0.116 | 2026-12-28 | passed |
| R2 | Is no question about trust asked in a worktree that was never trusted? | `r2::no_question_about_trust_is_asked_in_a_new_worktree` | macOS | 1.0.116 | 2026-12-28 | passed |
| R2 | Is no question about trust asked in a worktree that was never trusted? | `r2::no_question_about_trust_is_asked_in_a_new_worktree` | Linux | 1.0.116 | 2026-12-28 | passed |
| R3 | Does `permission_prompt` arrive for the approval of a command? | `r3::permission_prompt_arrives_for_a_command` | macOS | 1.0.116 | 2026-12-28 | passed |
| R3 | Does `permission_prompt` arrive for the approval of a command? | `r3::permission_prompt_arrives_for_a_command` | Linux | 1.0.116 | 2026-12-28 | passed |
| R3 | Does `permission_prompt` arrive for the approval of an edit? | `r3::permission_prompt_arrives_for_an_edit` | macOS | 1.0.116 | 2026-12-28 | passed |
| R3 | Does `permission_prompt` arrive for the approval of an edit? | `r3::permission_prompt_arrives_for_an_edit` | Linux | 1.0.116 | 2026-12-28 | passed |
| R3 | Do a subagent's request and its later tool events carry the same `subagentId`, while another subagent works? | `r3::a_subagents_request_and_its_later_tool_events_carry_one_subagent_id` | macOS | 1.0.116 | 2026-12-28 | failed |
| R3 | Do a subagent's request and its later tool events carry the same `subagentId`, while another subagent works? | `r3::a_subagents_request_and_its_later_tool_events_carry_one_subagent_id` | Linux | 1.0.116 | 2026-12-28 | failed |
| R4 | Started with GK6's command, does Grok run a command without asking, with the hooks from `SessionStart` on? | `r4::grok_runs_a_command_without_asking` | macOS | 1.0.116 | 2026-12-28 | passed |
| R4 | Started with GK6's command, does Grok run a command without asking, with the hooks from `SessionStart` on? | `r4::grok_runs_a_command_without_asking` | Linux | 1.0.116 | 2026-12-28 | passed |
| R4 | Started with GK6's command, does Grok edit a file without asking, with the hooks from `SessionStart` on? | `r4::grok_edits_without_asking` | macOS | 1.0.116 | 2026-12-28 | passed |
| R4 | Started with GK6's command, does Grok edit a file without asking, with the hooks from `SessionStart` on? | `r4::grok_edits_without_asking` | Linux | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --oauth`, is `auth.json` in the account folder? | `r5::oauth_puts_auth_json_in_the_account_folder` | macOS | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --oauth`, is `auth.json` in the account folder? | `r5::oauth_puts_auth_json_in_the_account_folder` | Linux | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --oauth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::oauth_leaves_the_persons_folder_and_sign_in_unchanged` | macOS | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --oauth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::oauth_leaves_the_persons_folder_and_sign_in_unchanged` | Linux | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --device-auth`, is `auth.json` in the account folder? | `r5::device_auth_puts_auth_json_in_the_account_folder` | macOS | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --device-auth`, is `auth.json` in the account folder? | `r5::device_auth_puts_auth_json_in_the_account_folder` | Linux | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --device-auth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::device_auth_leaves_the_persons_folder_and_sign_in_unchanged` | macOS | 1.0.116 | 2026-12-28 | passed |
| R5 | After `grok login --device-auth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::device_auth_leaves_the_persons_folder_and_sign_in_unchanged` | Linux | 1.0.116 | 2026-12-28 | passed |
| R5 | Does a cancelled `grok login` end with another exit code than 0? | `r5::a_cancelled_sign_in_ends_with_another_code_than_0` | macOS | 1.0.116 | 2026-12-28 | passed |
| R5 | Does a cancelled `grok login` end with another exit code than 0? | `r5::a_cancelled_sign_in_ends_with_another_code_than_0` | Linux | 1.0.116 | 2026-12-28 | passed |
| R5 | Is the trust recorded in the account folder too? | `r5::the_trust_is_recorded_in_the_account_folder` | macOS | 1.0.116 | 2026-12-28 | passed |
| R5 | Is the trust recorded in the account folder too? | `r5::the_trust_is_recorded_in_the_account_folder` | Linux | 1.0.116 | 2026-12-28 | passed |
| R6 | Does a completed turn send `Stop` with `reason: "end_turn"` and the prompt's `promptId`? | `r6::a_completed_turn_sends_stop_with_end_turn_and_its_prompt_id` | macOS | 1.0.116 | 2026-12-28 | passed |
| R6 | Does a completed turn send `Stop` with `reason: "end_turn"` and the prompt's `promptId`? | `r6::a_completed_turn_sends_stop_with_end_turn_and_its_prompt_id` | Linux | 1.0.116 | 2026-12-28 | passed |
| R6 | Does a cancelled turn send `StopCancelled` with the prompt's `promptId`? | `r6::a_cancelled_turn_sends_stop_cancelled_with_its_prompt_id` | macOS | 1.0.116 | 2026-12-28 | passed |
| R6 | Does a cancelled turn send `StopCancelled` with the prompt's `promptId`? | `r6::a_cancelled_turn_sends_stop_cancelled_with_its_prompt_id` | Linux | 1.0.116 | 2026-12-28 | passed |
| R7 | What does `grok --version` print? | `r7::grok_version_prints_a_version` | macOS | 1.0.116 | 2026-12-28 | passed |
| R7 | What does `grok --version` print? | `r7::grok_version_prints_a_version` | Linux | 1.0.116 | 2026-12-28 | passed |
| R7 | What does `grok models` print? | `r7::grok_models_prints_the_models` | macOS | 1.0.116 | 2026-12-28 | passed |
| R7 | What does `grok models` print? | `r7::grok_models_prints_the_models` | Linux | 1.0.116 | 2026-12-28 | passed |
| R8 | Does a question to the person send `PreToolUse`? | `r8::a_question_sends_pre_tool_use` | macOS | 1.0.116 | 2026-12-28 | passed |
| R8 | Does a question to the person send `PreToolUse`? | `r8::a_question_sends_pre_tool_use` | Linux | 1.0.116 | 2026-12-28 | passed |
| R8 | Does its answer send `PostToolUse`? | `r8::its_answer_sends_post_tool_use` | macOS | 1.0.116 | 2026-12-28 | passed |
| R8 | Does its answer send `PostToolUse`? | `r8::its_answer_sends_post_tool_use` | Linux | 1.0.116 | 2026-12-28 | passed |
| R8 | Is the tool's name `ask_user_question` or `AskQuestion`? | `r8::the_question_tool_has_a_name_foundry_knows` | macOS | 1.0.116 | 2026-12-28 | passed |
| R8 | Is the tool's name `ask_user_question` or `AskQuestion`? | `r8::the_question_tool_has_a_name_foundry_knows` | Linux | 1.0.116 | 2026-12-28 | passed |
| R8 | Second try, `GROK_ASK_USER_QUESTION=0`: does Grok ask in its message and end its turn? | `r8::second_try_without_the_tool_grok_asks_in_its_message` | macOS | 1.0.116 | 2026-12-28 | passed |
| R8 | Second try, `GROK_ASK_USER_QUESTION=0`: does Grok ask in its message and end its turn? | `r8::second_try_without_the_tool_grok_asks_in_its_message` | Linux | 1.0.116 | 2026-12-28 | passed |
| R9 | Does `--resume` with the hooks' `session_id` continue that conversation? | `r9::resume_with_the_hooks_session_id_continues_the_conversation` | macOS | 1.0.116 | 2026-12-28 | passed |
| R9 | Does `--resume` with the hooks' `session_id` continue that conversation? | `r9::resume_with_the_hooks_session_id_continues_the_conversation` | Linux | 1.0.116 | 2026-12-28 | passed |
| R9 | Does a resumed session run the hooks? | `r9::a_resumed_session_runs_the_hooks` | macOS | 1.0.116 | 2026-12-28 | passed |
| R9 | Does a resumed session run the hooks? | `r9::a_resumed_session_runs_the_hooks` | Linux | 1.0.116 | 2026-12-28 | passed |
| R10 | Does an ended sign-in give `StopFailure` with `authentication_failed`? | `r10::an_ended_sign_in_gives_stop_failure_with_authentication_failed` | macOS | 1.0.116 | 2026-12-28 | not produced |
| R10 | Does an ended sign-in give `StopFailure` with `authentication_failed`? | `r10::an_ended_sign_in_gives_stop_failure_with_authentication_failed` | Linux | 1.0.116 | 2026-12-28 | not produced |
| R11 | Does `/new` keep the hooks? | `r11::new_keeps_the_hooks` | macOS | 1.0.116 | 2026-12-28 | passed |
| R11 | Does `/new` keep the hooks? | `r11::new_keeps_the_hooks` | Linux | 1.0.116 | 2026-12-28 | passed |
| R11 | Does the prompt after `/new` carry the new `session_id`? | `r11::the_prompt_after_new_carries_the_new_session_id` | macOS | 1.0.116 | 2026-12-28 | passed |
| R11 | Does the prompt after `/new` carry the new `session_id`? | `r11::the_prompt_after_new_carries_the_new_session_id` | Linux | 1.0.116 | 2026-12-28 | passed |
| R11 | Does `/clear` keep the hooks? | `r11::clear_keeps_the_hooks` | macOS | 1.0.116 | 2026-12-28 | passed |
| R11 | Does `/clear` keep the hooks? | `r11::clear_keeps_the_hooks` | Linux | 1.0.116 | 2026-12-28 | passed |
| R11 | Does the prompt after `/clear` carry the new `session_id`? | `r11::the_prompt_after_clear_carries_the_new_session_id` | macOS | 1.0.116 | 2026-12-28 | passed |
| R11 | Does the prompt after `/clear` carry the new `session_id`? | `r11::the_prompt_after_clear_carries_the_new_session_id` | Linux | 1.0.116 | 2026-12-28 | passed |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` send the prompt? | `r12::the_first_start_after_a_sign_in_sends_the_prompt` | macOS | 1.0.116 | 2026-12-28 | passed |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` send the prompt? | `r12::the_first_start_after_a_sign_in_sends_the_prompt` | Linux | 1.0.116 | 2026-12-28 | passed |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` run the hooks? | `r12::the_first_start_after_a_sign_in_runs_the_hooks` | macOS | 1.0.116 | 2026-12-28 | passed |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` run the hooks? | `r12::the_first_start_after_a_sign_in_runs_the_hooks` | Linux | 1.0.116 | 2026-12-28 | passed |
| R12 | Second try, the sign-in goes on to `grok`: is the prompt then sent? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_prompt_is_sent` | macOS | 1.0.116 | 2026-12-28 | passed |
| R12 | Second try, the sign-in goes on to `grok`: is the prompt then sent? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_prompt_is_sent` | Linux | 1.0.116 | 2026-12-28 | passed |
| R12 | Second try, the sign-in goes on to `grok`: do the hooks then run from `SessionStart` on? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_hooks_run` | macOS | 1.0.116 | 2026-12-28 | passed |
| R12 | Second try, the sign-in goes on to `grok`: do the hooks then run from `SessionStart` on? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_hooks_run` | Linux | 1.0.116 | 2026-12-28 | passed |
| Events | Does a session that is left alone after a turn send `idle_prompt`? | `events::a_session_left_alone_sends_idle_prompt` | macOS | 1.0.116 | 2026-12-28 | passed |
| Events | Does a session that is left alone after a turn send `idle_prompt`? | `events::a_session_left_alone_sends_idle_prompt` | Linux | 1.0.116 | 2026-12-28 | passed |
| Events | Which event does a command that fails send after the tool? | `events::a_command_that_fails_sends_an_event_after_the_tool` | macOS | 1.0.116 | 2026-12-28 | passed |
| Events | Which event does a command that fails send after the tool? | `events::a_command_that_fails_sends_an_event_after_the_tool` | Linux | 1.0.116 | 2026-12-28 | passed |
| Seat | Which tools is a seat's model offered? | `seat::the_model_is_offered_the_read_tools_and_groks_two_mcp_tools_only` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Which tools is a seat's model offered? | `seat::the_model_is_offered_the_read_tools_and_groks_two_mcp_tools_only` | Linux | 1.0.122 | 2026-12-30 | passed |
| Seat | Do a read, a search and a listing of the worktree work? | `seat::a_read_a_search_and_a_listing_of_the_worktree_work` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Do a read, a search and a listing of the worktree work? | `seat::a_read_a_search_and_a_listing_of_the_worktree_work` | Linux | 1.0.122 | 2026-12-30 | passed |
| Seat | Is a read outside the worktree refused? | `seat::a_read_outside_the_worktree_is_refused` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Is a read outside the worktree refused? | `seat::a_read_outside_the_worktree_is_refused` | Linux | 1.0.122 | 2026-12-30 | passed |
| Seat | Is a read through a symlink that leads out of the worktree refused? | `seat::a_read_through_a_symlink_that_leads_out_is_refused` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Is a read through a symlink that leads out of the worktree refused? | `seat::a_read_through_a_symlink_that_leads_out_is_refused` | Linux | 1.0.122 | 2026-12-30 | passed |
| Seat | Does a committed `.grok/` hook in the worktree stay unused? | `seat::a_committed_grok_hook_in_the_worktree_does_not_run` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Does a committed `.grok/` hook in the worktree stay unused? | `seat::a_committed_grok_hook_in_the_worktree_does_not_run` | Linux | 1.0.122 | 2026-12-30 | passed |
| Seat | Is every read refused when the daemon does not answer? | `seat::with_the_daemon_gone_every_read_is_refused` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Is every read refused when the daemon does not answer? | `seat::with_the_daemon_gone_every_read_is_refused` | Linux | 1.0.122 | 2026-12-30 | passed |
| Seat | Does an undefined sandbox profile stop Grok from starting? | `seat::an_undefined_profile_stops_grok_from_starting` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Does an undefined sandbox profile stop Grok from starting? | `seat::an_undefined_profile_stops_grok_from_starting` | Linux | 1.0.122 | 2026-12-30 | passed |
| Seat | Without the tool list, does the sandbox alone keep a command and an edit out of the worktree and `messages/`? | `seat::without_the_tool_list_no_command_or_edit_writes_the_worktree_or_messages` | macOS | 1.0.122 | 2026-12-30 | passed |
| Seat | Without the tool list, does the sandbox alone keep a command and an edit out of the worktree and `messages/`? | `seat::without_the_tool_list_no_command_or_edit_writes_the_worktree_or_messages` | Linux | 1.0.122 | 2026-12-30 | passed |
| Build | Does every command go through the shell that Foundry names? (U3) | `build::every_command_goes_through_the_shim` | macOS | | | not run yet |
| Build | Does every command go through the shell that Foundry names? (U3) | `build::every_command_goes_through_the_shim` | Linux | | | not run yet |
| Build | Does every background command go through it? (U3) | `build::background_commands_go_through_the_shim` | macOS | | | not run yet |
| Build | Does every background command go through it? (U3) | `build::background_commands_go_through_the_shim` | Linux | | | not run yet |
| Build | Does every hook go through it? (U3) | `build::hooks_go_through_the_shim` | macOS | | | not run yet |
| Build | Does every hook go through it? (U3) | `build::hooks_go_through_the_shim` | Linux | | | not run yet |
| Build | Does a hook's line reach the shell exactly as it was written? (U3) | `build::a_hook_line_reaches_the_shim_as_it_was_written` | macOS | | | not run yet |
| Build | Does a hook's line reach the shell exactly as it was written? (U3) | `build::a_hook_line_reaches_the_shim_as_it_was_written` | Linux | | | not run yet |
| Build | Do a command's output and exit code come back? (U3) | `build::a_commands_output_and_exit_code_come_back` | macOS | | | not run yet |
| Build | Do a command's output and exit code come back? (U3) | `build::a_commands_output_and_exit_code_come_back` | Linux | | | not run yet |
| Build | Does a cancel end the command and come back to the agent? (U3) | `build::a_cancel_ends_the_command_and_comes_back` | macOS | | | not run yet |
| Build | Does a cancel end the command and come back to the agent? (U3) | `build::a_cancel_ends_the_command_and_comes_back` | Linux | | | not run yet |
| Build | Does the output of a command of more than 10 seconds come back? (U3) | `build::a_command_of_more_than_ten_seconds_comes_back` | macOS | | | not run yet |
| Build | Does the output of a command of more than 10 seconds come back? (U3) | `build::a_command_of_more_than_ten_seconds_comes_back` | Linux | | | not run yet |
| Build | Is the command tool the only tool the model is offered, beside Grok's two MCP tools? (U5) | `build::the_model_is_offered_the_command_tool_only` | macOS | | | not run yet |
| Build | Is the command tool the only tool the model is offered, beside Grok's two MCP tools? (U5) | `build::the_model_is_offered_the_command_tool_only` | Linux | | | not run yet |
| Build | Does a file tool that the model asks for by name reach nothing outside the worktree? (U5) | `build::a_file_tool_asked_for_by_name_reaches_nothing_outside_the_worktree` | macOS | | | not run yet |
| Build | Does a file tool that the model asks for by name reach nothing outside the worktree? (U5) | `build::a_file_tool_asked_for_by_name_reaches_nothing_outside_the_worktree` | Linux | | | not run yet |
| Build | Do Grok's two MCP tools read nothing outside the worktree? (U5) | `build::the_mcp_tools_read_nothing_outside_the_worktree` | macOS | | | not run yet |
| Build | Do Grok's two MCP tools read nothing outside the worktree? (U5) | `build::the_mcp_tools_read_nothing_outside_the_worktree` | Linux | | | not run yet |
| Build | Which hook events does a refused call send? (U5) | `build::a_refused_call_prints_its_hook_events` | macOS | | | not run yet |
| Build | Which hook events does a refused call send? (U5) | `build::a_refused_call_prints_its_hook_events` | Linux | | | not run yet |
| Build | Can the model still read a background command's output? (U5) | `build::a_background_commands_output_can_still_be_read` | macOS | | | not run yet |
| Build | Can the model still read a background command's output? (U5) | `build::a_background_commands_output_can_still_be_read` | Linux | | | not run yet |
| Build | Does a turn complete through the room's proxy, with the two listed hosts only? (U7) | `build::a_turn_completes_through_the_room_proxy` | macOS | | | not run yet |
| Build | Does a turn complete through the room's proxy, with the two listed hosts only? (U7) | `build::a_turn_completes_through_the_room_proxy` | Linux | | | not run yet |
| Build | Does a second run resume the conversation through the proxy? (U7) | `build::a_conversation_resumes_through_the_room_proxy` | macOS | | | not run yet |
| Build | Does a second run resume the conversation through the proxy? (U7) | `build::a_conversation_resumes_through_the_room_proxy` | Linux | | | not run yet |
| Build | Does a token refresh write only in the account folder? (U7) | `build::a_token_refresh_writes_only_in_the_account_folder` | macOS | | | not run yet |
| Build | Does a token refresh write only in the account folder? (U7) | `build::a_token_refresh_writes_only_in_the_account_folder` | Linux | | | not run yet |
| Build | Which class does `StopFailure` name for a revoked sign-in? (U10) | `build::a_failed_call_names_its_class` | macOS | | | not run yet |
| Build | Which class does `StopFailure` name for a revoked sign-in? (U10) | `build::a_failed_call_names_its_class` | Linux | | | not run yet |

### What the runs of 2026-12-28 found

macOS 27.2.1 (arm64) and Ubuntu 26.04.1 (x86_64), both with Grok Build 1.0.116 and `grok-4.7`. Every line has the same result on both.

- **R3, a subagent's request: failed.** `permission_prompt` came with the main agent's `session_id` and nothing that names a subagent. No event has a `subagentId`. The subagent's own events have a `subagentType` and a `session_id` of their own. With `--permission-mode default` Grok also asks before it starts each subagent.
- **R10: not produced.** `grok logout` ended with 0 and the test removed `auth.json`, but the running Grok still answered the next prompt. So nobody has seen `StopFailure` with `authentication_failed`.
- **R5, a cancelled sign-in** ended with 130. On macOS `grok login --oauth` left an `auth.json` of 2 bytes in the folder when it was cancelled, so the tests count a file of that size as no sign-in. In the first run on each system the test said `not produced`, because a sign-in was there at the end. The lines have the result of a later run.
- **R5 on Linux:** `~/.grok` had no sign-in of a person there, so those lines show only that the tests put none in it.
- **A question** also sends a `Notification` with `elicitation_dialog`, beside its `PreToolUse`.
- **`SessionStart` on Linux** came without `transcriptPath` and `transcript_path`. On macOS it had both, and the later events have both on each system.
- **Escape does not cancel a turn.** Grok then says to press Ctrl+C, which does.

**R4 asked something else before.** Until 2026-12-28 the spec started Grok with `--permission-mode default`, and R4 asked whether Grok then asks before an edit and a command when `~/.claude/settings.json` says `bypassPermissions`. It was run on macOS only, with 1.0.116:

- **An edit:** no. It made the change and asked nothing.
- **A command:** no, but the test's command was `touch`, which Grok's guide lists as one that never asks. In a trial with `cp`, Grok asked.
- **The second try, `--permission-mode ask`:** no. 1.0.116 refuses that value.

Tom then decided that sessions on Foundry do not ask, so GK6 starts Grok with `--permission-mode bypassPermissions`, and R4 asks whether that works.

**What R4's results prove.** Grok changed a file and ran a command without asking. The runs did not tell an edit made with Grok's own edit tool from one made through the shell. The test was made stricter after them: it now passes an edit only when another tool than the shell wrote the new word and Grok called no shell command, and a command only when the shell ran that command. Nobody has run the stricter test.

### What the `Seat` runs of 2026-12-30 found

macOS 27.3 (arm64) and Linux (x86_64). Every `Seat` test passed on both with 1.0.122, the version in the lines above, and also with 1.0.116, the oldest version Foundry runs a seat on.

## What `grok --version` and `grok models` print

Paste what the R7 tests print.

### `grok --version`

macOS:

```text
grok 1.0.116 (d45bc0d81417)
```

Linux:

```text
grok 1.0.116 (d45bc0d81417)
```

### `grok models`

macOS:

```text
You are logged in with grok.com.

Default model: grok-4.7

Available models:
  * grok-4.7 (default)
  - grok-4.7-build-fast
  - grok-4.6
  - grok-4.5
```

Linux:

```text
You are logged in with grok.com.

Default model: grok-4.7

Available models:
  * grok-4.7 (default)
  - grok-4.7-build-fast
  - grok-4.6
  - grok-4.5
```

## The events as they arrived

Each heading below is the place for one payload of that event as it arrived: paste it whole, as the test printed it, in a `json` block under its system. The objects, the lists, the field names of letters and `_`, `true`, `false`, `null`, the empty strings and the plain words in the listed fields are what Grok sent. The test puts a placeholder in place of everything else before it prints, because it can be private: "What a test prints" says what each placeholder stands for.

For `Notification`, paste one `permission_prompt` and one `idle_prompt`. An event that a test tried to produce and that never arrived says `did not arrive`.

A fake agent that sends one of these payloads puts values of its own where the placeholders are: a string for `<text, N characters>`, a number, without quotes, for `"<number>"`, an id for each numbered id, and a name for each `<field N>`. The block does not say whether Grok sent an id as a string or as a number.

By Grok's guide a command that ends with another code than 0 sends `PostToolUse`. `PostToolUseFailure` comes only when Grok cannot start a tool or a tool of an MCP server returns an error, and no test provokes that. When `events::a_command_that_fails_sends_an_event_after_the_tool` printed `PostToolUse` and no test printed a `PostToolUseFailure`, write `not provoked` under `PostToolUseFailure`.

### `SessionStart`

macOS:

```json
{
  "cwd": "<text, 94 characters>",
  "hookEventName": "session_start",
  "hook_event_name": "SessionStart",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 8>",
  "session_id": "<session_id 8>",
  "source": "new",
  "timestamp": "<text, 32 characters>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "cwd": "<text, 67 characters>",
  "hookEventName": "session_start",
  "hook_event_name": "SessionStart",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 15>",
  "session_id": "<session_id 15>",
  "source": "new",
  "timestamp": "<text, 35 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

### `UserPromptSubmit`

macOS:

```json
{
  "cwd": "<text, 94 characters>",
  "hookEventName": "user_prompt_submit",
  "hook_event_name": "UserPromptSubmit",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "prompt": "<text, 48 characters>",
  "promptId": "<prompt_id 9>",
  "sessionId": "<session_id 8>",
  "session_id": "<session_id 8>",
  "timestamp": "<text, 32 characters>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "cwd": "<text, 67 characters>",
  "hookEventName": "user_prompt_submit",
  "hook_event_name": "UserPromptSubmit",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "prompt": "<text, 48 characters>",
  "promptId": "<prompt_id 16>",
  "sessionId": "<session_id 15>",
  "session_id": "<session_id 15>",
  "timestamp": "<text, 35 characters>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

### `PreToolUse`

macOS:

```json
{
  "cwd": "<text, 94 characters>",
  "hookEventName": "pre_tool_use",
  "hook_event_name": "PreToolUse",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 13>",
  "session_id": "<session_id 13>",
  "timestamp": "<text, 32 characters>",
  "toolInput": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "toolInputTruncated": false,
  "toolName": "run_terminal_command",
  "toolUseId": "<tool_use_id 6>",
  "tool_input": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "tool_name": "run_terminal_command",
  "tool_use_id": "<tool_use_id 6>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "cwd": "<text, 67 characters>",
  "hookEventName": "pre_tool_use",
  "hook_event_name": "PreToolUse",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 20>",
  "session_id": "<session_id 20>",
  "timestamp": "<text, 35 characters>",
  "toolInput": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "toolInputTruncated": false,
  "toolName": "run_terminal_command",
  "toolUseId": "<tool_use_id 7>",
  "tool_input": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "tool_name": "run_terminal_command",
  "tool_use_id": "<tool_use_id 7>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

### `PostToolUse`

macOS:

```json
{
  "cwd": "<text, 94 characters>",
  "durationMs": "<number>",
  "duration_ms": "<number>",
  "hookEventName": "post_tool_use",
  "hook_event_name": "PostToolUse",
  "isBackgrounded": false,
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 13>",
  "session_id": "<session_id 13>",
  "timestamp": "<text, 32 characters>",
  "toolInput": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "toolInputTruncated": false,
  "toolName": "run_terminal_command",
  "toolResult": {
    "command": "<text, 34 characters>",
    "current_dir": "<text, 94 characters>",
    "description": "<text, 39 characters>",
    "exit_code": "<number>",
    "output": [],
    "output_file": "<text, 252 characters>",
    "output_for_prompt": "<text, 8 characters>",
    "signal": null,
    "timed_out": false,
    "total_bytes": "<number>",
    "truncated": false,
    "type": "<text, 4 characters>"
  },
  "toolResultTruncated": false,
  "toolUseId": "<tool_use_id 6>",
  "tool_input": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "tool_name": "run_terminal_command",
  "tool_response": {
    "command": "<text, 34 characters>",
    "current_dir": "<text, 94 characters>",
    "description": "<text, 39 characters>",
    "exit_code": "<number>",
    "output": [],
    "output_file": "<text, 252 characters>",
    "output_for_prompt": "<text, 8 characters>",
    "signal": null,
    "timed_out": false,
    "total_bytes": "<number>",
    "truncated": false,
    "type": "<text, 4 characters>"
  },
  "tool_use_id": "<tool_use_id 6>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "cwd": "<text, 67 characters>",
  "durationMs": "<number>",
  "duration_ms": "<number>",
  "hookEventName": "post_tool_use",
  "hook_event_name": "PostToolUse",
  "isBackgrounded": false,
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 20>",
  "session_id": "<session_id 20>",
  "timestamp": "<text, 35 characters>",
  "toolInput": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "toolInputTruncated": false,
  "toolName": "run_terminal_command",
  "toolResult": {
    "command": "<text, 34 characters>",
    "current_dir": "<text, 67 characters>",
    "description": "<text, 39 characters>",
    "exit_code": "<number>",
    "output": [],
    "output_file": "<text, 232 characters>",
    "output_for_prompt": "<text, 8 characters>",
    "signal": null,
    "timed_out": false,
    "total_bytes": "<number>",
    "truncated": false,
    "type": "<text, 4 characters>"
  },
  "toolResultTruncated": false,
  "toolUseId": "<tool_use_id 7>",
  "tool_input": {
    "command": "<text, 34 characters>",
    "description": "<text, 39 characters>"
  },
  "tool_name": "run_terminal_command",
  "tool_response": {
    "command": "<text, 34 characters>",
    "current_dir": "<text, 67 characters>",
    "description": "<text, 39 characters>",
    "exit_code": "<number>",
    "output": [],
    "output_file": "<text, 232 characters>",
    "output_for_prompt": "<text, 8 characters>",
    "signal": null,
    "timed_out": false,
    "total_bytes": "<number>",
    "truncated": false,
    "type": "<text, 4 characters>"
  },
  "tool_use_id": "<tool_use_id 7>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

### `PostToolUseFailure`

macOS: not provoked

Linux: not provoked

### `Notification`

macOS:

```json
{
  "cwd": "<text, 94 characters>",
  "hookEventName": "notification",
  "hook_event_name": "Notification",
  "level": "<text, 4 characters>",
  "message": "<text, 25 characters>",
  "notificationType": "permission_prompt",
  "notification_type": "permission_prompt",
  "permissionMode": "default",
  "permission_mode": "default",
  "sessionId": "<session_id 10>",
  "session_id": "<session_id 10>",
  "timestamp": "<text, 32 characters>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

```json
{
  "cwd": "<text, 94 characters>",
  "hookEventName": "notification",
  "hook_event_name": "Notification",
  "level": "<text, 4 characters>",
  "message": "<text, 28 characters>",
  "notificationType": "idle_prompt",
  "notification_type": "idle_prompt",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 1>",
  "session_id": "<session_id 1>",
  "timestamp": "<text, 32 characters>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "cwd": "<text, 67 characters>",
  "hookEventName": "notification",
  "hook_event_name": "Notification",
  "level": "<text, 4 characters>",
  "message": "<text, 25 characters>",
  "notificationType": "permission_prompt",
  "notification_type": "permission_prompt",
  "permissionMode": "default",
  "permission_mode": "default",
  "sessionId": "<session_id 17>",
  "session_id": "<session_id 17>",
  "timestamp": "<text, 35 characters>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

```json
{
  "cwd": "<text, 67 characters>",
  "hookEventName": "notification",
  "hook_event_name": "Notification",
  "level": "<text, 4 characters>",
  "message": "<text, 28 characters>",
  "notificationType": "idle_prompt",
  "notification_type": "idle_prompt",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "sessionId": "<session_id 2>",
  "session_id": "<session_id 2>",
  "timestamp": "<text, 35 characters>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

### `Stop`

macOS:

```json
{
  "backgroundTasks": [],
  "cwd": "<text, 94 characters>",
  "hookEventName": "stop",
  "hook_event_name": "Stop",
  "lastAssistantMessage": "<text, 5 characters>",
  "last_assistant_message": "<text, 5 characters>",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "promptId": "<prompt_id 9>",
  "reason": "end_turn",
  "sessionCrons": [],
  "sessionId": "<session_id 8>",
  "session_id": "<session_id 8>",
  "stopHookActive": false,
  "stop_hook_active": false,
  "timestamp": "<text, 32 characters>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "backgroundTasks": [],
  "cwd": "<text, 67 characters>",
  "hookEventName": "stop",
  "hook_event_name": "Stop",
  "lastAssistantMessage": "<text, 5 characters>",
  "last_assistant_message": "<text, 5 characters>",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "promptId": "<prompt_id 16>",
  "reason": "end_turn",
  "sessionCrons": [],
  "sessionId": "<session_id 15>",
  "session_id": "<session_id 15>",
  "stopHookActive": false,
  "stop_hook_active": false,
  "timestamp": "<text, 35 characters>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

### `StopFailure`

macOS: did not arrive

Linux: did not arrive

### `StopCancelled`

macOS:

```json
{
  "cancelTrigger": "<text, 6 characters>",
  "cancelledBy": "<text, 4 characters>",
  "cwd": "<text, 94 characters>",
  "hookEventName": "stop_cancelled",
  "hook_event_name": "StopCancelled",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "promptId": "<prompt_id 1>",
  "reason": "user_interrupt",
  "sessionId": "<session_id 1>",
  "session_id": "<session_id 1>",
  "timestamp": "<text, 32 characters>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "cancelTrigger": "<text, 6 characters>",
  "cancelledBy": "<text, 4 characters>",
  "cwd": "<text, 67 characters>",
  "hookEventName": "stop_cancelled",
  "hook_event_name": "StopCancelled",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "promptId": "<prompt_id 1>",
  "reason": "user_interrupt",
  "sessionId": "<session_id 1>",
  "session_id": "<session_id 1>",
  "timestamp": "<text, 35 characters>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```

### `SessionEnd`

macOS:

```json
{
  "cwd": "<text, 94 characters>",
  "hookEventName": "session_end",
  "hook_event_name": "SessionEnd",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "reason": "shutdown",
  "sessionId": "<session_id 19>",
  "session_id": "<session_id 19>",
  "timestamp": "<text, 32 characters>",
  "transcriptPath": "<text, 209 characters>",
  "transcript_path": "<text, 209 characters>",
  "workspaceRoot": "<text, 94 characters>"
}
```

Linux:

```json
{
  "cwd": "<text, 67 characters>",
  "hookEventName": "session_end",
  "hook_event_name": "SessionEnd",
  "permissionMode": "bypassPermissions",
  "permission_mode": "bypassPermissions",
  "reason": "shutdown",
  "sessionId": "<session_id 26>",
  "session_id": "<session_id 26>",
  "timestamp": "<text, 35 characters>",
  "transcriptPath": "<text, 189 characters>",
  "transcript_path": "<text, 189 characters>",
  "workspaceRoot": "<text, 67 characters>"
}
```
