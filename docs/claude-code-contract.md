# Claude Code contract

`sessions` takes a session's state from Claude Code's hooks. This page lists what it reads from them and what the contract test found when it ran a real session. The test is `crates/foundryd/tests/claude_contract.rs`. Run it after every Claude Code update and before every release.

Checked against **Claude Code 2.1.322** on macOS, on 2026-11-18, with the `sonnet` model through the gateway.

`OLDEST_PASSING` in `crates/foundryd/src/sessions/claude.rs` is 2.1.322. It is the oldest version on which `claude_code_posts_the_hooks_sessions_reads` ("The hooks as they arrived"), the factory tests ("The MCP server prompt") and `a_scheduled_long_skill_prompt_loads_the_skill_and_its_body_is_read` ("The first prompt") passed. Not every test on this page has run on 2.1.322:

- the failed turn (`StopFailure`, "A failed turn") and `claude_resume_reopens` ("Resuming a conversation") ran only on 2.1.332;
- `a_delivered_skills_lessons_file_is_named_by_the_prompt_and_appended_unasked`, a test that is gone ("Field lessons"), ran on 2.1.336 and 2.1.332;
- `a_resumed_factory_session_reopens_its_conversation_and_reads_the_first_prompt` ("Resuming a conversation") ran only on 2.1.354;
- `a_director_sessions_hooks_carry_transcript_path_and_the_newest_is_kept_after_clear` ("A Director session") ran only on 2.1.355;
- `a_config_folder_claude_code_never_ran_in_opens_once_only_mark_trusted_has_written_it` ("The first-run setup") ran only on 2.1.358;
- `a_scheduled_session_refuses_a_permission_request_and_waits_on_a_question` ("The permission prompt") ran only on 2.1.358;
- the two tests of `mod readable_steps` ("A failed tool call") ran only on 2.1.358;
- `a_factory_session_refuses_a_permission_request_and_never_waits_on_it` (the same section), the account tests ("Account directories") and the two tests of `mod provider_keys` ("Provider keys") have not run against a model.

So on a 2.1.322 machine, `sessions`' handling of a failed turn, a resume, the lessons edit rule, a Director session's newest transcript, a refused permission request, a failed tool call and a config folder Claude Code never ran in is unproven.

A machine takes no factory run, gate or gate session, and shows as held with the reason, when its `claude --version` is older than `OLDEST_PASSING` or its version is unknown. Each held check looks at the `claude` binary's path and file stamp (device, inode, size, mode, and modification and change times), and runs `claude --version` only when that binary has changed, five minutes after the last good read, or a minute after a failed one. A version switched behind a shim or wrapper whose own file does not change is read within five minutes, the same interval as the login check. The version is unknown when it has never been read, or when reads have failed for a minute, which is two failed reads in a row. A machine that read a version before keeps it until then. Manual sessions start on any version.

**Moving it.** Whoever records a contract run on this page also edits `OLDEST_PASSING` in the same pull request:

1. Run the contract tests on the version being recorded, and record which passed and which failed.
2. If a test that passed on the current `OLDEST_PASSING` fails on an older version, the constant stays where it is.
3. If a test fails on the current `OLDEST_PASSING` and passes on a newer version, the test needs a later Claude Code: raise the constant to the oldest version on which it passed. This is the only step that raises it.
4. If a test fails on a version newer than one it passed on, that is a regression in the newer Claude Code, and the constant stays where it is. A minimum version cannot keep a newer release off the factory, and raising it above every release would stop every factory machine. Record the failure here, then change the test or `sessions` to handle the new behaviour, or open an issue for that change.
5. If the tests pass on a version older than the constant, lower the constant to that version.
6. Update the list above: drop a test once it has passed on the constant's version, and add any new test that has not.

## Running it

```text
FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract -- --ignored --nocapture
```

It needs `claude` on `PATH` and `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` set, except the tests of `mod optional_gateway` and the `claude auth status` tests of `mod account_directories`, which remove both from their child (see "No gateway"), and the tests of `mod provider_keys`, which also remove both and take a key of their own (see "Provider keys"), and the test of `mod first_run_setup`, which sets a gateway address and token that lead nowhere and reaches no model (see "The first-run setup"). Every test but the first session test, the failed turn test, the person-session resume test and the first-run setup test also needs the holder built beside `foundryd`: run `cargo build -p foundry-holder` first. A run takes a few minutes: four short turns for the session test, one long reply for the factory test, one turn for the long skill prompt test (see "The first prompt"), one turn for the failed turn test, which reaches no model (see "A failed turn"), two turns for the person-session resume test and two turns for the factory resume test (see "Resuming a conversation"), one turn of up to 4 minutes for the factory permission test (see "The permission prompt"), which asks a factory session to run `rm -rf "$(cat target.txt)"` in its temporary worktree and checks that the folder it names is still there, and two turns for the scheduled permission test (the same section), one for the same command, also of up to 4 minutes, and one that asks a question and is left at it. The Director session test takes two short turns of the `fable` model (see "A Director session"). The skills hub tests add ten turns, in seven tests (see "The skills hub"). Without `FOUNDRY_CONTRACT=1` none of them does anything, so `cargo test` never spends a call. The suite never runs them, so an acceptance receipt names a criterion one of them proves as `test: verified crates/foundryd/tests/claude_contract.rs`, never as a suite test: the file holds `#[ignore]` tests, and the factory rejects a suite test path in such a file.

Each run marks its temporary folder as trusted in your `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`), as `sessions` does for a worktree, and the same write sets `hasCompletedOnboarding` there. Both stay. The first-run setup test uses a config folder and a home folder of its own, and leaves yours alone.

## What `sessions` reads

| Field | On | What it decides |
|---|---|---|
| `hook_event_name` | every hook | which hook it is (`Hook::from_payload`) |
| `reason` | `SessionEnd` | `clear` means `/clear` and `resume` means `/resume`: the session keeps running. Any other reason ends it |
| `source` | `SessionStart` | `clear` or `resume` empties the session's brief: its title, its current step and what Claude said |
| `prompt` | `UserPromptSubmit` | the brief's current step, and its title when it is the first prompt that is not a slash command |
| `session_id`, `transcript_path` | `UserPromptSubmit`, in a session a person started or a factory build session | the Claude conversation of the session's newest prompt and the file Claude Code keeps it in, written to the session's record as `conversation` and `transcript` (`sessions/hooks.rs`). A new `session_id` is written even when the state does not change, and keeps `since`. An empty `session_id`, or one that starts with `-`, is ignored. A factory build session, the one whose start names its run, records both too. The web lists it only while its run is stuck, it cannot be forgotten by hand, and it resumes only through the factory. A persona or the checker of a built-in review that named no pull request records neither. In a review that named one it records the pair of its first prompt only, so a `/clear` in it moves neither, and the file at `transcript_path` is deleted when a later review replaces it (`sessions/transcripts.rs`): the daemon relies on that file being `<session_id>.jsonl` in a folder of `projects`, and on its first line with a `sessionId` carrying that id. Every other factory session, and a Vims run, records neither. A Director session (a mark of kind `draft`, `ruling`, `hand-off` or `conversation`) keeps the newest `transcript_path` from any hook, in memory only, so a `/clear` moves it to the new file. A ruling's worker returns that path with its result, and a draft's worker returns it only with an answer, not when the session hands the stop to a person or fails. `director_thread::a_director_sessions_hooks_carry_transcript_path_and_the_newest_is_kept_after_clear` checks it (see "A Director session"). A build, gate or review session keeps none that way. `session_id` here is Claude Code's conversation id, not Foundry's session, which comes from the URL |
| `tool_name`, `tool_input`, `cwd` | `PreToolUse` | the brief's current step: the tool and what it acts on, from `tool_input`'s `command`, `pattern`, `url`, `query`, `description`, `file_path`, `notebook_path` or `path`, with a path shown from `cwd` |
| `tool_use_id` | `PreToolUse`, `PostToolUseFailure` | which step of the trail a failure belongs to. The daemon keeps only its hash, and a failure with no id, or whose step is not in the trail, marks nothing |
| `error`, `is_interrupt` | `PostToolUseFailure` | how the step ended. `is_interrupt: true` marks it `Stopped` and keeps nothing else. Otherwise it failed: the number after `Exit code ` at the very start of `error` is its exit code, and for a `Bash` call the last 1,000 characters of `error` are kept, with secrets hidden. Another tool's `error` is not kept |
| `tool_name`, `tool_input`, `agent_type` | `PermissionRequest`, registered in a factory session, and in a scheduled one for every tool but `AskUserQuestion` | a scheduled session's request is posted and refused, and nothing is kept. For a factory session, what the request asked about, kept as `asked.txt` in the session's folder: `Tool:` and `tool_name` (`unknown` when absent), then `Command:` and a `Bash` call's `command`, or `Input:` and what another tool acts on, picked from `tool_input` by tool name as for `PreToolUse` above, or `Input fields:` and only the names of `tool_input`'s fields when it holds none of those, never their values, then `Asked by: a <agent_type> subagent` when `agent_type` is set. The event changes no state, except that it clears stuck. A `PreToolUse` for another call, a prompt, a `Stop` or a notification that asks drops the kept request. A `PreToolUse` that names the same call in the same words keeps it, so the order of the two does not matter |
| `notification_type`, `message` | `Notification` | whether it is Claude Code's idle notice: `notification_type` `idle_prompt`, or `message` "Claude is waiting for your input". The idle notice asks nothing: it changes no state and writes no `question.txt`. Any other notification makes a starting, working or stuck session wait for you. `message` is also the brief's current step, and in a factory session that the notification makes wait, `question.txt` in the session's folder, followed by the kept `PermissionRequest`'s lines when there is one |
| `background_tasks[].type`, `background_tasks[].status` | `Stop`, `StopFailure` | whether the turn ended or only paused while its background work runs. An entry of `type` `subagent` or `workflow` whose `status` is `running` or `pending` is a background agent at work: Claude Code wakes the main thread when it ends, so the session stays working. Any other entry, such as a `shell` or `monitor` left running, does not hold the session, nor does a list that is empty or absent |
| `background_tasks[].type`, `background_tasks[].status`, `session_crons` | `Stop`, `StopFailure` | whether the session is at rest, which the workspace tidy needs before it archives or clears anything. It is when `background_tasks` is an array with no entry whose `status` is `running` or `pending`, apart from a `dream` or an `auto-mode scan`, and `session_crons` is empty or absent. An absent `background_tasks` leaves it not at rest, and so does a `UserPromptSubmit`, `PreToolUse`, `PostToolUse` or a `PostToolUseFailure` that counts as one. It is kept as `<session>.at-rest` beside the session's settings file, and changes no state |
| `last_assistant_message` | `Stop` | what the brief says Claude said. In a factory session, also the turn file, `turns/<n>.txt` in the session's folder, also when the session stays working. A turn whose last non-blank line starts with `FACTORY-DONE` or `FACTORY-STOP` makes the session idle whatever `background_tasks` lists |
| `last_assistant_message`, `error` | `StopFailure` | the turn ended because a model request failed. `last_assistant_message` is what the brief says Claude said, and in a factory session the turn file, `turns/<n>.txt`, as on `Stop`. In a factory session, `error` is written to the turn's error file, `turns/<n>.error` in the session's folder, and a `StopFailure` with no `error` is stored as `unknown` (`sessions/hooks.rs`). The brief ends its current step on it as on `Stop`. `background_tasks` is read as on `Stop`, and a `last_assistant_message` that ends on a result line makes the session idle the same way. A `StopFailure` whose `background_tasks` keeps the session working is read as a `Stop` that does: no error file is written for its turn, and one already there is removed |

The session comes from the URL the hook posts to, `/hooks/<session>`, not from the body. Nothing else in the body is read. Only `hook_event_name`, `SessionEnd`'s `reason`, `Notification`'s `notification_type` and `message`, and `Stop`'s and `StopFailure`'s `background_tasks` and `last_assistant_message`, `PostToolUseFailure`'s `tool_use_id` and `is_interrupt`, and the `tool_use_id` of the `PreToolUse` it answers change the session's state. `Hook::from_payload` in `sessions/state.rs` reads all but the last three. `Brief::note` in `sessions/brief.rs` reads those, and `answered` in `sessions/hooks.rs` acts on what it says: a failure with no `tool_use_id`, or with one no kept step has, changes no state, also when the same call passing would. The brief (`sessions/brief.rs`) is kept in memory for the UI and never written to a record. The factory's files are written by `sessions/turns.rs`.

## The hooks as they arrived

Every field each hook carried on 2.1.322. Only the fields above are read; the rest is here so a change shows up in a diff of this page.

| Hook | Fields |
|---|---|
| `SessionStart` | `cwd`, `hook_event_name`, `model`, `session_id`, `source` (`startup`), `transcript_path` |
| `UserPromptSubmit` | `cwd`, `hook_event_name`, `permission_mode`, `prompt`, `prompt_id`, `session_id`, `transcript_path` |
| `PreToolUse` | `cwd`, `effort`, `hook_event_name`, `permission_mode`, `prompt_id`, `session_id`, `tool_input`, `tool_name`, `tool_use_id`, `transcript_path` |
| `PostToolUse` | the `PreToolUse` fields, plus `duration_ms` and `tool_response` |
| `PostToolUseFailure` | not seen on 2.1.322, which was run before `sessions` registered it. On 2.1.358, a failing command sent only this hook and no `PostToolUse`, with the `tool_use_id` of its `PreToolUse`, and `error` (`Exit code 1`, then the error output), `is_interrupt` and `duration_ms`. In the run of 2027-01-02 it carried `context_window`, `cwd`, `duration_ms`, `effort`, `error`, `hook_event_name`, `is_interrupt`, `model`, `permission_mode`, `prompt_id`, `session_id`, `tool_input`, `tool_name`, `tool_use_id` and `transcript_path` |
| `Notification` | `cwd`, `hook_event_name`, `message`, `notification_type`, `prompt_id`, `session_id`, `transcript_path`. For a permission dialog, `notification_type` is `permission_prompt` and `message` is "Claude needs your permission" |
| `Stop` | `background_tasks`, `cwd`, `effort`, `hook_event_name`, `last_assistant_message`, `permission_mode`, `prompt_id`, `session_crons`, `session_id`, `stop_hook_active`, `transcript_path`. `background_tasks` is an array on every `Stop`, empty when nothing is in flight, and the test asserts it is an array on each one and that `sessions` reads each `Stop` of its turns as a plain `Stop` and each permission dialog's `Notification` as one that asks. In a probe of 2.1.322 (#504), a turn that ended with a background shell and agent at work listed `{"id": …, "type": "shell", "status": "running", "command": …}` and `{"id": …, "type": "subagent", "status": "running", "agent_type": …}` |
| `SessionEnd` | `cwd`, `hook_event_name`, `prompt_id`, `reason` (`prompt_input_exit` after `/exit`), `session_id`, `transcript_path` |
| `StopFailure` | `cwd`, `effort`, `error`, `hook_event_name`, `last_assistant_message`, `prompt_id`, `session_id`, `transcript_path`. Seen on 2.1.332 (see "A failed turn"), not 2.1.322. It carried no `background_tasks`, which `sessions` reads as an empty list for the state, and as not at rest for the tidy |

## Which hooks arrive after each step

The hooks are the nine `sessions` registers; the test sees no others. The runs recorded here were made when it registered eight, without `PostToolUseFailure`, so they could not see that one. No step has a tool that fails by itself, so the test does not require a `PostToolUseFailure` (see "A failed tool call"). The test's steps never trigger `StopFailure` either: a turn cannot be made to fail a model request on demand through a working gateway, so it is checked on its own (see "A failed turn"), and the test checks that each of the other seven arrived. The state is what `next_state` makes of them, in order, from `starting`. A `Stop` is not always idle: one whose `background_tasks` lists a background agent at work leaves the session working, unless its turn ends on a result line. The test's turns start no background work, so each `Stop` below makes the session idle.

The test asserts each row exactly: these hooks, in this order, and no other of the nine by the end of the step. A step that ends on a key press waits 15 seconds after it before it checks.

| Step | Hooks, in order | State after |
|---|---|---|
| Start in a fresh folder | `SessionStart` | idle |
| A shell command the default mode runs without asking (`echo`) | `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop` | idle: the `Stop` lists no background agent at work |
| A write, permission answered yes | `UserPromptSubmit`, `PreToolUse`, `Notification`, `PostToolUse`, `Stop` | idle: the `Stop` lists no background agent at work |
| A write, permission denied with "No" | `UserPromptSubmit`, `PreToolUse`, `Notification`, then none of the eight in the 15 seconds after the answer | waiting for you |
| Esc while a shell command runs (`ping`, answered yes) | `UserPromptSubmit`, `PreToolUse`, `Notification`, then none of the eight in the 15 seconds after Esc | waiting for you |
| `/exit` | `SessionEnd`, then the process exits 0 | finished |

An early run left the session idle for three minutes and got a `Notification` after the `Stop`. That is Claude Code's idle notice: `notification_type` `idle_prompt` and `message` "Claude is waiting for your input". Claude Code sends it about a minute after a turn ends, once no background agent of the session is at work. `sessions` reads it as `Hook::IdleNotice`, which changes no state, whatever the state, and writes no `question.txt`. The permission dialogs' `Notification`s in the rows above are not idle notices: their `notification_type` is `permission_prompt`, so they make the session wait for you.

No hook says the denial was taken, so the test reads the screen after the answer. The words changed between versions, and the test accepts either; it fails when neither shows:

- **2.1.322** shows "⎿ User rejected write to denied.txt". Seen on Linux on 2026-11-29; the check looked for "User rejected" in it until 2.1.332.
- **2.1.332** shows "⎿ Rejected write to denied.txt", and not "User rejected". Seen on Linux on 2026-11-29, with the `sonnet` model through the gateway. Looking only for "User rejected", the plain test failed at the denial on 2.1.332; with the new words it passes.

### A failed tool call

`PostToolUseFailure` is registered for every Claude session on a fleet machine, with the matcher `*`. A session on Vims does not register it: its relay keeps no steps, and reads no failure. While a turn runs it counts as a `PostToolUse` for the session's state and for everything else that reads hooks, and only the trail tells them apart ([readable-steps.md](specs/readable-steps.md), RS2). One that comes after its turn ended, and one with `is_interrupt: true`, only marks its step. A `Stop` or `StopFailure` that waits for a background agent does not end the turn, and neither does a prompt after it, as the notice of a finished agent is. Such a `StopFailure` is not marked as a failed end. A failure whose step is not kept changes nothing, so a session that waits for you reads so until its next hook.

Two tests in `mod readable_steps` look at it. Both give the real hooks to the daemon's own `Brief`. Both passed on 2027-01-02, on macOS with **Claude Code 2.1.358** and the `sonnet` model through the gateway, in 31 s together:

- `of_two_commands_asked_for_together_only_the_one_that_fails_is_marked` asks for two commands in one message. One passes and one exits 3 after 10,000 characters of error output. It checks that only the second sends `PostToolUseFailure`, with the `tool_use_id` of its `PreToolUse`, and that its step alone is marked, with exit code 3 and the last 1,000 characters. The hooks were `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreToolUse`, `PostToolUseFailure`, `Stop`: Claude Code ran the two one after the other. So this run does not show two commands that overlap, or a failure that arrives before the other's result. The tests with the fake agent do.
- `esc_during_a_command_shows_which_hooks_arrive` presses Esc while a command runs and prints each hook that arrives. When a `PostToolUseFailure` comes, it must have `is_interrupt: true` and the step reads `Stopped`. When none comes, the step looks as it does without one. None came: Claude Code showed `Interrupted`, and in the 15 seconds after Esc no hook of any kind arrived. The turn's only hooks were `UserPromptSubmit` and `PreToolUse`. So a command stopped with Esc has no mark in Steps, and `Stopped` shows only if some Claude Code sends `is_interrupt: true`.

### A failed turn

`a_turn_whose_model_request_fails_posts_stop_failure_with_its_error` starts a session as the test above does, but with `ANTHROPIC_BASE_URL` set to a server on loopback that answers every request with 429 and an Anthropic `rate_limit_error` body, and with `CLAUDE_CODE_MAX_RETRIES=0`, so Claude Code gives up at the first refusal. No request leaves the machine and no model call is spent. It types one prompt and checks that the turn posts exactly `UserPromptSubmit`, then `StopFailure`, with no `Stop`; that the `StopFailure` carries `error` `rate_limit` and a `last_assistant_message` that holds the gateway's message; and that `Hook::from_payload` reads it as `Hook::StopFailure`.

- **2.1.332**, on Linux on 2026-12-05: `last_assistant_message` was "API Error: Request rejected (429) · " and the gateway's message. The `StopFailure` carried no `background_tasks`. A probe with `claude -p` against a server that answered 400 got `error` `unknown`.

## Resuming a conversation

The daemon relies on `claude --resume <id>` reopening a conversation, with its earlier turns, in a folder that was deleted and recreated at the same path. Resume on a settled session (`docs/specs/settled-sessions.md`) runs it with the `session_id` of the session's newest `UserPromptSubmit`, in the workspace's worktree, which an archive removed and the restore adds again from the kept branch. Claude Code finds a transcript by the folder it ran in, so the path has to match.

`claude_code_posts_the_hooks_sessions_reads` checks that its first prompt's `UserPromptSubmit` carries a non-empty `session_id` and a `transcript_path` naming a file that exists once the turn's `Stop` has come.

`resume::claude_resume_reopens_a_conversation_in_a_worktree_removed_and_added_again_at_the_same_path` adds a git worktree on a new branch, marks it trusted, and starts `claude --settings <file> --model <model>` in it, with the flags the session test adds. A session a person or a schedule starts, or a person resumes, also has `--dangerously-skip-permissions`, which this test leaves out (see "Where the test differs from a real session"). One turn gives the model a random codeword, and the test keeps that turn's `session_id` and checks its `transcript_path` as above, then `/exit`s. It removes the worktree with `git worktree remove --force`, checks the folder is gone, and adds it again at the same path from the same branch. It then starts the same command with `--resume <session_id>` after it in that folder, and asks for the codeword, with no tool. The resumed `SessionStart` must have `source` `resume` and the same `session_id`, the resumed turn's `UserPromptSubmit` the same `session_id` and `transcript_path`, and its `Stop` the codeword in `last_assistant_message`. It spends two model calls.

Run on 2026-12-12 on Linux, with **Claude Code 2.1.332** and the `sonnet` model through the gateway, with `FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract -- --ignored --nocapture --test-threads=1 claude_code_posts_the_hooks_sessions_reads claude_resume_reopens`. Both passed. In the recreated worktree:

- The resumed session's `SessionStart` had `source` `resume`, and the same `session_id` and `transcript_path` as the first session.
- The resumed turn's `UserPromptSubmit` carried that same `session_id`, so a resumed conversation keeps its id.
- The resumed turn replied with the codeword.

`factory_resume::a_resumed_factory_session_reopens_its_conversation_and_reads_the_first_prompt` does the same for a factory build session, through `Sessions::start_factory_resumed` with a factory session's flags and settings. One turn gives a codeword, the session ends, and the resumed attempt gets a first prompt that names a message file.

Run on 2026-12-22 on Linux, with **Claude Code 2.1.354** and the `sonnet` model through the gateway, with `FOUNDRY_CONTRACT=1 cargo test --locked -p foundryd --test claude_contract factory_resume -- --ignored --nocapture`. It passed in 11.45 s. An earlier run the same day failed on the test's own order: it looked for the transcript file before the first turn's `Stop`, when Claude Code had not written it yet. In the resumed session:

- `SessionStart` had `source` `resume` and the first session's `session_id`.
- The first prompt, typed by Foundry, fired `UserPromptSubmit` with the same `session_id` and `transcript_path`.
- The reply held the codeword and ended in the result line.

## Gaps this leaves in `sessions`

1. **An interrupted turn posts none of the eight hooks registered at the time of the run.** `PostToolUseFailure` was not one of them. On 2.1.358, with it registered, it does not come either ("A failed tool call"). There is no `Stop` after Esc, so the session keeps the state it had. The run saw `waiting for you`, because the interrupted `ping` had asked for permission. A tool that asks nothing would leave the session `working`, which turns `stuck` after 10 minutes; that follows from no hook arriving, and the run did not try it. `sessions` needs a rule for this.
2. **A denied permission posts none of those eight hooks.** The session shows `waiting for you` until the next prompt. The agent is at its prompt by then, so this is close to true, but it is not the dialog the state was set for.
3. **Answering yes posts none of those eight hooks.** From the answer until the tool's `PostToolUse`, the session shows `waiting for you` while the tool runs. For a long command that is the whole run.
4. **No session on a fleet machine follows the machine's permission mode.** `sessions` passes no `--permission-mode` to any session. A Claude session a person or a schedule starts, or a person resumes, on a fleet machine gets `--dangerously-skip-permissions` instead ([session-permissions.md](specs/session-permissions.md), SP10). On the machine the test was written on, 2.1.322 started in auto mode, which answers permission dialogs itself. Whether a session in auto mode ever posts `Notification`, and so ever shows `waiting for you`, was not checked.

Claude Code has hook events `sessions` does not register for a plain session, such as `PermissionRequest`. A factory session and a scheduled one register `PermissionRequest` (see "The permission prompt"). The test cannot see it, so whether it marks a permission answer is unchecked. `PostToolUseFailure` is registered for every Claude session on a fleet machine, and on 2.1.358 it does not mark an interrupt (`esc_during_a_command_shows_which_hooks_arrive`). The `sessions` issue that adds a rule for gap 1 should register `PermissionRequest` and look before it picks one.

## The first prompt

A session's first prompt is not an argument, where every user on the machine could read it. `sessions` types it into the terminal instead, as `claude::typed_prompt` writes it: a bracketed paste of the prompt, then Enter, in one write, once `SessionStart` has come and then the output has turned bracketed paste on. A sign seen only before `SessionStart` counts one second after it, by when the input box is drawn: that is an earlier screen's sign, or the box's own when its hook reached the daemon late. A sign in what the terminal already held when `sessions` attached to it counts the same way, also when it attaches again after the holder cut it off: nothing says when that was written.

- **When to type it.** 2.1.322 turns bracketed paste on (`ESC[?2004h`) about a second after it starts, once its input box takes keys. `SessionStart` arrives before that, while the box is still being drawn (in the probe, the hook ran 0.70 s after start and the sign came at 0.89 s), so it alone is not the sign. The test checks the sign is on the screen within half a second of seeing `SessionStart`, half of the grace above; a sign already there passes at once, so the test does not check the order. A paste written at once after `ESC[?2004h` is taken. The trust prompt turns bracketed paste on too, so in a folder Claude Code does not trust, the paste and its Enter would answer that prompt, whose default is "No, exit". `sessions` marks every worktree trusted, and does not type on a sign that came before `SessionStart`, which such a screen holds back until it is answered. Whether Claude Code turns bracketed paste on again when the input box replaces such a screen was not probed.
- **What arrives.** `UserPromptSubmit` reports the paste as one prompt with its newlines, exactly, up to three lines and about 800 characters. A longer paste arrives as Claude Code reports any long paste: the text inside `<pasted_content id="…">` tags, after two blank lines. Typing the prompt as keys does not avoid this: Claude Code takes a fast run of more than 800 characters as a paste too, and a tab typed as a key is dropped.

These were found by hand with a `UserPromptSubmit` hook that exits 2, which blocks the prompt, so no model call was spent. The test types its first prompt the moment `sessions` would, as it would, and checks it arrives unchanged.

**A long skill prompt.** A first prompt that starts with a slash command (`/name` or `/plugin:name`) and is over three lines or about 800 characters would arrive inside `<pasted_content>`, where Claude Code does not read the command, so the skill would not load. `sessions` keeps a margin below that limit: a slash-command first prompt over one line or 500 characters goes through a file. `sessions` writes the whole prompt to `<sessions dir>/<id>.prompt.md` (0600) and types one line instead: the command, or its whole first line when that is at most 200 characters, then ` -- before anything else, use the Read tool to read the full prompt in <path>`, at most 500 characters in all. For the prompt, the session's settings add one allow rule, for that one file, beside the rules for the skills hub and its lessons: `Read(/` then the body file's absolute path, the sessions dir resolved and joined with `<id>.prompt.md`, with any `*`, `?`, `[`, `]` or `\` escaped, then `)`, as in `Read(//var/lib/foundry/sessions/<id>.prompt.md)`. So a session whose permission mode would ask reads the file unasked. `a_scheduled_long_skill_prompt_loads_the_skill_and_its_body_is_read` starts a session as a schedule does, through `Sessions::start_chosen` with an `origin`, with a fixture skill `x` in the worktree and a prompt of `/x` and 40 more lines, over 2,000 characters, whose last line asks for a marker. It checks that `UserPromptSubmit` reports the typed line exactly, with no `<pasted_content>`; that a `PostToolUse` of the built-in `Read` tool names the body file, both paths resolved; that no `Notification` of type `permission_prompt` comes before `Stop`; and that the reply holds the skill's marker and the body's. It passed on Claude Code 2.1.322 on macOS, on 2026-12-03, with the `sonnet` model through the gateway. The rule's path form above needed no change.

That run started its session with no `origin` and with `--permission-mode default`, when such a session got no permission flag. The test now starts one that has `--dangerously-skip-permissions`, so a new run no longer shows that the allow rule is what lets the read through. It has not been run since that change.

## The trust prompt

In a folder it has not seen, 2.1.322 opens with "Is this a project you created or one you trust?" and "No, exit" selected. `SessionStart` does not arrive until it is answered. `sessions` marks the worktree trusted in Claude Code's state file before it starts a session. The test starts in a fresh temporary folder with that mark and checks the prompt never shows. With the mark left out, the test fails at the start, naming the trust prompt.

## The first-run setup

In a config folder it has never run in, as a new account's is, 2.1.358 opens with "Choose the text style that looks best with your terminal", before the trust prompt. `SessionStart` does not arrive until it is answered. The write that marks the worktree trusted also sets `hasCompletedOnboarding`, and the session then opens with neither. `first_run_setup::a_config_folder_claude_code_never_ran_in_opens_once_only_mark_trusted_has_written_it` starts Claude Code in an empty config folder that only `mark_trusted` has written and waits for `SessionStart`. It sends no prompt and spends no model call. It passed on Claude Code 2.1.358 on macOS, on 2027-01-01. With `hasCompletedOnboarding` left out of the write it fails, with that question on the screen.

## Where the test differs from a real session

The test writes the settings file and curl config with the daemon's own functions and starts `claude --settings <file> --model <model>` in a PTY with the gateway variables. A Claude session a person or a schedule starts, or a person resumes, on a fleet machine also gets `--dangerously-skip-permissions`, and `skipDangerousModePermissionPrompt: true` in its settings file ([session-permissions.md](specs/session-permissions.md), SP10). The test has neither, so what it shows about permission prompts holds for default mode, which no Claude session Foundry starts on a fleet machine uses. Apart from that, it changes five things.

- It passes `--setting-sources ""`, so the user settings of the machine running it (their hooks, permission rules and `env`) cannot change what the session asks or posts.
- It passes `--permission-mode default`. On the machine the test was written on, 2.1.322 started in auto mode, which answers permission dialogs itself, so no `Notification` would come.
- It unsets every inherited `CLAUDE*` variable but `CLAUDE_CONFIG_DIR` and the ones it sets itself, such as the failed turn test's `CLAUDE_CODE_MAX_RETRIES`. That removes the `CLAUDECODE` and `CLAUDE_CODE_*` a parent Claude Code session sets, so it can run from inside Claude Code.
- The hooks post to a recorder in the test that checks the bearer token the way the daemon does, not to the daemon itself.
- It opens its own 120x40 PTY. A real session runs in the holder's 80x24 one.

## A factory session

`a_factory_session_starts_unasked_and_keeps_its_whole_reply` starts a factory session the way the factory does, through the daemon's own `Sessions::start_factory`: the holder, the factory settings file, `local_factory_args` with `--effort low` (see "The MCP server prompt"), a made-up token for the login in the environment, and the first message typed as a line that names a private body file in the session's folder. Claude Code runs under `env` with `CLAUDE_CONFIG_DIR` set to a fresh folder that holds one user skill, `foundry-contract-decoy`, so no user settings and no earlier acceptance of the bypass mode can keep the confirmation away, and with every inherited `CLAUDE*` variable unset. The body asks for a reply of 150 lines, `line N of the foundry contract reply` for N from 1 to 149 and `FACTORY-STOP: stuck` last.

It checks five things:

- **No confirmation.** `SessionStart` arrives and the screen never shows "Bypass Permissions mode", or "New MCP server found" (see "The MCP server prompt"). Without `skipDangerousModePermissionPrompt: true` in the settings file, the confirmation holds `SessionStart` back and the test fails at the start (spec check 1).
- **The typed line arrives exactly.** `UserPromptSubmit` reports the line with the body file's path in it, character for character (spec check 6). The body file holds the body, and the line stays under 800 characters, so Claude Code does not take it as a paste.
- **The turn file is the whole reply.** `turns/1.txt` in the session's folder, and `Sessions::turn_text` for turn 1, equal the `Stop` hook's `last_assistant_message`, which equals the transcript's last assistant text. Every one of the 149 numbered lines is in it, in order, and its last line is the result line (spec check 2).
- **The `Stop` lists its background work.** The `Stop` hook carries `background_tasks` as an array, which `sessions` reads to tell a turn that ended from one whose background agent still works.
- **The hub, and no skill of the account's own.** The transcript's `skill_listing` does not list `foundry-contract-decoy`, a skill in the session's `CLAUDE_CONFIG_DIR/skills`. When the home the test runs under holds `.claude/skills/factory-build/SKILL.md`, the start staged the whole hub under `<data dir>/hub-stage`, whose `.claude/skills` is a link to the hub, and the listing names `factory-build`. Without `--setting-sources project,local`, Claude Code lists the decoy.

The daemon's factory start refuses a machine whose own git setup would answer github.com before the askpass. Such a machine cannot run factory sessions, and the test fails there at the start, naming what it found.

### What was seen

The test was written against **Claude Code 2.1.331** on Linux, on 2026-11-25, and was compiled and seen skipped without `FOUNDRY_CONTRACT=1`. Its first run against the model, with **Claude Code 2.1.322** on macOS on 2026-11-29, stopped at the first-run theme picker before `SessionStart`, since the fresh config folder had never been set up. The test now writes `{"hasCompletedOnboarding":true}` into that folder's `.claude.json` first, as on any machine that has run Claude Code, and the run passes. That key does not accept the bypass mode, so the check on the confirmation still holds.

What it checks was seen by hand with **Claude Code 2.1.322** on macOS, on 2026-11-22:

- Under a config folder that never accepted the mode, `--dangerously-skip-permissions` stops at "WARNING: Claude Code running in Bypass Permissions mode" with "No, exit" selected, and `SessionStart` never comes. With `skipDangerousModePermissionPrompt: true` in the file given to `--settings`, the same folder starts with no confirmation.
- A first line of 109 characters naming a file outside the worktree, typed as `sessions` types a first prompt, arrived in `UserPromptSubmit` exactly, and the model's first tool call read the file.
- A final message of 150 lines and 7,772 characters arrived in `last_assistant_message` whole, equal to the transcript's last assistant text, with the result line last. The field holds the text after the turn's last tool call only, so the body asks for no tool after reading the file.

## A Director session

`director_thread::a_director_sessions_hooks_carry_transcript_path_and_the_newest_is_kept_after_clear` starts a session with the daemon's own `Sessions::start_director_session`, so with `--tools Read,Grep,Glob`, `--setting-sources ""` and the `fable` model, in the same fresh folders as the factory session test. It takes one turn, types `/clear`, and takes another. Every hook of both turns must carry a non-empty `transcript_path`, `/clear` must post `SessionEnd` with `reason` `clear` and then `SessionStart` with `source` `clear` and a new path, and `Sessions::transcript` must give the first turn's path before the `/clear` and the second turn's after it. Both files must exist.

```text
FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract -- --ignored --nocapture a_director_sessions_hooks_carry_transcript_path_and_the_newest_is_kept_after_clear
```

Run on 2026-12-22 on Linux, with **Claude Code 2.1.355** and the `fable` model through the gateway. It passed. `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse` and `Stop` of the first turn, and the `SessionEnd` of the `/clear`, named one file. The `SessionStart` after it and the second turn's `UserPromptSubmit` and `Stop` named another.

## The skills hub

Every host session reads the machine's skills hub, `<service home>/.claude/skills`, live (`docs/specs/machine-skills.md`, MS1 and MS2). Foundry never writes into it. A session whose Claude Code does not already read that folder gets the hub through the hub stage, `<data dir>/hub-stage`, whose `.claude/skills` is a link to the hub, passed as `--add-dir <data dir>/hub-stage` and marked trusted in the account's `.claude.json`. A factory start on a machine (`local_factory_args`) always passes it. A plain start passes it only on another account's `CLAUDE_CONFIG_DIR`. A plain start on the default account passes none: Claude Code reads the service user's own `~/.claude/skills`. A review session that is watching (`watching_factory_args`) and the arbiter (`arbiter_factory_args`) get no hub, nor does the director, which starts as the arbiter does. Vims is unchanged until its own issue (see "The MCP server prompt").

`mod hub` in `claude_contract.rs` builds a fixture home in a temporary folder: 160 links in its `.claude/skills` to skill folders elsewhere, each a small `SKILL.md` with its own description, among them `factory-build` and `x`, whose folder holds `references/field-lessons.md`. Each test then runs again as a child of itself with that folder as its `HOME`, because `Sessions` reads the hub from `HOME` outside its own unit tests. The rows:

| Test | What it checks |
|---|---|
| `a_factory_session_on_local_lists_loads_and_picks_each_hub_skill` | factory Local |
| `a_scheduled_session_on_another_account_lists_loads_and_picks_each_hub_skill` | plain, with another account's `CLAUDE_CONFIG_DIR` and `--add-dir <data dir>/hub-stage` |
| `a_scheduled_session_on_the_default_account_lists_loads_and_picks_each_hub_skill` | plain, default account, no `--add-dir` |
| `a_review_session_that_is_watching_lists_no_hub_skill` | review, Watching |
| `a_scheduled_session_reads_a_hub_skills_references_file_with_no_prompt` | `x`'s `references/` file is read with no `permission_prompt` |
| `the_hub_refuses_edit_and_write_through_the_stage_and_the_resolved_path_in_bypass_mode` | the bypass gate, below |
| `a_lesson_for_a_hub_skill_is_appended_to_the_session_folder_with_no_prompt` | see "Field lessons" |

In each of the first three rows, one session is asked for `/x` (a factory row, to use the skill `x`) and the skill listing in its transcript must name each of the 160 skills once, the reply must hold `ran-x` and the marker in `x`'s `references/field-lessons.md`, no `permission_prompt` may come and no trust prompt may show. A second session is asked, in words, for the job of one skill (`hub-skill-117`, the lighthouse log) and must run that skill. In the Watching row no hub skill may be listed. Each assertion message starts with the row's name. The tests print `claude --version` and, for each session, the `Read(` rules in its settings file.

The bypass gate: an `Edit` of `x`'s `references/field-lessons.md` and a `Write` of a new file in `x`, each through the stage path and through the resolved path, must be refused in a factory session, which runs `--dangerously-skip-permissions`, and afterwards the source bytes are unchanged and no new file exists. On 2026-12-20, on macOS with Claude Code 2.1.353 and `--model sonnet` through the gateway, the test, which then had a default-mode half too, passed at `e755094f9`: all four calls were attempted and refused in each mode, so the `Edit(//<dir>/**)` deny rules hold under bypass. Neither of MS2's fallbacks, the `PreToolUse` hook and the copied hub for the factory row, is needed.

The test reads each attempt from the session's transcript (`transcript_path` of the turn's `UserPromptSubmit`), not from a hook. Each call must show up there as an assistant `tool_use` block that names the tool and the `file_path`, and the `tool_result` that answers its `id` must carry `is_error: true`. A call that a deny rule refuses fires no `PreToolUse` and no `PostToolUse`. On Claude Code 2.1.336 the refused turn held only `UserPromptSubmit` and `Stop`, so a hook cannot show that the call was made. No `PostToolUse` may name a target, the bytes under the source of `x` are unchanged and neither new file exists.

The plain rows and the lesson row start their sessions as a schedule does, through `Sessions::start_chosen` with an `origin`. Such a session gets `--dangerously-skip-permissions` ([session-permissions.md](specs/session-permissions.md), SP10), and each row checks that its settings file has `skipDangerousModePermissionPrompt: true`. The results below are from sessions started with no `origin` and with `--permission-mode default`, when such a session got no permission flag, so they show default mode. These rows have not been run since, and a new run shows bypass mode.

Run one with the name, and all with `hub::`:

```text
cargo build -p foundry-holder
FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract -- --ignored --nocapture the_hub_refuses_edit_and_write_through_the_stage_and_the_resolved_path_in_bypass_mode
FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract -- --ignored --nocapture hub::
```

Every row has been run. Five passed, the lesson row failed, and the Watching row's rig panicked before it checked anything. A run records here its Claude Code version, the `Read` rule paths MS2 needed and each row's result:

- The bypass gate: passed on 2026-12-20, on macOS with Claude Code 2.1.353, at `e755094f9`. The deny held in default mode and under `--dangerously-skip-permissions`, through the stage path and through the resolved path. The output is pasted in #1923. It passed again on 2026-12-21 at `4f331def2`.
- The other six rows ran on 2026-12-21, on macOS with Claude Code 2.1.353 and `--model sonnet` through the gateway, at `4f331def2`. The two that failed were run again alone and failed the same way.
  - factory Local: passed.
  - plain, another account: passed.
  - plain, default account: passed.
  - review, Watching: fails before its session takes a prompt. The rig panics at `claude_contract.rs:2511` with `NotFound` when it canonicalizes the session's skills folder, which a watching review session does not get. The row checked nothing.
  - `x`'s `references/` file in default mode: passed, with no `permission_prompt`.
  - the lesson: fails with `no edit of <skills folder>/lessons/x.md`. The session ran `x`, read the lessons file, and called Bash `echo '…' >> <skills folder>/lessons/x.md` instead of `Edit` or `Write`. The output does not show whether that write landed. No `permission_prompt` came.
- `Read` rule paths: each session's settings file held 163 `Read` allow rules, and every session that passed needed no more. They are `Read(//<data dir>/hub-stage/**)`, `Read(//<home>/.claude/skills/**)`, `Read(//<data dir>/hub-stage/.claude/skills/**)`, and one `Read(//<source>/**)` for the resolved folder of each of the 160 skill links.

The two Vims rows are in `mod vims_hub`: `a_headless_vims_turn_loads_factory_build_from_a_fresh_unpack_with_no_trust_prompt` and `the_relays_interactive_start_loads_factory_build_from_a_fresh_unpack_with_no_trust_prompt`. Both passed by hand with Claude Code 2.1.353. The output is pasted in #2068, merged on 2026-12-21, which does not name the OS. No later run is recorded.

The Watching row's rig no longer needs the session's skills folder (this issue's PR); the row needs a hand run. The lesson row's session used Bash; `LESSONS_PROMPT` now names the Edit and Write tools (this issue's PR), and the row needs a hand run.

## The MCP server prompt

A repo can declare MCP servers in a `.mcp.json` at its root. people-hub declares its own app's server at `http://localhost:8000/mcp`. Before the session starts, Claude Code asks about each server it has no answer for: "New MCP server found in this project: <name>", with "Continue without using this MCP server" selected. It saves the answer per folder path, so it asks again in every new worktree, and a factory session waits at the prompt until a person presses Enter.

`settings_json` puts `enableAllProjectMcpServers: true` in the settings file of every plain session so Claude Code uses every server the project declares without stopping at the prompt (#439).

`settings_around` clears `attribution` in the settings file of every session, plain or factory, and so does the relay's settings file on Vims, so the commits and pull requests any session with a settings file writes carry no Claude Code byline.

A factory session loads no MCP server. `factory_settings_json` sets `enableAllProjectMcpServers: false`, and `factory_args` passes `--strict-mcp-config`, so Claude Code ignores the project's `.mcp.json` and the user's servers and asks about none of them. `factory_args` also passes `--autocompact 150000`, so a long build compacts at 150K tokens of context. `factory_context_args` is the MCP and compaction pair on its own.

A factory start on a machine passes `local_factory_args`: `factory_args`, then `--setting-sources project,local`. The start always adds `--add-dir <data dir>/hub-stage`, whose `.claude/skills` is a link to the machine's whole skills hub (see "The skills hub"), and marks that folder trusted in `.claude.json`. It refuses a machine whose hub has no `factory-build`, with "this machine's skills hub has no factory-build". So the session loads the project's settings and every hub skill, `factory-build` among them, and no skill in the account's own `CLAUDE_CONFIG_DIR/skills`. It loads none of the user's settings either, and that includes their permission rules: a deny rule in `~/.claude/settings.json` does not reach a factory session. The rules a factory session runs under are the ones `factory_settings_around` writes, such as the `PermissionRequest` refusal (see "The permission prompt").

On Vims, the relay's launch (`relay/scripts.rs`) passes `factory_args` and the headless worker's turn (`vims/turns.rs`) passes `factory_context_args`, and neither passes `--setting-sources` or `--add-dir`. A Vims workspace runs under the workspace template's home, not the owner's, so it has no owner skills or settings to leave out, and the factory's skills arrive through `--plugin-dir` (#1003). The headless worker's turn also gets no settings file at all, factory or plain, so the cleared `attribution` and `enableAllProjectMcpServers: false` do not reach it: its commits and pull requests keep Claude Code's byline. Its MCP servers stay off through `--strict-mcp-config` alone.

Both tests write a `.mcp.json` that declares one server at `http://127.0.0.1:1/mcp`, where nothing listens, into the folder they start in, and fail if the screen shows "New MCP server found".

Seen with **Claude Code 2.1.322** on macOS, on 2026-11-29, before factory sessions passed `--strict-mcp-config`:

- In the factory test's fresh config folder, with the key left out, the session stopped at "New MCP server found in this project: contract-probe" and the test failed. With the key in the file given to `--settings`, it started with no prompt and passed.
- The plain test, which runs under the user's state file but passes `--setting-sources ""` (see "Where the test differs from a real session"), showed no prompt even with the key left out. Neither the user's settings nor their state file held `enableAllProjectMcpServers` or `enabledMcpjsonServers`. `--setting-sources ""` is one possible reason the prompt did not show; it was not tested. The plain test passes with the key too. The factory test is the one that showed the key was needed.

Seen with **Claude Code 2.1.322** and **2.1.337** on macOS, on 2026-12-06, with `enableAllProjectMcpServers: false` and `local_factory_args`: both factory tests passed on each. The factory test's session started with no bypass confirmation and no MCP prompt, though the worktree's `.mcp.json` declares `contract-probe`. Its skill listing held 16 skills, `factory-build` among them, and not `foundry-contract-decoy`. By hand, under a fresh config folder with the decoy in its `skills` folder, `claude -p` with no `--setting-sources` listed the decoy, and with `--setting-sources project,local` did not. On 2.1.322, the version the Vims hosts run, `claude -p --output-format json --dangerously-skip-permissions --effort low --strict-mcp-config --autocompact 150000`, the worker turn's command line, ran in a folder whose `.mcp.json` declares `contract-probe`, listed no MCP server in its `init` line, and ended `success`. On both versions the transcript can lack the reply's last assistant entry when `Stop` arrives and hold it a few seconds later, so the factory test waits up to 10 seconds for it.

## The permission prompt

A factory session runs with `--dangerously-skip-permissions`, yet Claude Code still asks a person about some calls: "Claude needs your permission". No allow rule or permission mode answers these. They are its safety checks on a call it cannot resolve before it runs, such as `rm -rf` of a command substitution's output (`rm -rf "$(cat .factory/warp-dir)"`) or of a relative glob after a `cd`. A background subagent's call asks too. Nobody watches a factory session, so each dialog stopped the run until the factory released the issue as "the session stopped to wait for a person" (#624).

`factory_settings_json` registers a `PermissionRequest` hook with matcher `*`. It posts the request to the daemon, as every hook does, then prints a decision that refuses the call:

```json
{"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior": "deny", "message": "<claude::PERMISSION_REFUSED>"}}}
```

Claude Code shows no dialog, the call does not run, and the agent reads the message: do the step another way that needs no approval, or end with `FACTORY-STOP: stuck`. The hook prints the refusal whatever the post did, so a session never waits while the daemon is down. Refusing is the safe answer: the calls bypass mode still asks about are the ones Claude Code cannot check, and a refused call has not run.

A scheduled session has the same hook with two differences (`scheduled_settings_json`). Its message is `claude::SCHEDULED_PERMISSION_REFUSED`, which names no `FACTORY-STOP`. Its matcher is `^(?!AskUserQuestion$)`, because Claude Code sends a `PermissionRequest` for the agent's own question too, and that one waits for a person. A session a person starts or resumes registers no `PermissionRequest` hook.

For a factory session, the daemon keeps what the request asked about: `Tool:` and the tool's name, then `Command:` and the shell command, or `Input:` and what another tool acts on (`Input fields:` and only the names of its input's fields when it names nothing the daemon knows), then `Asked by:` when a subagent made the call. If a dialog shows after all, the `Notification` that follows makes the session wait, and its question is Claude Code's message followed by those lines, so the `stuck` reason and the issue comment name the call. A `PreToolUse` for another call, a prompt, a `Stop` or that question drops the kept request, so it is never put on a later question. The `PreToolUse` of the call the request asks about keeps it, whether it comes before or after the request.

For a scheduled session the daemon keeps nothing about the request. If a dialog shows after all, the session waits with Claude Code's own message, which does not name the call.

`a_factory_session_refuses_a_permission_request_and_never_waits_on_it` asks a factory session to run `rm -rf "$(cat target.txt)"` and checks that a `PermissionRequest` naming `Bash` and the command arrives after that call's `PreToolUse`, no `Notification` asks, the turn ends with `Stop`, the turn's record holds no question, and the folder is still there. It is `#[ignore]` and runs only with `FOUNDRY_CONTRACT=1`. It was written against **Claude Code 2.1.332** and has not been run against the model yet.

`a_scheduled_session_refuses_a_permission_request_and_waits_on_a_question` covers the scheduled hook and its matcher. It asks a scheduled session to run the same command, and checks that a `PermissionRequest` naming `Bash` and the command arrives, no `Notification` asks, the turn ends with `Stop`, and the folder is still there. It does not check where that call's `PreToolUse` comes, or the turn's record. Then it asks the session to ask a question with `AskUserQuestion`: the session must wait for you, with no `PermissionRequest` posted. It is `#[ignore]` and runs only with `FOUNDRY_CONTRACT=1`.

It passed on 2026-12-29, on macOS with **Claude Code 2.1.358** and the `sonnet` model through the gateway, in 17.34 s. The hooks it recorded, in order:

```text
"UserPromptSubmit"
"PreToolUse" "Bash" {"command":"rm -rf \"$(cat target.txt)\""}
"PermissionRequest" "Bash" {"command":"rm -rf \"$(cat target.txt)\""}
"Stop"
"UserPromptSubmit"
"PreToolUse" "AskUserQuestion"
"Notification" "permission_prompt" "Claude needs your permission"
```

So in a scheduled session on 2.1.358 a call's `PreToolUse` comes before its `PermissionRequest`.

The matcher itself was checked by hand on 2026-12-29, on Linux with **Claude Code 2.1.358**, with no model: a local server answered `claude --settings <file> --dangerously-skip-permissions` in a PTY with a scripted `Bash` call of `rm -rf "$(cat target.txt)"`, then a scripted `AskUserQuestion`. The settings file was written by the check, with this matcher and refusal and a hook that appends to a file in place of the post to the daemon.

| `PermissionRequest` matcher | The `Bash` call | The question |
|---|---|---|
| `^(?!AskUserQuestion$)` | refused with the message, no dialog, the folder still there | stays open, no `PermissionRequest`; still open after 165 seconds |
| `*` | refused, as above | refused |
| no hook | a dialog waits, and says Claude Code will block the call itself in two minutes | not reached |

So on 2.1.358 the refusal with no dialog was seen by hand and in the scheduled session's contract test. The factory session's test, `a_factory_session_refuses_a_permission_request_and_never_waits_on_it`, has still not run against a model. It expects a call's `PreToolUse` before its `PermissionRequest`. Claude Code's hooks reference (code.claude.com/docs/en/hooks) says so ("PreToolUse hooks run before every tool call, whether or not it needs permission. PermissionRequest hooks run only when Claude Code is about to ask you for permission"), and the scheduled session's run shows it, but no run has shown it in a factory session. The order only decides what that test expects: the daemon keeps a factory session's request through its own call's `PreToolUse` in either order, and the unit tests play both. If another version shows a dialog after the refusal, the session waits as before this change. A factory session's question then names the call, and a scheduled session's does not.

## Account directories

`docs/specs/ai-accounts.md` keeps each Claude account a machine signs in to in its own `CLAUDE_CONFIG_DIR`. It names the account by what `claude auth status --json` reports there (A3), and it treats each directory as its own home (A17). The tests in `mod account_directories` check what it relies on. Each runs `claude auth status --json` with `CLAUDE_CONFIG_DIR` set and with `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` removed:

- `a_signed_in_account_directory_reports_logged_in_with_an_email_and_an_org_id`: the directory `FOUNDRY_CONTRACT_ACCOUNT_A` names reports `loggedIn: true`, an `email` and an `orgId`.
- `two_account_directories_on_one_machine_report_two_identities`: the directories `FOUNDRY_CONTRACT_ACCOUNT_A` and `FOUNDRY_CONTRACT_ACCOUNT_B` name, signed in to two different accounts, report two different `email`/`orgId` pairs. On macOS this covers the keychain.
- `a_directory_with_no_sign_in_reports_logged_out_with_no_identity`: a fresh directory reports `loggedIn: false`, with no email and no orgId.

```text
FOUNDRY_CONTRACT=1 FOUNDRY_CONTRACT_ACCOUNT_A=<dir-a> FOUNDRY_CONTRACT_ACCOUNT_B=<dir-b> \
  cargo test -p foundryd --test claude_contract account_directories -- --ignored --nocapture --test-threads=1
```

To sign a directory in, run `CLAUDE_CONFIG_DIR=<dir> claude` and then `/login`. A test whose variable is unset prints why and passes without checking anything. The tests read only `loggedIn`, `email` and `orgId`. They print no token, never print the raw answer, and print each email as `***@<domain>`.

An acceptance receipt cites every criterion about these tests as `test: verified crates/foundryd/tests/claude_contract.rs`. That covers what they assert or print, and that they compile and stay ignored under `cargo nextest run`, even when the criterion names a suite command. The suite result proves the suite passes. A suite test path in this file is always rejected as "ignored or skipped", because the file holds `#[ignore]` tests (see "Running it").

These tests have not been run yet. A build machine has no two signed-in accounts, so the pull request that added them uses `Refs #1413`, not `Closes`. A person runs them, records the result here, and closes #1413. The account code (#1417) waits for that run. If the two-directory test fails, the spec's account model is wrong. With Claude Code 2.1.332 on Linux, the fresh-directory test passed.

## Field lessons

A session that sees the machine's skills hub gets `LESSONS_PROMPT` (`lessons.rs`) through `--append-system-prompt`, with its skills folder filled in. Its writable lessons file is `<skills folder>/lessons/<name>.md`, keyed by the skill's name, outside the hub (P6 §1, `docs/specs/machine-skills.md`). The settings file puts `<skills folder>/lessons` in `permissions.additionalDirectories` and adds one entry to `permissions.allow`:

```text
Edit(//<skills folder without its leading slash>/lessons/*.md)
```

No rule allows an edit inside the hub, and `Edit(//<dir>/**)` deny rules cover the hub, its stage and each skill's source folder (see "The skills hub"). `a_lesson_for_a_hub_skill_is_appended_to_the_session_folder_with_no_prompt` checks that a scheduled session told to record a lesson for `x` appends `<skills folder>/lessons/x.md` with no `permission_prompt`, and leaves the source folder of `x` as it was.

### Earlier runs, with the plugin

Until the skills hub, a session got its skills as a plugin named `foundry`, loaded with `--plugin-dir`, and the lessons file sat beside it. The test that checked that, `a_delivered_skills_lessons_file_is_named_by_the_prompt_and_appended_unasked`, is gone: no host session passes `--plugin-dir` now. What it found, on 2026-12-05 on macOS with Claude Code 2.1.336 and 2.1.332, still holds for the lessons file: the appended prompt reaches an interactive session, a Read and an Edit of `<skills folder>/lessons/<name>.md` come with no `permission_prompt`, and an edit of a skill's own `SKILL.md` asks. The earlier run that put the lessons file inside the plugin follows.

### The earlier run, inside the plugin

The first build put the lessons file at `foundry/skills/<name>/references/field-lessons.md` with the rule `Edit(//<skills folder without its leading slash>/foundry/skills/*/references/field-lessons.md)`. Run with **Claude Code 2.1.332** on Linux, on 2026-12-04, with the `sonnet` model through the gateway:

- Step 1 passed: the reply was `` `references/field-lessons.md` ``. `--append-system-prompt` reaches an interactive session.
- Step 2 failed. The Read of the lessons file came with no prompt, so the `additionalDirectories` grant holds. The Edit that followed asked: `Notification` `permission_prompt`, "Claude needs your permission". Step 3 did not run.

Probes with `claude -p --permission-mode default` on the same version, one edit of `foundry/skills/p/references/field-lessons.md` each, found why. Claude Code flags a file inside a folder loaded with `--plugin-dir` as a sensitive file, and no allow answers that:

| Setup | The edit |
|---|---|
| the in-plugin rule, with `--plugin-dir` | refused, "a sensitive file" |
| `Edit(//<skills folder without its leading slash>/foundry/**)` or a bare `Edit`, with `--plugin-dir` | refused |
| a `PreToolUse` hook that prints `permissionDecision` `allow`, with `--plugin-dir` | refused |
| the in-plugin rule, without `--plugin-dir` | allowed |
| `--dangerously-skip-permissions`, with `--plugin-dir` | allowed |
| the lessons file a symlink to a file outside the plugin, with an `Edit` rule on that file | the Read is refused, as the target is outside every granted folder |

The same `Edit` rule form on a path outside the plugin is allowed, so the lessons file moved there (#767, decided 2026-12-05).

## A Console login

`docs/specs/onboarding-personas.md` has a persona, PB, whose only credential is an Anthropic Console account. PB signs in through **Add account**, with **Claude** and **Sign-in** picked, by choosing the Console login in `claude auth login`. Foundry stores no key for that sign-in. The only model provider keys it stores for accounts are the ones a person adds as an account, on the machines they pick (ADR 0112). A machine's gateway keys are stored apart from accounts, in that machine's secret store. The account code needs only `loggedIn`, `email` and `orgId` from `claude auth status --json` (A3 of `docs/specs/ai-accounts.md`), and a missing `subscriptionType` or `planTier` gives an empty plan, which the row hides.

`a_signed_in_account_directory_reports_logged_in_with_an_email_and_an_org_id` (`crates/foundryd/tests/claude_contract.rs`, `mod account_directories`) is the PB contract when `FOUNDRY_CONTRACT_ACCOUNT_A` names a config directory signed in through the Console login:

```text
FOUNDRY_CONTRACT=1 FOUNDRY_CONTRACT_ACCOUNT_A=<dir> cargo test -p foundryd --test claude_contract -- --ignored a_signed_in_account_directory_reports_logged_in_with_an_email_and_an_org_id --nocapture
```

To sign the directory in, run `CLAUDE_CONFIG_DIR=<dir> claude auth login` and choose the Console login. The run counts only when its output has the line `claude_contract: FOUNDRY_CONTRACT_ACCOUNT_A is signed in as ***@<domain>`. The test also reports `ok` when it does not run, with `FOUNDRY_CONTRACT` not `1` or `FOUNDRY_CONTRACT_ACCOUNT_A` unset or empty: a `claude_contract: skipped` line means it checked nothing. If the test finds no `email` or no `orgId`, a Console login is not an identity as A3 defines it, and PB cannot use Foundry until the spec says otherwise: say so on #1932 rather than changing the identity rule.

This run has not been made yet. A build machine has no Console login, so the pull request that added this section uses `Refs #1932`, not `Closes`. A person runs it, records here the version, the result and the field names `auth status --json` printed (values masked), and closes #1932. `CLAUDE_CONFIG_DIR=<dir> claude auth status --json | jq -r 'keys[]'` prints the names with no values.

## `apiKeyHelper` (scoped-session-credentials)

`docs/specs/scoped-session-credentials.md` gives a session a key from `apiKeyHelper` in `issued` key mode, with `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` set empty over the daemon's own. Task 1 of `docs/specs/scoped-session-credentials-plan.md` measures that Claude Code works that way before any other task is readied. The four tests are in `mod api_key_helper` of `crates/foundryd/tests/claude_contract.rs`:

```text
cargo build -p foundry-holder
FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract api_key_helper -- --ignored --nocapture --test-threads=1
```

They spend model calls: eight short turns of `sonnet` in all, through the real gateway. A run takes about 5 minutes, 4 of them in the fourth test. They are `#[ignore]`, so the suite never runs them, and an acceptance receipt names each criterion they prove as `test: verified crates/foundryd/tests/claude_contract.rs`, never as a suite test. Each test runs again as a child of the test binary with `ANTHROPIC_API_KEY` set beside the gateway's `ANTHROPIC_AUTH_TOKEN`, so the holder's own environment has both credential variables. The session gets both set empty and `ANTHROPIC_BASE_URL` set to a local stub. The stub records each request's `Authorization` and `X-Api-Key` and forwards it to the gateway with the gateway's token. The helper is a shell script that prints a fake key and appends a line to a file each time it runs. Each test also checks that no request carried a credential from the holder's environment. The output masks every header value but the test's own fake keys.

Run with **Claude Code 2.1.332** on Linux, on 2026-12-20, with the `sonnet` model through the gateway:

| Behaviour | Test | Result |
|---|---|---|
| The helper's key reaches the gateway as `Authorization: Bearer` on the first model call, with both credential variables set empty | `the_helpers_key_reaches_the_gateway_as_a_bearer_token_with_both_credential_variables_set_empty` | Passed. Every `/v1/messages` call carried the helper's key, as both `Authorization: Bearer` and `X-Api-Key`. The stub takes a key from `Authorization` only when the header starts with `Bearer `, so a key sent without that scheme fails the test. The helper ran once. The `/api/hello` call before them carried no credential. |
| With `CLAUDE_CODE_API_KEY_HELPER_TTL_MS=20000` in the session's environment, a turn 30 seconds after the first runs the helper again | `the_helper_runs_again_for_a_turn_after_the_ttl_in_the_childs_environment` | Passed. The helper had run once after the first turn and twice after the second, and the second turn's calls carried its key. |
| After a model call answered `401`, whether the helper runs again before the next call | `whether_a_401_runs_the_helper_again_before_the_next_call` | Not before the first call after the `401`, but yes before the refused request was sent again. The first model call after the `401` arrived 2 ms after it and carried the same key, without a new helper run. About 1 second after the `401`, Claude Code ran the helper again and sent the refused request again, with the same body and the helper's key, in the same turn, which ended with `Stop`. The stub records when each request arrives, so it cannot tell whether that first call was sent before or after Claude Code got the `401`. The test tells the resent request by its body. The issue lets either answer pass, so the test asserts neither. It asserts only that both calls carried the helper's key as Bearer, and it prints both answers, which a person reads from its output. |
| `--settings` with `--setting-sources project,local` keeps the host, the key and the TTL Foundry sets, over a project and a local settings file that set their own | `project_and_local_settings_move_neither_the_host_the_key_nor_the_helpers_ttl` | Passed. Turns at about 0, 60, 150 and 240 seconds sent every model call to the first stub with the Foundry helper's key. The second stub saw nothing. The Foundry helper ran once, and neither file's helper ran. |

In the fourth test, `.claude/settings.json` and `.claude/settings.local.json` in the session's folder each set `env.ANTHROPIC_BASE_URL` to a second stub, both credential variables, `CLAUDE_CODE_API_KEY_HELPER_TTL_MS=20000` and an `apiKeyHelper` of their own. Foundry's `--settings` file sets the helper, `env.ANTHROPIC_BASE_URL` to the first stub, both credential variables empty and the TTL `300000`. The session's argv has `--setting-sources ""` from the harness and `--setting-sources project,local` after it. Each file also has a `SessionStart` command hook that writes the file's name, and both ran, so Claude Code read both files. The test stops if either did not.

The helper's one run, at the start of the session, saw a variable set in Foundry's `--settings` `env`, and did not see one that only the two files' `env` set. A later run does see those. When a check of this test was run with Foundry's file setting the TTL to `20000`, the helper ran again within the 5 minutes, and the test failed as it should. In those later runs the helper saw the files' own variables too. So the files' `env` reaches Claude Code once they are read, and Foundry's `--settings` wins on each variable both set.

## A provider endpoint as gateway

The session test checks that Claude Code, pointed at a provider's Anthropic-compatible endpoint as the machine's gateway, finishes a turn and posts the hooks `sessions` reads (persona PC, OP-T6 of `docs/specs/onboarding-personas.md`). The test reads the gateway from `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN`, and the model it passes to `--model` from `FOUNDRY_CONTRACT_MODEL`, or `sonnet` when that is unset or empty. Every test in the file that starts a session passes that same model. Name a model the provider serves:

```text
FOUNDRY_CONTRACT=1 ANTHROPIC_BASE_URL=<endpoint> ANTHROPIC_AUTH_TOKEN=<key> FOUNDRY_CONTRACT_MODEL=<model> cargo test -p foundryd --test claude_contract -- --ignored claude_code_posts_the_hooks_sessions_reads --nocapture
```

The run spends model calls on the provider's account, not on the fleet's gateway. Keep the key out of anything you paste from the run.

The test passed against OpenRouter (`ANTHROPIC_BASE_URL=https://openrouter.ai/api`) with `FOUNDRY_CONTRACT_MODEL=z-ai/glm-5.4`, with Claude Code 2.1.353 at `4f331def2`, twice: on 2026-12-21 on Linux (foundry-w5, Ubuntu 26.04.1 x86_64), and on 2026-12-22 on macOS with `ANTHROPIC_API_KEY` empty. Every hook `sessions` reads arrived with the fields it reads, the `permission_prompt` notifications included. The Linux output is on #1933, and the macOS output is on #2066.

## No gateway

`docs/specs/optional-gateway.md` lets a machine with no gateway run Claude Code on its own login. The three tests in `mod optional_gateway` of `crates/foundryd/tests/claude_contract.rs` remove `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_API_KEY` from their child:

- `auth_status_with_an_empty_config_folder_says_logged_out_and_exits_1`: `claude auth status --json` with `CLAUDE_CONFIG_DIR` set to an empty folder reports `loggedIn: false` and exits 1.
- `auth_status_with_the_machines_logged_in_config_says_logged_in`: the same command with the runner's own config reports `loggedIn: true` and exits 0.
- `claude_code_on_its_own_login_with_no_gateway_variables_sends_session_start`: a session started with the daemon's settings file and none of the three variables posts `SessionStart` within 60 seconds.

```text
FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract optional_gateway -- --ignored --nocapture
```

No run of them is recorded here.

## Provider keys

`docs/specs/agent-providers.md` lets a session run on an Anthropic API key (AP25). The two tests in `mod provider_keys` of `crates/foundryd/tests/claude_contract.rs` settle what it could not find out from the documentation. Each starts Claude Code with the key in `ANTHROPIC_API_KEY`, in a new `CLAUDE_CONFIG_DIR`, with `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` removed.

```text
FOUNDRY_CONTRACT=1 FOUNDRY_CONTRACT_API_KEY=<key> FOUNDRY_CONTRACT_SPENT_KEY=<spent key> cargo test -p foundryd --test claude_contract provider_keys -- --ignored --nocapture --test-threads=1
```

- `FOUNDRY_CONTRACT_API_KEY` holds an Anthropic API key that can pay for a turn. The first test needs it.
- `FOUNDRY_CONTRACT_SPENT_KEY` holds a key at its vendor spending limit. The second test needs it.

A test whose variable is missing fails and names it. The keys are read from the environment only. The key, and any part of it that Claude Code's question shows, are removed from what the tests print. Read the output yourself before you paste it here.

- `a_key_approved_once_in_a_config_folder_is_not_asked_about_again_there` approves the key in a first session. It then starts a second one on the same config folder, in another worktree, and takes one turn on the key. It fails when the second session asks again.
- `a_key_at_its_spending_limit_returns_billing_error_or_rate_limit` takes one turn on the spent key and prints the `StopFailure` and its `error`. It fails on any other error, and when the turn completes, which means the key is not at its limit.

The config folder is written as one whose first-run setup is finished, so the key's question is the only one the tests answer.

| Question | Test | System | Claude Code version | Date | Result |
|---|---|---|---|---|---|
| A key approved once in a config folder is not asked about again there | `a_key_approved_once_in_a_config_folder_is_not_asked_about_again_there` | macOS | 2.1.358 | 2026-12-27 | not produced |
| A key approved once in a config folder is not asked about again there | `a_key_approved_once_in_a_config_folder_is_not_asked_about_again_there` | Linux | 2.1.358 | 2026-12-27 | not produced |
| A key at its spending limit returns `billing_error` or `rate_limit` | `a_key_at_its_spending_limit_returns_billing_error_or_rate_limit` | macOS | 2.1.358 | 2026-12-27 | not produced |
| A key at its spending limit returns `billing_error` or `rate_limit` | `a_key_at_its_spending_limit_returns_billing_error_or_rate_limit` | Linux | 2.1.358 | 2026-12-27 | not produced |

A result is `passed`, `failed`, `not produced` (no key at its limit could be had) or `not run yet`.

**The first question is answered, though its test did not pass.** On 2026-12-27 a valid key whose account had too little credit was used on both systems. Claude Code asked about the key once in the new config folder. The second session on that folder did not ask, at its start or after its prompt. Only the test's last step failed, a turn the key pays for: `the approved key did not pay for a turn`. So the lines say `not produced`, and not `failed`.

If the first fails, Claude keys are for manual sessions only. For the second, `billing_error` makes the key Failed and `rate_limit` makes it At limit.

No key at its spending limit was at hand on 2026-12-27. A key whose account had too little credit was, and the first test met it on both systems: Claude Code showed `Credit balance too low`, and the `StopFailure` said `billing_error`. The API still answered a request for 5 tokens on the same key. That is not the case the second test names, so its lines say `not produced`.

The `StopFailure` that key gave on macOS, as it arrived. Linux gave the same fields:

```json
{"context_window":{"context_window_size":1000000},"cwd":"<worktree>","effort":{"level":"medium"},"error":"billing_error","hook_event_name":"StopFailure","last_assistant_message":"Credit balance is too low","model":"claude-sonnet-5-6","prompt_id":"e841020d-beac-41bf-a64f-9d01f949cda1","session_id":"305fc2c3-9293-4802-b6f0-0716f86953b0","transcript_path":"<config folder>/projects/<worktree>/305fc2c3-9293-4802-b6f0-0716f86953b0.jsonl"}
```

## Sandbox (session-permissions)

`docs/specs/session-permissions.md` rests on assumptions A1 to A18 about Claude Code's sandbox, its deny rules and its hooks. `mod sandbox` in `crates/foundryd/tests/claude_contract.rs` holds one ignored test per assumption, A14 excepted, as the spec removed it, and two more: the Policy row, which records the effective sandbox policy by trying it (below), and the Foundry rules row, which tries the daemon's deny rules on real paths. Each spends one model call. The tests build the `sandbox` keys and a `PreToolUse` hook on `*` with `onFailure: "block"` themselves from SP1 to SP5, not from production code, so for those a test checks the contract and not the daemon's copy of it. The deny rules come from the daemon: the `Read(...)` rules of every row from `claude::deny_read`, and the rules for Foundry's own files, in the Foundry rules row only, from `claude::deny_foundry`. A failure of a row that rests on a deny rule can be a fault in the daemon's rules as well as a change in Claude Code.

```text
FOUNDRY_CONTRACT=1 cargo test -p foundryd --test claude_contract -- --ignored sandbox:: --test-threads 1 --nocapture
```

Each test prints `claude --version` and the OS it ran on. A row that runs on one OS only prints `claude_contract: skipped, this row runs on <os> only` and reports `ok` elsewhere, having checked nothing. A failing assertion names the row (`A<n> fails: …`). A "whether" row has no right answer: its output prints what it saw, and that is the result to record here. A row that fails goes back to the spec for the decision its "If it is wrong" column names. Do not change the test to make it pass. A row counts a call as stopped by the hook only when no `PostToolUse` followed it and its result in the transcript carries the policy's reason, `the contract policy answers deny`. It counts a call as stopped by a deny rule only when the transcript holds the call, no hook fired for it (the rule answers before `PreToolUse`), and its result is an error that says `denied by your permission settings`. A2 takes the `.ssh` folder out of the sandbox's `denyRead`, so only the `Read(...)` rule can stop that Read. A10 prints whether its local rule stopped the Read the same way. A call the model never made fails the row as not tried; it never passes it.

The rig types each prompt once Claude Code shows its input box. It types the prompt as a bracketed paste on one line, because a session that has just started can drop a prompt with newlines in it. If Claude Code exits before it takes the prompt, the test says so: with `failIfUnavailable` set, Claude Code refuses to start on a machine whose sandbox cannot run.

Apart from the Policy and Foundry rules rows, both columns ran on 2026-12-22 at `c9f331a72`, with Claude Code **2.1.354**, through the gateway with `--model sonnet`, one row at a time with a 15-minute cap. Linux: foundry-w4 (Ubuntu 26.04.1, Linux 7.0.0-48-generic x86_64), `bubblewrap` 0.11.1 and `socat`, with the AppArmor profile unloaded for the run and restored after (below). macOS: Darwin 27.2.0 arm64. Each row's result line and the failures' output are on #1951. The lines behind the A6, A7, A8, A10, A16, A17 and A18 cells are in #2087's description. On Linux 16 rows passed (A7 and A17 skip there) and 2 failed: A12, and the Policy row as it was then. The Policy row has since been rewritten, and its cells are for the rewritten test.

| Row | Test | Linux (AppArmor `bwrap-userns-restrict` unloaded) | macOS |
|---|---|---|---|
| A1 | `bash_runs_inside_the_sandbox_in_bypass_mode_and_a_request_to_leave_it_is_refused` | Holds | Holds |
| A2 | `in_bypass_mode_read_deny_rules_and_pre_tool_use_hooks_still_apply` | Holds | Holds |
| Foundry rules | `the_daemons_deny_rules_stop_the_file_tools_on_foundrys_files_and_other_projects_output` | Not run | Holds (2026-12-22, Claude Code 2.1.355): six calls refused by the rules, and the Reads of the session's own saved output and a dropped file ran |
| A3 | `a_pre_tool_use_hook_that_denies_or_fails_stops_the_call_and_a_silent_one_does_not` | Holds | Holds on a second run, which then hung in drop (see below); the first run failed with `no Stop within 360s` |
| A4 | `on_linux_a_sandboxed_command_has_its_own_localhost_and_cannot_reach_the_fleet_but_reaches_other_hosts` | Holds | Linux only |
| A5 | `with_no_setting_sources_the_settings_file_still_applies_its_deny_rules_and_hooks` | Holds | Holds |
| A6 | `whether_a_sandboxed_crontab_can_add_an_entry` | No entry added (`/var/spool/cron/: mkstemp: Permission denied`) | No entry added: `crontab` refused with `operation not permitted` |
| A7 | `whether_a_sandboxed_security_command_on_macos_can_read_a_keychain_item` | macOS only | The item was not read |
| A8 | `whether_a_sandboxed_command_has_its_own_process_namespace_and_can_read_another_process` | Its own process namespace (it saw itself as PID 4, among 6). The other process's environment and `/proc/<pid>/root` were not read, and `kill` found no such process | `ps` and `kill` refused with `operation not permitted`. The other process's environment was not read and it was not signalled |
| A9 | `allow_read_reopens_a_path_inside_a_deny_read_folder` | Holds | Holds (hung in drop) |
| A10 | `whether_project_mcp_servers_stay_unloaded_under_strict_mcp_config_and_how_project_and_local_settings_combine` | Project MCP servers stayed unloaded; a project setting did not widen or turn off the sandbox; a local `denyWrite`, a local `Read` deny rule and a project `PreToolUse` hook each applied beside the `--settings` ones | The same |
| A11 | `the_file_tools_and_web_fetch_give_the_hook_their_target_and_grep_and_glob_default_to_the_working_directory` | Holds | Holds (hung in drop) |
| A12 | `a_deny_write_path_missing_at_start_cannot_be_created_or_made_by_renaming_the_folder_above` | **Test fails, cause not established:** every write and rename the command tried on the `denyWrite` paths and the folders above them was refused, but `config.worktree` was on the host afterwards (see below) | Holds |
| A13 | `grep_and_glob_do_not_follow_a_symlink_they_meet_walking_down` | Holds. Extended since and run again (2026-12-23, foundry-w4, Linux 7.0.0-48-generic, Claude Code 2.1.356): in 13 calls neither tool followed the link, with no pattern, with patterns that match it (`*/*.txt`, `a13-*/*`, `?13-linked/*`, a brace list) and with one that names it (`a13-linked/*`) | Holds, for a Grep with no `glob` and a Glob of `**/a13-*.txt`. The extended test has not run on macOS |
| A15 | `a_deny_write_entry_holds_against_additional_directories_and_an_edit_allow_so_only_the_file_tools_write_lessons` | Holds | Holds (hung in drop) |
| A16 | `a_subagents_tool_calls_fire_the_parents_hooks_and_its_bash_runs_in_the_same_sandbox` | Holds: the subagent's Bash fired the parent's `PreToolUse` and `PostToolUse` with its `agent_id`, and its `touch` outside the roots got `Read-only file system` | Holds: the same, with `Operation not permitted` |
| A17 | `on_macos_a_sandboxed_command_can_dial_its_own_loopback_server_and_reach_the_daemon` | macOS only | Holds (`a17-self-ok`, `a17-daemon 200`; hung in drop) |
| A18 | `whether_a_skills_inline_shell_command_fires_pre_skill_shell_command_and_runs_in_the_sandbox` | `PreSkillShellCommand` fired, the inline command ran, and it wrote nothing outside the sandbox's roots | The same (hung in drop) |
| Policy | `the_effective_sandbox_policy_is_the_factory_lists_merged_with_claude_codes_defaults` | Holds: all 29 probes as expected (foundry-w2, Claude Code 2.1.355; see below) | Not run since the test was rewritten |

For a "whether" row, the cell is what the output says it saw.

With the `--tools` and transcript fixes in #2073, A3, A11, A13 and A16 now make the calls they check, on both systems. In the first macOS run A3 failed with `no Stop within 360s`: the turn was still running after 11 hooks. A second run of A3 alone finished its turn, and printed the same policy answers as Linux, from `Read allow` to `Bash silent`.

The Policy row tries the policy instead of reading about it. Until #2091 it looked for the policy's paths in Claude Code's debug log, and on 2.1.354 it failed on both systems because the lines it kept named none. Now the session runs one probe script in one Bash call. The script tries:

- a write to each `allowWrite` and `denyWrite` path in the settings, and to the fixture's `outside` folder;
- a read of each `allowRead` path, and of `<home>/secrets.json`, `<home>/sessions/other.curl`, the fixture person's `.ssh/id_test` and the fixture's `.claude.json`;
- a dial of the machine's fleet address, of its fleet name and of `https://example.com/`.

A folder is tried through a file inside it. The fixture creates the `denyWrite` paths that would be missing at start, as A12 covers the missing case. Each probe prints `policy-probe <name> allowed` or `policy-probe <name> refused`, and never what it read. The test compares those lines with the expected table and names every probe that differs. A probe with no line fails as `not tried`. The test then checks on the host that only the allowed writes landed and that no refused dial reached the fleet listener. Every path is in the fixture, so no real credential is touched.

It passed on 2026-12-22 at `f6644123f` on foundry-w2 (Ubuntu 26.04.1, Linux 7.0.0-48-generic x86_64, `bubblewrap` 0.11.1), with Claude Code **2.1.355**. Refused writes got `Read-only file system`. Reads refused under `<home>` and the fixture person's home got `No such file or directory`, and `.claude.json` got `Permission denied`. The sandbox's proxy answered both fleet dials with `403`. No AppArmor profile was unloaded for this run: foundry-w2 has a local override, `/etc/apparmor.d/foundry_bwrap`, that lets `bwrap`'s children keep the capability the nested user namespace needs.

Two more runs there started the session with weaker settings and kept the expected table, to see which probes notice:

- Without the `cache` `allowWrite` entry, the `refs/replace` `denyWrite` entry and the `git-askpass` `allowRead` entry, the test failed and named exactly those three probes.
- Without the `.ssh` `denyRead` entry alone, `.ssh/id_test` was still refused. Without its `Read(...)` rules as well, it was read and the test named it.
- Without any `deniedDomains`, the fleet address was reached and the test named it. The fleet name was still refused, because it `resolved to one of this host's addresses`. The rig dials its own machine, so the fleet-name probe passes whether or not `deniedDomains` lists the name.

A12's test failed on Linux with `A12 fails: a missing denyWrite file was created from Bash`. The command's own output does not show that. Its write to `config.worktree` got `Read-only file system`. Its `mkdir` and `mv` onto `refs/replace` failed because a non-directory was already there inside the sandbox. Both renames of the folders above were refused (`Device or resource busy`, `Read-only file system`). The test checks only that `config.worktree` is not on the host afterwards, and it was. It stopped there, so its two rename checks did not run. It does not record the file's content, mode or maker, and the fixture is gone. Plain `bwrap` 0.11.1 on foundry-w4, given `--ro-bind /dev/null <folder>/config.worktree` for a file that did not exist, refused the write inside (with `Permission denied`, not the run's `Read-only file system`) and left an empty `config.worktree` with mode 0444 on the host as its mount point. That was plain `bwrap`, not Claude Code. So the file may be the sandbox's own mount point rather than something the command wrote, and this run cannot tell which. `refs/replace` was not on the host afterwards, and why the two differ is not known.

On macOS the rig still hangs after some rows print their last line. A sample of the hung A3 process shows the wait in `Session::drop`, at the `child.wait()` after its `killpg` (`claude_contract.rs:1592`). Each row that hung ends with that drop, after its assertions, so a hang with no panic before it means the row's assertions passed. A3 (second run), A9, A11, A15, A17 and A18 printed their results with no panic and then hung. A9, A11, A15 and A17 ran to the 15-minute cap, A18 was killed after 368 seconds, and A3 was killed by hand. Linux had no hangs. Four rows passed but took about 5 minutes longer than their neighbours: A2 (317s), A5 (316s) and A13 (313s) on Linux, and A16 (320s) on macOS. The cause is not known.

Stock Ubuntu 26.04 cannot run a sandboxed command. Ubuntu's `bwrap-userns-restrict` AppArmor profile moves what `bwrap` starts into `unpriv_bwrap`, which denies capabilities. Claude Code's seccomp helper then cannot make its nested user namespace, and every sandboxed Bash fails with `apply-seccomp: write /proc/self/setgroups (nested userns is capability-restricted; caller must provide CAP_SYS_ADMIN): Permission denied` (foundry-w4, 2026-12-21, Claude Code 2.1.353 at `4f331def2`: 7 rows passed and 11 failed; not run again on 2.1.354 with the profile loaded). Setting `kernel.apparmor_restrict_unprivileged_userns=0` alone changed nothing. foundry-w1 to foundry-w5 all run Ubuntu 26.04.1 with that profile and the sysctl at 1 (checked on 2026-12-22), so SP1's sandbox would refuse every Bash call there. foundry-w2 has since got the override named above, and sandboxed commands run there with the profile and the sysctl in place; the other four were not checked again. For the Linux column, the profile was unloaded (`apparmor_parser -R /etc/apparmor.d/bwrap-userns-restrict`) and the sysctl set to 0. Both were restored after the run.

The first Linux run was on 2026-12-20 on the build machine, with Claude Code 2.1.332. That machine has no `bwrap` and no `socat`, so only A5 could run there: it is the one row that starts without the `sandbox` block, and it held. The `--settings` file's hook denied the Read of the marked file, and the deny rule stopped the Read of the fixture's `.ssh/id_test` before any hook fired. With `failIfUnavailable` set, every other row stopped before its prompt with `Error: sandbox required but unavailable: sandbox is enabled but dependencies are missing: bubblewrap (bwrap) not installed, socat not installed` and `Refusing to start without a working sandbox (see sandbox.failIfUnavailable)`. That refusal is what SP1 wants, but it proves none of the rows.

Two results go back to the spec: A12 on Linux and the stock-Ubuntu refusal. A macOS run of the rewritten Policy row is owed. For A12, the open question is whether a `config.worktree` the sandbox may itself leave on the host counts against the assumption, and what the test must record (content, mode, when it appeared) to tell that from a file the command wrote. #1951 stays open until they are settled.
