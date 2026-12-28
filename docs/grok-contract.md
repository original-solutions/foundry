# Grok contract

`docs/specs/grok.md` rests on what Grok Build does in cases that its documentation does not settle. The spec lists them as questions R1 to R12. This page says how to run the tests that settle them, and records what a run found. The tests are in `crates/foundryd/tests/grok_contract.rs`.

A line that says `failed` is a result. What Foundry does about it is in the last column of the spec's table, in the row with the same number. The two `Events` lines have no row there: "Results" says what follows from them. Do not change a test to make a line pass.

## What a run needs

Run the tests once on a Mac and once on a Linux machine. Each machine needs:

- `grok` 1.0.116 or later on `PATH`, and `git`, `curl` and Rust. The spec takes the oldest version that these tests pass on.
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
| R1, R2, R4, R9, R11 | yes | yes | nothing |
| R3 | yes | yes | approves a subagent's command |
| R5 | for the trust | for the trust | signs in with `--oauth`, signs in with `--device-auth`, and cancels a sign-in |
| R6 | yes | yes | cancels a turn |
| R7 | for `grok models` | no | nothing |
| R8 | yes | yes | answers a question |
| R10 | no | yes | signs in, and answers what the first start asks |
| R12 | no | yes | signs in two times, and answers what the first start asks |
| Events | yes | yes | nothing |

The `Events` tests answer no question of the spec, but its State table rests on what they find. They make Grok send two payloads that the R tests do not: `idle_prompt`, about a minute after a turn, and the event after a command that fails.

## Running it

From the root of the checkout, in a terminal:

```sh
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
| `<address>`, `<removed>` | An email address and a token in the rest of the output, such as the end of the screen and what `grok --version` and `grok models` print. `~` there is your home folder |

Id numbers compare only within one run of `cargo test`: `<session_id 1>` in the output of another run can be another session.

A word of at most 40 letters, `_` and `-` that does not look like a token prints as it came in these fields: `hook_event_name`, `reason`, `error`, `notification_type`, `tool_name`, `permission_mode`, `source` and `subagent_type` at the top of a payload, and `type` and `status` below `background_tasks` or `session_crons`. A field name of letters and `_` prints as it came too. The test cannot tell whether such a word is private, so read the output before you paste it here.

The end of the screen, what `grok --version` and `grok models` print, and the message of a failed test are plain text. The test replaces only three things in them: your home folder, email addresses, and words that look like a token. A word looks like a token when it holds `sk-`, `xai-` or `eyJ` and is long enough, or has a run of 40 or more characters with capitals, small letters and digits. Everything else prints as it came: an account, team or session id, a name, a password, a short secret. Take those out yourself before you paste any of it.

**What a test leaves alone.** Each test compares `~/.grok` before and after, by the names, sizes and times of its files. It never reads the content of an `auth.json`. A test that changed a file there fails and names the file.

## How the tests start Grok

The command, the environment and the names that are removed from it are the ones in GK5 and GK6 of the spec. The hooks are the two files of GK4, in `crates/foundryd/tests/fixtures/grok/hooks/`. Each test works in a new git worktree that Grok has never seen, and has its own listener for the hooks.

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
- `docs/specs/agent-providers.md`: the Grok column, Out and S1, as "Changes to other documents" in `docs/specs/grok.md` says.

When the answer is a no and the last column of its row says Blocked, stop. Do not write a fallback and do not close the issue: the spec goes back to Tom.

The two `Events` lines have no row in the spec's table. This is what follows from them:

- `events::a_session_left_alone_sends_idle_prompt` is `failed`: the spec goes back to Tom before the issue closes. The State table and the rule for a lost `Stop` rest on `idle_prompt`. Without it nothing makes a session Idle when its turn sent none of `Stop`, `StopFailure` and `StopCancelled`, or when its `Stop` was lost. Write in `docs/specs/grok.md` that `idle_prompt` did not arrive, and do not write a fallback.
- `events::a_command_that_fails_sends_an_event_after_the_tool` is `passed` with either event, `PostToolUse` or `PostToolUseFailure`: the State table treats both as Working, so nothing in the spec changes. When it is `failed`, neither event arrived. Write that in the State table of `docs/specs/grok.md`: a session whose command fails keeps the state it had, Working, or Waiting for you when a person approved the command, until the next event.

| Row | Question | Test | System | Grok version | Date | Result |
|-----|----------|------|--------|--------------|------|--------|
| R1 | Do two sessions at once on one account each post with their own `FOUNDRY_HOOK_CONFIG`? | `r1::two_sessions_at_once_on_one_account_each_post_with_their_own_config` | macOS |  |  | not run yet |
| R1 | Do two sessions at once on one account each post with their own `FOUNDRY_HOOK_CONFIG`? | `r1::two_sessions_at_once_on_one_account_each_post_with_their_own_config` | Linux |  |  | not run yet |
| R2 | Does GK6's command open the terminal app? | `r2::the_command_opens_the_terminal_app` | macOS |  |  | not run yet |
| R2 | Does GK6's command open the terminal app? | `r2::the_command_opens_the_terminal_app` | Linux |  |  | not run yet |
| R2 | Is the prompt sent as the first turn? | `r2::the_prompt_in_the_arguments_is_the_first_turn` | macOS |  |  | not run yet |
| R2 | Is the prompt sent as the first turn? | `r2::the_prompt_in_the_arguments_is_the_first_turn` | Linux |  |  | not run yet |
| R2 | Do the hooks run from `SessionStart` on? | `r2::the_hooks_run_from_session_start_on` | macOS |  |  | not run yet |
| R2 | Do the hooks run from `SessionStart` on? | `r2::the_hooks_run_from_session_start_on` | Linux |  |  | not run yet |
| R2 | Is no question about trust asked in a worktree that was never trusted? | `r2::no_question_about_trust_is_asked_in_a_new_worktree` | macOS |  |  | not run yet |
| R2 | Is no question about trust asked in a worktree that was never trusted? | `r2::no_question_about_trust_is_asked_in_a_new_worktree` | Linux |  |  | not run yet |
| R3 | Does `permission_prompt` arrive for the approval of a command? | `r3::permission_prompt_arrives_for_a_command` | macOS |  |  | not run yet |
| R3 | Does `permission_prompt` arrive for the approval of a command? | `r3::permission_prompt_arrives_for_a_command` | Linux |  |  | not run yet |
| R3 | Does `permission_prompt` arrive for the approval of an edit? | `r3::permission_prompt_arrives_for_an_edit` | macOS |  |  | not run yet |
| R3 | Does `permission_prompt` arrive for the approval of an edit? | `r3::permission_prompt_arrives_for_an_edit` | Linux |  |  | not run yet |
| R3 | Do a subagent's request and its later tool events carry the same `subagentId`, while another subagent works? | `r3::a_subagents_request_and_its_later_tool_events_carry_one_subagent_id` | macOS |  |  | not run yet |
| R3 | Do a subagent's request and its later tool events carry the same `subagentId`, while another subagent works? | `r3::a_subagents_request_and_its_later_tool_events_carry_one_subagent_id` | Linux |  |  | not run yet |
| R4 | Does Grok ask before a command when `~/.claude/settings.json` says `bypassPermissions`? | `r4::grok_asks_before_a_command_when_claude_settings_bypass_permissions` | macOS |  |  | not run yet |
| R4 | Does Grok ask before a command when `~/.claude/settings.json` says `bypassPermissions`? | `r4::grok_asks_before_a_command_when_claude_settings_bypass_permissions` | Linux |  |  | not run yet |
| R4 | Does Grok ask before an edit when `~/.claude/settings.json` says `bypassPermissions`? | `r4::grok_asks_before_an_edit_when_claude_settings_bypass_permissions` | macOS |  |  | not run yet |
| R4 | Does Grok ask before an edit when `~/.claude/settings.json` says `bypassPermissions`? | `r4::grok_asks_before_an_edit_when_claude_settings_bypass_permissions` | Linux |  |  | not run yet |
| R4 | Second try, `--permission-mode ask`: does Grok ask before a command? | `r4::second_try_mode_ask_asks_before_a_command` | macOS |  |  | not run yet |
| R4 | Second try, `--permission-mode ask`: does Grok ask before a command? | `r4::second_try_mode_ask_asks_before_a_command` | Linux |  |  | not run yet |
| R4 | Second try, `--permission-mode ask`: does Grok ask before an edit? | `r4::second_try_mode_ask_asks_before_an_edit` | macOS |  |  | not run yet |
| R4 | Second try, `--permission-mode ask`: does Grok ask before an edit? | `r4::second_try_mode_ask_asks_before_an_edit` | Linux |  |  | not run yet |
| R5 | After `grok login --oauth`, is `auth.json` in the account folder? | `r5::oauth_puts_auth_json_in_the_account_folder` | macOS |  |  | not run yet |
| R5 | After `grok login --oauth`, is `auth.json` in the account folder? | `r5::oauth_puts_auth_json_in_the_account_folder` | Linux |  |  | not run yet |
| R5 | After `grok login --oauth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::oauth_leaves_the_persons_folder_and_sign_in_unchanged` | macOS |  |  | not run yet |
| R5 | After `grok login --oauth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::oauth_leaves_the_persons_folder_and_sign_in_unchanged` | Linux |  |  | not run yet |
| R5 | After `grok login --device-auth`, is `auth.json` in the account folder? | `r5::device_auth_puts_auth_json_in_the_account_folder` | macOS |  |  | not run yet |
| R5 | After `grok login --device-auth`, is `auth.json` in the account folder? | `r5::device_auth_puts_auth_json_in_the_account_folder` | Linux |  |  | not run yet |
| R5 | After `grok login --device-auth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::device_auth_leaves_the_persons_folder_and_sign_in_unchanged` | macOS |  |  | not run yet |
| R5 | After `grok login --device-auth`, are the person's `~/.grok` and its sign-in unchanged? | `r5::device_auth_leaves_the_persons_folder_and_sign_in_unchanged` | Linux |  |  | not run yet |
| R5 | Does a cancelled `grok login` end with another exit code than 0? | `r5::a_cancelled_sign_in_ends_with_another_code_than_0` | macOS |  |  | not run yet |
| R5 | Does a cancelled `grok login` end with another exit code than 0? | `r5::a_cancelled_sign_in_ends_with_another_code_than_0` | Linux |  |  | not run yet |
| R5 | Is the trust recorded in the account folder too? | `r5::the_trust_is_recorded_in_the_account_folder` | macOS |  |  | not run yet |
| R5 | Is the trust recorded in the account folder too? | `r5::the_trust_is_recorded_in_the_account_folder` | Linux |  |  | not run yet |
| R6 | Does a completed turn send `Stop` with `reason: "end_turn"` and the prompt's `promptId`? | `r6::a_completed_turn_sends_stop_with_end_turn_and_its_prompt_id` | macOS |  |  | not run yet |
| R6 | Does a completed turn send `Stop` with `reason: "end_turn"` and the prompt's `promptId`? | `r6::a_completed_turn_sends_stop_with_end_turn_and_its_prompt_id` | Linux |  |  | not run yet |
| R6 | Does a cancelled turn send `StopCancelled` with the prompt's `promptId`? | `r6::a_cancelled_turn_sends_stop_cancelled_with_its_prompt_id` | macOS |  |  | not run yet |
| R6 | Does a cancelled turn send `StopCancelled` with the prompt's `promptId`? | `r6::a_cancelled_turn_sends_stop_cancelled_with_its_prompt_id` | Linux |  |  | not run yet |
| R7 | What does `grok --version` print? | `r7::grok_version_prints_a_version` | macOS |  |  | not run yet |
| R7 | What does `grok --version` print? | `r7::grok_version_prints_a_version` | Linux |  |  | not run yet |
| R7 | What does `grok models` print? | `r7::grok_models_prints_the_models` | macOS |  |  | not run yet |
| R7 | What does `grok models` print? | `r7::grok_models_prints_the_models` | Linux |  |  | not run yet |
| R8 | Does a question to the person send `PreToolUse`? | `r8::a_question_sends_pre_tool_use` | macOS |  |  | not run yet |
| R8 | Does a question to the person send `PreToolUse`? | `r8::a_question_sends_pre_tool_use` | Linux |  |  | not run yet |
| R8 | Does its answer send `PostToolUse`? | `r8::its_answer_sends_post_tool_use` | macOS |  |  | not run yet |
| R8 | Does its answer send `PostToolUse`? | `r8::its_answer_sends_post_tool_use` | Linux |  |  | not run yet |
| R8 | Is the tool's name `ask_user_question` or `AskQuestion`? | `r8::the_question_tool_has_a_name_foundry_knows` | macOS |  |  | not run yet |
| R8 | Is the tool's name `ask_user_question` or `AskQuestion`? | `r8::the_question_tool_has_a_name_foundry_knows` | Linux |  |  | not run yet |
| R8 | Second try, `GROK_ASK_USER_QUESTION=0`: does Grok ask in its message and end its turn? | `r8::second_try_without_the_tool_grok_asks_in_its_message` | macOS |  |  | not run yet |
| R8 | Second try, `GROK_ASK_USER_QUESTION=0`: does Grok ask in its message and end its turn? | `r8::second_try_without_the_tool_grok_asks_in_its_message` | Linux |  |  | not run yet |
| R9 | Does `--resume` with the hooks' `session_id` continue that conversation? | `r9::resume_with_the_hooks_session_id_continues_the_conversation` | macOS |  |  | not run yet |
| R9 | Does `--resume` with the hooks' `session_id` continue that conversation? | `r9::resume_with_the_hooks_session_id_continues_the_conversation` | Linux |  |  | not run yet |
| R9 | Does a resumed session run the hooks? | `r9::a_resumed_session_runs_the_hooks` | macOS |  |  | not run yet |
| R9 | Does a resumed session run the hooks? | `r9::a_resumed_session_runs_the_hooks` | Linux |  |  | not run yet |
| R10 | Does an ended sign-in give `StopFailure` with `authentication_failed`? | `r10::an_ended_sign_in_gives_stop_failure_with_authentication_failed` | macOS |  |  | not run yet |
| R10 | Does an ended sign-in give `StopFailure` with `authentication_failed`? | `r10::an_ended_sign_in_gives_stop_failure_with_authentication_failed` | Linux |  |  | not run yet |
| R11 | Does `/new` keep the hooks? | `r11::new_keeps_the_hooks` | macOS |  |  | not run yet |
| R11 | Does `/new` keep the hooks? | `r11::new_keeps_the_hooks` | Linux |  |  | not run yet |
| R11 | Does the prompt after `/new` carry the new `session_id`? | `r11::the_prompt_after_new_carries_the_new_session_id` | macOS |  |  | not run yet |
| R11 | Does the prompt after `/new` carry the new `session_id`? | `r11::the_prompt_after_new_carries_the_new_session_id` | Linux |  |  | not run yet |
| R11 | Does `/clear` keep the hooks? | `r11::clear_keeps_the_hooks` | macOS |  |  | not run yet |
| R11 | Does `/clear` keep the hooks? | `r11::clear_keeps_the_hooks` | Linux |  |  | not run yet |
| R11 | Does the prompt after `/clear` carry the new `session_id`? | `r11::the_prompt_after_clear_carries_the_new_session_id` | macOS |  |  | not run yet |
| R11 | Does the prompt after `/clear` carry the new `session_id`? | `r11::the_prompt_after_clear_carries_the_new_session_id` | Linux |  |  | not run yet |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` send the prompt? | `r12::the_first_start_after_a_sign_in_sends_the_prompt` | macOS |  |  | not run yet |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` send the prompt? | `r12::the_first_start_after_a_sign_in_sends_the_prompt` | Linux |  |  | not run yet |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` run the hooks? | `r12::the_first_start_after_a_sign_in_runs_the_hooks` | macOS |  |  | not run yet |
| R12 | After a sign-in, does the first start in a new `GROK_HOME` run the hooks? | `r12::the_first_start_after_a_sign_in_runs_the_hooks` | Linux |  |  | not run yet |
| R12 | Second try, the sign-in goes on to `grok`: is the prompt then sent? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_prompt_is_sent` | macOS |  |  | not run yet |
| R12 | Second try, the sign-in goes on to `grok`: is the prompt then sent? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_prompt_is_sent` | Linux |  |  | not run yet |
| R12 | Second try, the sign-in goes on to `grok`: do the hooks then run from `SessionStart` on? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_hooks_run` | macOS |  |  | not run yet |
| R12 | Second try, the sign-in goes on to `grok`: do the hooks then run from `SessionStart` on? | `r12::second_try_after_a_sign_in_that_goes_on_to_grok_the_hooks_run` | Linux |  |  | not run yet |
| Events | Does a session that is left alone after a turn send `idle_prompt`? | `events::a_session_left_alone_sends_idle_prompt` | macOS |  |  | not run yet |
| Events | Does a session that is left alone after a turn send `idle_prompt`? | `events::a_session_left_alone_sends_idle_prompt` | Linux |  |  | not run yet |
| Events | Which event does a command that fails send after the tool? | `events::a_command_that_fails_sends_an_event_after_the_tool` | macOS |  |  | not run yet |
| Events | Which event does a command that fails send after the tool? | `events::a_command_that_fails_sends_an_event_after_the_tool` | Linux |  |  | not run yet |

## What `grok --version` and `grok models` print

Paste what the R7 tests print.

### `grok --version`

macOS: not run yet

Linux: not run yet

### `grok models`

macOS: not run yet

Linux: not run yet

## The events as they arrived

Each heading below is the place for one payload of that event as it arrived: paste it whole, as the test printed it, in a `json` block under its system. The objects, the lists, the field names of letters and `_`, `true`, `false`, `null`, the empty strings and the plain words in the listed fields are what Grok sent. The test puts a placeholder in place of everything else before it prints, because it can be private: "What a test prints" says what each placeholder stands for.

For `Notification`, paste one `permission_prompt` and one `idle_prompt`. An event that a test tried to produce and that never arrived says `did not arrive`.

A fake agent that sends one of these payloads puts values of its own where the placeholders are: a string for `<text, N characters>`, a number, without quotes, for `"<number>"`, an id for each numbered id, and a name for each `<field N>`. The block does not say whether Grok sent an id as a string or as a number.

By Grok's guide a command that ends with another code than 0 sends `PostToolUse`. `PostToolUseFailure` comes only when Grok cannot start a tool or a tool of an MCP server returns an error, and no test provokes that. When `events::a_command_that_fails_sends_an_event_after_the_tool` printed `PostToolUse` and no test printed a `PostToolUseFailure`, write `not provoked` under `PostToolUseFailure`.

### `SessionStart`

macOS: not run yet

Linux: not run yet

### `UserPromptSubmit`

macOS: not run yet

Linux: not run yet

### `PreToolUse`

macOS: not run yet

Linux: not run yet

### `PostToolUse`

macOS: not run yet

Linux: not run yet

### `PostToolUseFailure`

macOS: not run yet

Linux: not run yet

### `Notification`

macOS: not run yet

Linux: not run yet

### `Stop`

macOS: not run yet

Linux: not run yet

### `StopFailure`

macOS: not run yet

Linux: not run yet

### `StopCancelled`

macOS: not run yet

Linux: not run yet

### `SessionEnd`

macOS: not run yet

Linux: not run yet
