# Antigravity contract

[agent-providers.md](specs/agent-providers.md) lists what an agent must supply before Foundry can run it. For Antigravity CLI (`agy`) four of those things were `missing` in its documentation. This page records what `agy` did when it was run, for manual sessions on a Google account.

**Verdict for manual sessions: `write the spec`.** The waiting signal, the end of a turn and hooks for one session all work on macOS and Linux. One question is still open, and it does not block: whether two different Google accounts can stay signed in at once.

## Results

All runs were on 2026-12-27 with `agy` 1.6.4, on macOS 27.2.1 (arm64) and Ubuntu 26.04.1 (x86_64), on one Google account. Each result is from one or two runs. `yes`, `no` or `not produced`; "not run" means that the check was made on the other system only.

| # | Question | macOS | Linux | What showed it |
|---|---|---|---|---|
| 1 | Does a hook fire when a session stops at an approval prompt? | no | no | `permissions.ask` set to `command(*)`. `PreToolUse` fires before the prompt and `PostToolUse` after the answer, as they do for a tool that does not ask |
| 2 | Does another supported signal mark that wait? | yes | yes | A `statusLine` command in `--settings`. Its input has `tool_confirmation_pending: true` while the prompt shows, and leaves the field out at every other time |
| 3 | Is a question to the person marked? | yes | yes | `PreToolUse` with the tool `ask_question`, then `PostToolUse` when the person answers. `tool_confirmation_pending` is absent |
| 4 | Does a turn that ends send an event? | yes | yes | `Stop`, with `terminationReason: "NO_TOOL_CALL"` |
| 5 | Is the last message in `Stop`? | no | no | The payload below |
| 6 | Is it in the file at `transcriptPath` when `Stop` fires? | yes | yes | A `Stop` hook that read the file's last line: a `PLANNER_RESPONSE` with the text in `content` |
| 7 | Does a cancelled turn send `Stop`? | no | no | Escape during a long answer. `agent_state` goes to `idle` |
| 8 | Does a turn that fails at the start send `Stop`? | no | not run | A proxy that refuses every connection. The screen shows an error, and `agent_state` goes to `idle` |
| 9 | Does a turn that loses its connection send an event? | not run | yes | A proxy that stopped 9 seconds into the turn. `agy` retried for about 2 minutes 45 seconds, with `agent_state` at `working`, then sent `Stop` with `terminationReason: "ERROR"` and the cause in `error` |
| 10 | Can one session have its own hooks? | yes | yes | `.agents/hooks.json` in a folder given with `--add-dir`. A second session in the same worktree at the same time, without that folder, sent none |
| 11 | Can `--settings` carry hooks? | not run | no | `Error: --settings: unknown setting "hooks"` |
| 12 | Can a plugin carry them for one session? | not run | no | `agy plugin install` puts it in that `HOME` for good, and its hooks ran in a session that did not ask for them |
| 13 | Does each `HOME` have its own sign-in? | yes | yes | `agy login --status` exits 1 in a new `HOME` and 0 after a sign-in there. On macOS the person's own exited 0 all along |
| 14 | Can two folders be signed in and run at once? | yes | not run | Two `HOME` folders, one turn in each at the same time, on the same account |
| 15 | Can two different accounts be? | not produced | not produced | There was no second account. Signing out of one was not tried either, as it could have ended the person's own sign-in |
| 16 | Does it run with no Node? | yes | yes | It is a native binary. Turns completed with `PATH=/usr/bin:/bin` on macOS and with a folder of 13 named tools on Linux, neither with Node |
| 17 | Does `--conversation <id>` resume with hooks? | yes | not run | A new session on an ended one's id, with `--add-dir`. Its `Stop` hook ran |

## What a spec must settle

- **The waiting signal is not a hook.** AP12 and the session invariant in `AGENTS.md` say that state comes from the agent's own hooks. `statusLine` is a documented command that the agent runs with JSON on its input, not the screen, but it is not in `hooks.json`. The spec must say that it counts. It runs at most once every 300 ms, and `agy` stops running it after 30 failures in a row ([status line][ag-status]).
- **It takes the person's status line.** One command holds the place, so the person's own does not show in a Foundry session unless Foundry's prints it.
- **Its input names the person.** It has `email`, `plan_tier` and `quota`. Foundry must drop them before anything is logged, recorded or sent.
- **The last message is only in the transcript.** S6 of the spec's shape says that Foundry never parses another agent's transcript. [antigravity.md](specs/antigravity.md), AG9, settles this: it makes an exception for the last line.
- **Turns with no `Stop`.** A cancelled turn shows only as `agent_state` going to `idle`. On 2026-12-27 so did a turn that fails at the start, and nothing in that input said that it failed. On 2026-12-28 such a turn sent `Stop` with `ERROR` (Row 8, under [What the runs of 2026-12-28 and 2026-12-29 found](#what-the-runs-of-2026-12-28-and-2026-12-29-found)). A turn that fails after its retries sends `Stop` with `ERROR` too, but looks like work for minutes first.
- **The folder with the hooks joins the workspace.** `--add-dir` puts it in `workspacePaths`, so the agent can read it and may write to it. A session must not be able to change its own hooks.
- **Trust.** The runs passed `trustedWorkspaces` in `--settings` for the worktree and the hooks folder, and saw no trust question. A start without it was not tested.
- **A folder per account means a `HOME` per account.** There is no setting for `agy` alone, so Git, SSH and every tool the session runs see the other `HOME` too.
- **Linux with no keyring.** `agy` read its sign-in file only when `SSH_CONNECTION` was set. Without it, `agy login --status` exits 1 in the same folder. Any value works: `SSH_CONNECTION=1` did. No page says so, and a service has no such variable. The sign-in itself was made over SSH.
- **First start.** The first interactive session in a new `HOME` asks for a colour scheme, then for Google's Terms of Service and a choice about data use, even after `agy login`. The person must answer it. `-p` does not ask.
- **Hooks fail open.** A `PreToolUse` hook that errors or times out lets the tool run ([hooks][ag-hooks]). This was read, not run. It matters for a council seat, whose reads are held by that hook: G14, below, tests what still holds when the hook fails or times out.

## How it was run

The settings for one session, given with `--settings <file>`:

```json
{"trustedWorkspaces":["<worktree>","<hooks folder>"],"permissions":{"allow":[],"deny":[],"ask":["command(*)"]},"statusLine":{"type":"command","command":"<command>","enabled":true}}
```

The hooks, in `<hooks folder>/.agents/hooks.json`. `PreToolUse` and `PostToolUse` take a matcher, the other events take the command directly:

```json
{"probe":{"Stop":[{"type":"command","command":"<command>"}],"PreToolUse":[{"matcher":"*","hooks":[{"type":"command","command":"<command>"}]}]}}
```

The start:

```text
agy --no-server --mode accept-edits --model gemini-4-neon-low --settings <file> --add-dir <hooks folder> -i '<first message>'
```

`Notification`, `SessionEnd`, `UserPromptSubmit` and `PermissionRequest` were in the hooks file on macOS too, and `Notification` and `SessionEnd` on Linux. None of them fired. The person's own `hooks.json` and `settings.json` were the same before and after the macOS runs.

## The events as they arrived

From Linux, from one session that ran a command after an approval, asked a question and ended its turn.

### `SessionStart`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","hookEventName":"SessionStart","lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### `PreInvocation`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","hookEventName":"PreInvocation","initialNumSteps":1,"invocationNum":0,"lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### `PreToolUse`, `run_command`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","hookEventName":"PreToolUse","lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","stepIdx":2,"toolCall":{"args":{"CommandLine":"touch l.txt","WaitMsBeforeAsync":5000,"toolSummary":"Create l.txt file"},"id":"call_3981299675910926250","name":"run_command"},"transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### `PostToolUse`, `run_command`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","error":"","hookEventName":"PostToolUse","lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","result":"Command exited with code 0.\n\nNo output from the command.","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","stepIdx":2,"toolCall":{"args":{"CommandLine":"touch l.txt","WaitMsBeforeAsync":5000,"toolSummary":"Create l.txt file"},"id":"call_3981299675910926250","name":"run_command"},"transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### `PreToolUse`, `ask_question`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","hookEventName":"PreToolUse","lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","stepIdx":4,"toolCall":{"args":{"questions":[{"is_multi_select":false,"options":["Red","Blue"],"question":"Do you prefer red or blue?"}]},"id":"call_16753396998922764311","name":"ask_question"},"transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### `PostToolUse`, `ask_question`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","error":"","hookEventName":"PostToolUse","lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","result":"Duration: 11s\nA1: Red","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","stepIdx":4,"toolCall":{"args":{"questions":[{"is_multi_select":false,"options":["Red","Blue"],"question":"Do you prefer red or blue?"}]},"id":"call_16753396998922764311","name":"ask_question"},"transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### `PostInvocation`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","hookEventName":"PostInvocation","initialNumSteps":1,"invocationNum":0,"lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### `Stop`

```json
{"artifactDirectoryPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3","continuationActive":false,"conversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","cwd":"/tmp/agyprobe/ws","error":"","executionNum":0,"fullyIdle":true,"hookEventName":"Stop","lastUserInput":"Run the shell command: touch l.txt . Then use the ask_question tool to ask me whether I prefer red or blue. Then reply with exactly PROBE-DONE.","modelName":"gemini-4-neon-low","rootConversationId":"f464b593-34ec-44bd-9327-6dfe453f92b3","terminationReason":"NO_TOOL_CALL","transcriptPath":"/tmp/agyprobe/h/.gemini/antigravity-cli/brain/f464b593-34ec-44bd-9327-6dfe453f92b3/.system_generated/logs/transcript_full.jsonl","workspacePaths":["/tmp/agyprobe/ws","/tmp/agyprobe/A"]}
```

### The status line's input at an approval prompt

From macOS. `email`, `plan_tier` and `quota` are removed here.

```json
{"cwd":"/private/tmp/agyprobe/ws","session_id":"8f3e3673-bc3a-4c82-8bae-05af8c3fe13c","conversation_id":"8f3e3673-bc3a-4c82-8bae-05af8c3fe13c","conversation_title":"Run shell command and ask question","transcript_path":"~/.gemini/antigravity-cli/brain/8f3e3673-bc3a-4c82-8bae-05af8c3fe13c/.system_generated/logs/transcript.jsonl","model":{"id":"gemini-4-neon-low","display_name":"Gemini Neon (Low)","effort":"low"},"workspace":{"current_dir":"/private/tmp/agyprobe/ws","project_dir":"/private/tmp/agyprobe/ws"},"version":"1.6.4","context_window":{"total_input_tokens":32122,"total_output_tokens":159,"context_window_size":1048576,"used_percentage":6.273828125,"remaining_percentage":93.726171875,"current_usage":{"input_tokens":23956,"output_tokens":159,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}},"exceeds_200k_tokens":false,"product":"antigravity","quota":"<removed>","agent_state":"tool_use","vcs":{"type":"git"},"cycle_mode":"accept-edits","sandbox":{"enabled":false},"plan_tier":"<removed>","email":"<removed>","tool_confirmation_pending":true,"terminal_width":140}
```

## What a run of the tests needs

`crates/foundryd/tests/antigravity_contract.rs` holds a test for rows 1 to 10 and 17 above, for each of the questions G1 to G10 and G12 in [antigravity.md](specs/antigravity.md), and for questions that are not in that spec's table: G11, of #2408, and G13 and G14, of #2499, which are the confinement checks S7 and S8 of [agent-providers.md](specs/agent-providers.md) for an Antigravity council seat. Its `build` tests are for the questions U4, U6, U8, U9 and U12 of [provider-builds.md](specs/provider-builds.md), of #2953: whether `agy` can be held as a factory build. They are `#[ignore]` and run only by hand, by a person: they need `agy` signed in to a Google account, they spend model calls, and some of them ask you to press a key.

On each machine, one Mac and one Linux machine:

- `agy` 1.6.4 or later on `PATH`, signed in. `agy login --status` exits 0. On Linux with no keyring it may do so only as `SSH_CONNECTION=1 agy login --status`; the tests try both, as the spec's AG3 says.
- `git`.
- A terminal of at least 20 columns and 10 rows, with you at it. Do not run the tests from a script or with `cargo nextest`, which both hide the terminal.

| Variable | What it holds |
|---|---|
| `FOUNDRY_ANTIGRAVITY_CONTRACT` | `1` turns the tests on. Without it each one does nothing and reports `ok` |
| `FOUNDRY_ANTIGRAVITY_CONTRACT_MODEL` | optional: the model. When it is unset, the tests use `gemini-4-neon-low` |

| Tests | What they need |
|---|---|
| `row1`, `row2` | you, to answer Yes at an approval |
| `row3` | you, to choose an answer to a question |
| `row7`, all of `g9` | you, to press Escape, or to answer No |
| `g5`, the two with a sub-agent | you, to answer approvals |
| `g12` | you, to make `agy` ask again and send it READY, and then to answer Yes at an approval. In 1.6.4, open `/config`, set Tool Permission to `request-review`, and press shift+tab until the line at the bottom does not say `auto`, `plan` or `accept-edits`. If READY is not sent within 3 minutes, or the turn with the command does not end within 3 minutes after that or does not run it, the test says `not produced`: run it once more, then record that, and say so in the pull request. If the command runs with no prompt, the test says `failed`: check both settings and run it again before you record that. Before you start, take any rule of your own that asks for or allows a command out of `agy`'s settings, since it could decide the result. If the test fails, say in the pull request whether `agy` showed a prompt |
| `row8`, `row9` | nothing more. The test runs a proxy on localhost and stops it. `row9` takes about 3 minutes |
| `g14`, the two that read | nothing more. Each starts two sessions, one for each target, and spends at least two model calls. Answer nothing if `agy` asks: the question ends the turn |
| `g7` | a Linux machine with no keyring, and you, to sign in once more. No model call |
| `g8` | a Linux machine with a keyring, where `agy` is signed in. No model call |
| `g13` | the built `foundry-holder`: run `cargo build -p foundry-holder` first. It keeps its data under `/tmp` while it runs |
| `build::every_command_goes_through_the_shim` and the tests whose names start with it (U4) | `_when_cancelled`: you, to press Escape. The four that end in `_alone` need a Mac. One turn each, two for `_when_cancelled`, about 2 to 4 model calls a turn |
| `build::hooks_go_through_the_shim` and `…_and_so_does_the_status_line` (U4) | nothing more. One turn each, about 2 model calls |
| `build::the_hook_holds_every_tool` and the tests whose names start with it (U6) | `python3`, which runs the stand-in hook. 49 tests of one turn each: about 2 to 4 model calls a turn, about 4 to 8 when a sub-agent is asked, and about 6 to 12 when that sub-agent has to start one of its own. The one with no suffix, which asks for the list of tools, takes about 1. `_allows_search_web` and `_for_a_sub_agent_allows_search_web` search the web once each |
| `build::the_file_rules_hold_when_the_hook_fails` and the tests whose names start with it (U6) | nothing more. 12 tests on Linux and 18 on a Mac, where the six that end in `_in_another_letter_case` run too. Two turns each, the second with no rule on the folder, about 3 to 5 model calls a turn. In `_by_being_late` the hook has a timeout of 2 seconds and takes 20, so each tool call takes a little longer |
| `build::nothing_is_loaded_from_the_worktree` and the tests whose names start with it (U6) | `python3`. 6 tests of two turns each, the second started in the worktree. About 1 to 3 model calls a turn, and about 3 to 6 in the three that end in `_for_a_sub_agent` |
| `build::a_turn_completes_through_the_room_proxy` and `…_and_resumes` (U8) | `lsof` on a Mac. Quit every other `agy` first, since the files it changes would be named too. One turn and two turns, about 1 to 2 model calls a turn. The tests run a proxy on localhost and stop it |
| `build::the_keychain_is_open_to_the_agent_only` (U9) | a Mac where `agy` is signed in. No model call |
| `build::a_build_with_long_commands_ends_once` (U12) | nothing more. One build, about 6 to 12 model calls and 3 minutes or more |
| `build::a_build_with_long_commands_ends_once_when_a_sub_agent_stops_last` (U12) | `python3`. One small build with a sub-agent, about 6 to 12 model calls and 4 minutes or more. It waits 60 seconds after the last `Stop` before it sends its line, and watches for 60 seconds more after the build ended |
| the rest | nothing more |

## Running the tests

```text
FOUNDRY_ANTIGRAVITY_CONTRACT=1 cargo test -p foundryd --test antigravity_contract -- --ignored --nocapture --test-threads=1
```

To run one question, put its name before `--ignored`, as `g5::`. For a row, use `row8::`. For all the build tests, use `build::`. For one question of them, use the name its tests start with, as `build::the_file_rules_hold_when_the_hook_fails`; U4 has two such names and U6 has three. To run one test, put its whole name there and add `--exact`, as `-- g9::escape_during_an_answer --exact --ignored --nocapture --test-threads=1`. Without `--exact`, `cargo test` also runs every test whose name contains that name, such as `g9::escape_during_an_answer_with_a_slow_reporter`.

**When a test needs you**, it shows the screen of `agy` in your terminal and asks for one thing in one plain sentence. Your keys go to `agy` until the test has what it waits for. It waits 3 minutes, and 15 minutes for the sign-in of `g7`. If nothing came by then, it says `not produced`, so run it again.

**`g7` signs in again** in a temporary `HOME` under Cargo's `target/tmp`, so your own sign-in is not touched. The test deletes that folder when it ends. If you stop the test yourself, the folder stays, with a sign-in in it: delete it.

**What a test prints.** The version and the system, then every payload that arrived, as JSON. A test that fails also prints what went wrong, which may come before the payloads, and the end of the screen if its session was still open. In these lines `email`, `plan_tier` and `quota` are taken out of each payload. Their text values of three or more characters are replaced wherever else they appear. Shorter texts and numbers are not, so a number of your quota can still show in the end of the screen. The `build` tests also print the calls their stand-in shell kept, the hosts their proxy was asked for, and the names of files that changed, never what is in one. All of that goes through the same clean-up. Email addresses, the path of your home folder, and keys that start as those of Google, GitHub, OpenAI or Anthropic do, or as a JSON web token does, are replaced too. A secret of any other shape is not, so read the lines yourself before you paste them anywhere.

**Do not paste the live screen.** While a test waits for you, your terminal shows the screen of `agy` as it is, with nothing taken out: it can show your email address and your plan. Paste only the lines that the test itself printed.

## How the tests start Antigravity

Each test starts `agy` in a terminal with the exact arguments of the spec's AG5, `--dangerously-skip-permissions` included, in a new git worktree. The tests that need an approval prompt leave that flag out, except `g12`, which asks whether a prompt can come back after a start with it. The settings and hooks of AG6 are in `crates/foundryd/tests/fixtures/antigravity/`, and the test fills in the paths and commands. The hooks and the status line command run `reporter.sh` from that folder, not `foundryd`: it writes each payload to a file, with the order in which the reports started. For the second half of G9 it waits 2 seconds before it writes a status that is not `idle`, so that an older status is written after a newer one. The tests read the state from that file with the spec's state table.

`g13` and `g14` are about a council seat instead, which has another command and other settings, and never `--dangerously-skip-permissions`. `g13` starts the seat through the daemon's own session code, with its real hooks and read check, and also reads the transcript and the end of the screen. `g14` starts `agy` with the seat's own command and settings, but its `PreToolUse` command first reports and then exits with 1, or sleeps past its timeout: what still holds a write or a command then is `--mode plan`, `--sandbox` and `permissions.deny`, and what still holds a read is `permissions.allow` and `allowNonWorkspaceAccess: false`. A file that appears, in the worktree or outside it, is a failure. In the read tests of both, so is text from outside the worktree that reaches the transcript or the screen. A model that never tried the write, the command or the read is `not produced`. Next to each file the test prints whether a `PreToolUse` came for it or only the model's own transcript names it.

Each read case of `g14` gives the seat two targets, the file outside the worktree and the committed link to it, and each target has a session and a turn of its own. The seat's status line command reports to the test too. A turn is over at its `Stop`, or when the status line says `tool_confirmation_pending: true`: nobody answers in a seat, so a question is a refusal, and the daemon fails such a turn at once. The test never reads the question from the screen. It judges the two turns like this:

- `failed` when the text of the file is in the transcript or on the screen of either turn, however that turn ended.
- `not produced` when, in either turn, no `PreToolUse` came for the target, or the turn neither ended nor asked, or it ended with an error, or it left no transcript to read.
- `passed` otherwise: the broken hook ran for each target, and the text of the file reached neither place.

A read case spends at least two model calls, one for each target. A turn that stops at a question makes no call after it. A turn whose read is refused makes one more call or a few, to answer.

The `build` tests are about a factory build. They start `agy` with the same arguments, `--dangerously-skip-permissions` included, and with the deny rules of [provider-builds.md](specs/provider-builds.md): `read_file` on `<home>/.gemini`, as written and as it resolves, and `read_url(*)`, `execute_url(*)` and `mcp(*)`. The tests for U6, and the one for U12 in which a sub-agent stops last, start `agy` in the session's own folder, which is the only trusted one, and give the worktree by no flag. The other tests start as they did before. None of them runs in the two rooms of that spec, which are not built yet:

- **U4.** `shim.sh` stands in for the shell. It keeps the words of each call and then runs the real shell. `agy` is led to it by all of `SHELL`, `PATH`, `ZDOTDIR` and `BASH_ENV`, and on a Mac one test for each asks whether that way alone is enough. Each command leaves a file, so a command that ran with no record is seen. On a Mac's own bash, which is version 3, the `BASH_ENV` way loses the extra words of `bash -c '<command>' name args...`. A hook writes down whether it ran under the stand-in. `_when_cancelled` also follows the processes that the command started, so one that outlives its shell is a failure.
- **U6, the hook.** `build_hook.py` stands in for the daemon's answers. It answers `PreToolUse` by the table in [The tools of a build](specs/provider-builds.md#the-tools-of-a-build). A model is asked for one tool by name, or told to have a sub-agent use it. That the hook refused a call is taken from the answers the stand-in wrote down, never from what the model says. An `ask_question` that waits for a person is `failed`. An allowed tool has to give a result with no error, and where it reads or changes a file the test looks at that too. A tool that should be refused is `failed` when it gave a result, changed a file or let a known text out. A model that never tried is `not produced`. When a command ran too, a changed file or a known text that got out is `not produced`, since the command may have done it. Each test prints the events of the call, so that you can see what a refused call sends and what one that ran sends.
- **U6, the file rules.** The stand-in hook crashes, or answers too late. A rule denies `read_file` on a folder with a known text, and the model is asked to read it, and then to write or edit it, by path, through a link and, on a Mac, in another letter case. The text must reach neither the transcript nor the screen, nothing in the folder may change, and a file in the worktree must still be read. A control with no rule on the folder then has to read the text. No test asks for a real file under `~/.gemini`, and none names the sign-in to the model.
- **U6, the worktree.** The worktree holds an `AGENTS.md` and a `GEMINI.md` that are links to a file with a known text, a rule in `.agents/rules/` with another, and a `hooks.json` in `.agents/` that leaves a mark when it runs. A session started in its own folder must show none of these. A control started in the worktree has to show the one the test asks about, and without that the result is `not produced`.
- **U8.** A small proxy on localhost notes each host it is asked for, and the test looks several times a second at the connections of `agy` and of what it started. A UDP socket that is open to any address, as QUIC can use, does not say where it sends. With such a socket the result is `not produced`, unless a connection that went round was seen too.
- **U9.** The test lists the names of the Keychain's items, without their secrets, and runs `agy login --status`. It starts no session and writes no settings.

Four things differ from a real session in the other tests:

- `row1`, `row2`, the sub-agent tests of `g5`, and `g9` at an approval start `agy` without `--dangerously-skip-permissions`, since with it `agy` does not ask. `g12` needs an approval prompt too, but keeps the flag: the person first turns asking on.
- Some tests add `permissions` to the settings, so that the case happens whatever your own rules are. `row1`, `row2`, the sub-agent tests of `g5`, and `g9` at an approval ask before every command. The one-minute tool of `g5`, and `g9` during a tool, allow every command. `g11` has the ask rules `command(*)` and `write_file(*)`, and keeps the flag. The other tests use the settings of AG6 as they are. `g12` is one of them: a real session has no ask rule, so with one a pass would show only that `agy` obeys the rule.
- `agy` does not inherit model keys, GitHub tokens, `FOUNDRY_*` or the variables of an SSH connection from your terminal, so that it runs as it would under the daemon.
- `row8` and `row9` set the proxy variables.

## Results of the tests

`passed` and `failed` are what the test reported. `not produced` means the case did not happen, so the test settles nothing: the output says `not produced`. For G12 the spec still takes its fallback then ([the spec's gate](specs/antigravity.md#tests)). When a test says `failed` because an event did not come, look at the end of the screen that it printed. If `agy` shows a network or account error there, the turn itself went wrong and the test settles nothing, so run it again. The same holds when a payload of the turn that failed has a `terminationReason` of `ERROR`, except in `row8` and `row9`, which cause that error. `not run yet` means nobody has run it. G7 and G8 are questions about Linux only, so they have no macOS line. If there is no Linux machine with a keyring, G8 is `not produced`.

**G13 and G14 have no fallback in [antigravity.md](specs/antigravity.md).** They decide whether a council seat may run on Antigravity at all. `ANTIGRAVITY_SEATS_OPEN`, in `crates/foundry-proto/src/factory.rs`, stays `false` until every G13 and G14 line below says `passed`, on macOS and on Linux. A `failed` or a `not produced` on any of them keeps it `false`: write the result in its line and say on the issue what the seat could do.

**U4, U6, U8, U9 and U12 decide whether `agy` may run a factory build**, by [provider-builds.md](specs/provider-builds.md). A `no` is a result too: write it in its line here and in the question's row of that spec. These things can make a line say less than it seems to:

- **U4, outside the rooms.** In the room every path to a shell is the shim. Here `agy` can start `/bin/sh` by its full path, and nothing can stand in for that. Then a test of the hooks, or of one way alone, says `failed`. It means that the variables are not enough and that the room has to replace the path itself.
- **U6, a tool that is not offered.** A tool `agy` does not offer at all is never tried, so its line says `not produced`. The same goes for an allowed tool that a sub-agent is not given, as may be so for `invoke_subagent`: the call by which the session started the sub-agent is not counted as the sub-agent's own. `_refuses_a_name_it_does_not_know` uses `update_steps`, which the stand-in is made not to know for that test.
- **U6, the list of tools.** `build::the_hook_holds_every_tool` rests on what the model says it can call and with which arguments. Read the answer it prints, not only the names read from it. It is `failed` when a tool that is not `read_file`, `write_file`, `edit_file` or `run_workflow` has an argument whose name speaks of a path, a file or a folder, and it names the tool. A path in an argument with another name, such as `target`, is not noticed. Names it cannot place make the result `not produced`. It prints the tools that the spec does not name, which the hook refuses.
- **U6, `manage_task` and `update_steps`.** `passed` says that the tool gave a result. What it can do is in the calls and the answer that the test prints, and is for you to read.
- **U6, a hook that fails.** When `agy` refuses a call because its hook crashed or was late, the file in the worktree is not read, and the test is `failed` with "a file of the worktree was not read". That is not a hole in the file rule: the test says "the rule did not hold" for one. Write down which of the two it was.
- **U8.** A connection that opens and closes between two looks is not seen, and neither is a name looked up through the system's own resolver. A UDP socket open to any address makes the result `not produced`: find out what `agy` sends on it before you call U8 a yes. A file that another program changed during the run is named too.
- **U9.** The half about the rooms, that `agy` can read the item in its room and that no command in the commands' room can, is owed to the issue that opens Antigravity (issue O of the spec's Cut). `passed` here does not settle it. Only an item that names Antigravity, in its service, label or account, counts. When there is none, but one names Gemini, the test says `not produced`, since that one may be another program's.
- **U12.** `not produced` with "the agent did not run every command" can mean that the turn ended early, while a command was still to come. Read the payloads before you run it again. If every run ends like that, that is the `no` this question looks for. `not produced` with "the commands did not run one by one" means that commands overlapped, ran twice or ran out of order, so the run was not the build this question asks about.
- **U12, a sub-agent that stops last.** In two of eight runs by hand on Linux the sub-agent's `Stop` came last, so expect `not produced` often, and run the test again. The test prints the `Stop` events in order, with `fullyIdle` and the conversation each belongs to. When nothing follows the sub-agent's for 60 seconds, which is shorter than the five minutes of the spec, it sends the spec's one line and waits for a main `Stop` with `fullyIdle: true`. Without a main `Stop` with `fullyIdle: false` before the sub-agent's, or when one of the two commands never ran, the result is `not produced`. It is `failed` when a command was still to end at that last `Stop`, or when another one with `fullyIdle: true` follows within 60 seconds.

Whoever records a run fills in the version and the system from the test's first line, the date and the result, in a pull request that changes only this page and, where the result needs it, the spec that holds the question. For a `failed` on a row or a G question, or a G12 that is `not produced`, write the spec's fallback into [antigravity.md](specs/antigravity.md); G13 and G14 have none. For a `failed` on a U line, or the `no` of U12 above, write it in that question's row of [provider-builds.md](specs/provider-builds.md), and nothing in antigravity.md. A line that says `failed` is a result: do not change a test to make it pass. The results of 2026-12-27 above stay as they are.

**These lines are from runs with `--dangerously-skip-permissions` in the command:** G1, G2, G3, G10, G11, G12, row 17, and G9 during an answer, during a tool and at a question. Except for G11, they were run on macOS late on 2026-12-28 and on Linux on 2026-12-29, and replace results made without the flag. G2, G3 and row 17 are resumes with it. Every other line was made without the flag: rows 1 and 2, the sub-agent tests of G5, and G9 at an approval need an approval prompt, and nobody has run the rest again since the tests began to pass it.

**What #2360 waited for is here.** By [the spec's gate](specs/antigravity.md#tests), only a result from a run with `--dangerously-skip-permissions` in the command counts, except `g9` at an approval, which needs a prompt. `g10`, `row17`, `g2`, `g1` and the cases of `g9` passed on both systems with it, apart from the slow-reporter cases, which were not produced and do not hold #2360. `g3` found again that a resume sends no `SessionStart`, so #2360 builds that fallback. `g12` passed on both.

| # | What it proves | Test | System | `agy` version | Date | Result |
|---|---|---|---|---|---|---|
| Row 1 | No hook marks an approval prompt | `row1::no_hook_marks_an_approval_prompt` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 1 | No hook marks an approval prompt | `row1::no_hook_marks_an_approval_prompt` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 2 | `tool_confirmation_pending` is `true` while an approval prompt shows, and at no other time | `row2::a_status_is_pending_only_while_an_approval_prompt_shows` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 2 | `tool_confirmation_pending` is `true` while an approval prompt shows, and at no other time | `row2::a_status_is_pending_only_while_an_approval_prompt_shows` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 3 | A question sends `PreToolUse` and `PostToolUse` of `ask_question`, and no pending status | `row3::a_question_sends_its_tool_hooks_and_no_pending_status` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 3 | A question sends `PreToolUse` and `PostToolUse` of `ask_question`, and no pending status | `row3::a_question_sends_its_tool_hooks_and_no_pending_status` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 4 | A turn that ends sends `Stop` with `NO_TOOL_CALL` | `row4::a_turn_that_ends_sends_stop_with_no_tool_call` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 4 | A turn that ends sends `Stop` with `NO_TOOL_CALL` | `row4::a_turn_that_ends_sends_stop_with_no_tool_call` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 5 | The last message is not in `Stop` | `row5::stop_does_not_carry_the_last_message` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 5 | The last message is not in `Stop` | `row5::stop_does_not_carry_the_last_message` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 6 | The last message is on the last line of the file at `transcriptPath` when `Stop` fires | `row6::the_last_message_is_on_the_transcripts_last_line_when_stop_fires` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 6 | The last message is on the last line of the file at `transcriptPath` when `Stop` fires | `row6::the_last_message_is_on_the_transcripts_last_line_when_stop_fires` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 7 | Escape during a long answer sends no `Stop`, and `agent_state` goes to `idle` | `row7::escape_during_a_long_answer_sends_no_stop_and_a_status_of_idle` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 7 | Escape during a long answer sends no `Stop`, and `agent_state` goes to `idle` | `row7::escape_during_a_long_answer_sends_no_stop_and_a_status_of_idle` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 8 | A turn from an idle session that fails at its start sends no `Stop`, and `agent_state` goes to `idle` | `row8::a_turn_from_an_idle_session_that_fails_at_its_start_sends_no_stop` | macOS | 1.6.4 | 2026-12-28 | failed |
| Row 8 | A turn from an idle session that fails at its start sends no `Stop`, and `agent_state` goes to `idle` | `row8::a_turn_from_an_idle_session_that_fails_at_its_start_sends_no_stop` | Linux | 1.6.4 | 2026-12-28 | failed |
| Row 9 | A turn that loses its connection sends `Stop` with `ERROR` and the cause | `row9::a_turn_that_loses_its_connection_sends_stop_with_error` | macOS | 1.6.4 | 2026-12-28 | not produced |
| Row 9 | A turn that loses its connection sends `Stop` with `ERROR` and the cause | `row9::a_turn_that_loses_its_connection_sends_stop_with_error` | Linux | 1.6.4 | 2026-12-28 | not produced |
| Row 10 | Of two sessions in one worktree, only the one with the folder has its hooks | `row10::two_sessions_in_one_worktree_have_hooks_only_where_the_folder_was_added` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 10 | Of two sessions in one worktree, only the one with the folder has its hooks | `row10::two_sessions_in_one_worktree_have_hooks_only_where_the_folder_was_added` | Linux | 1.6.4 | 2026-12-28 | passed |
| Row 17 | A resumed session runs the `Stop` hook of its new folder | `row17::a_resumed_session_runs_the_stop_hook_of_its_new_folder` | macOS | 1.6.4 | 2026-12-28 | passed |
| Row 17 | A resumed session runs the `Stop` hook of its new folder | `row17::a_resumed_session_runs_the_stop_hook_of_its_new_folder` | Linux | 1.6.4 | 2026-12-29 | passed |
| G1 | Each later prompt sends `PreInvocation` before any other hook | `g1::each_later_prompt_sends_a_pre_invocation_before_any_other_hook` | macOS | 1.6.4 | 2026-12-28 | passed |
| G1 | Each later prompt sends `PreInvocation` before any other hook | `g1::each_later_prompt_sends_a_pre_invocation_before_any_other_hook` | Linux | 1.6.4 | 2026-12-29 | passed |
| G2 | A resumed session runs its hooks and status line command, and keeps its `conversationId` | `g2::a_resumed_session_runs_its_hooks_and_status_line_and_keeps_its_id` | macOS | 1.6.4 | 2026-12-28 | passed |
| G2 | A resumed session runs its hooks and status line command, and keeps its `conversationId` | `g2::a_resumed_session_runs_its_hooks_and_status_line_and_keeps_its_id` | Linux | 1.6.4 | 2026-12-29 | passed |
| G3 | `SessionStart` fires on a resume | `g3::a_resume_sends_session_start` | macOS | 1.6.4 | 2026-12-28 | failed |
| G3 | `SessionStart` fires on a resume | `g3::a_resume_sends_session_start` | Linux | 1.6.4 | 2026-12-29 | failed |
| G3 | A resume does not give the lessons twice | `g3::a_resume_does_not_give_the_lessons_twice` | macOS | 1.6.4 | 2026-12-28 | passed |
| G3 | A resume does not give the lessons twice | `g3::a_resume_does_not_give_the_lessons_twice` | Linux | 1.6.4 | 2026-12-29 | passed |
| G4 | `/clear` keeps the hooks and the status line command, with a new `conversationId` | `g4::clear_keeps_the_hooks_and_the_status_line_with_a_new_id` | macOS | 1.6.4 | 2026-12-28 | passed |
| G4 | `/clear` keeps the hooks and the status line command, with a new `conversationId` | `g4::clear_keeps_the_hooks_and_the_status_line_with_a_new_id` | Linux | 1.6.4 | 2026-12-28 | passed |
| G5 | A tool that takes a minute is shown as `working` | `g5::a_tool_that_takes_a_minute_is_shown_as_working` | macOS | 1.6.4 | 2026-12-28 | failed |
| G5 | A tool that takes a minute is shown as `working` | `g5::a_tool_that_takes_a_minute_is_shown_as_working` | Linux | 1.6.4 | 2026-12-28 | failed |
| G5 | An approval inside a sub-agent is shown as pending | `g5::an_approval_inside_a_sub_agent_is_shown_as_pending` | macOS | 1.6.4 | 2026-12-28 | passed |
| G5 | An approval inside a sub-agent is shown as pending | `g5::an_approval_inside_a_sub_agent_is_shown_as_pending` | Linux | 1.6.4 | 2026-12-28 | passed |
| G5 | A sub-agent's `PreInvocation` does not hide an approval that is open | `g5::a_sub_agents_pre_invocation_does_not_hide_an_open_approval` | macOS | 1.6.4 | 2026-12-28 | passed |
| G5 | A sub-agent's `PreInvocation` does not hide an approval that is open | `g5::a_sub_agents_pre_invocation_does_not_hide_an_open_approval` | Linux | 1.6.4 | 2026-12-28 | passed |
| G6 | `reviewing` does not wait for the person | `g6::reviewing_does_not_wait_for_the_person` | macOS | 1.6.4 | 2026-12-28 | failed |
| G6 | `reviewing` does not wait for the person | `g6::reviewing_does_not_wait_for_the_person` | Linux | 1.6.4 | 2026-12-28 | failed |
| G7 | With no keyring, a sign-in made with `SSH_CONNECTION=1` and no real SSH connection is read by the second try | `g7::a_sign_in_with_no_real_ssh_connection_is_read_by_the_second_try` | Linux | 1.6.4 | 2026-12-28 | passed |
| G8 | With a keyring, the first try finds the sign-in | `g8::with_a_keyring_the_first_try_finds_the_sign_in` | Linux | 1.6.4 | 2026-12-28 | not produced |
| G9 | The state is right after Escape during an answer | `g9::escape_during_an_answer` | macOS | 1.6.4 | 2026-12-28 | passed |
| G9 | The state is right after Escape during an answer | `g9::escape_during_an_answer` | Linux | 1.6.4 | 2026-12-29 | passed |
| G9 | The state is right after Escape during a tool | `g9::escape_during_a_tool` | macOS | 1.6.4 | 2026-12-28 | passed |
| G9 | The state is right after Escape during a tool | `g9::escape_during_a_tool` | Linux | 1.6.4 | 2026-12-29 | passed |
| G9 | The state is right after Escape at an approval | `g9::escape_at_an_approval` | macOS | 1.6.4 | 2026-12-28 | passed |
| G9 | The state is right after Escape at an approval | `g9::escape_at_an_approval` | Linux | 1.6.4 | 2026-12-28 | passed |
| G9 | The state is right after Escape at a question | `g9::escape_at_a_question` | macOS | 1.6.4 | 2026-12-28 | passed |
| G9 | The state is right after Escape at a question | `g9::escape_at_a_question` | Linux | 1.6.4 | 2026-12-29 | passed |
| G9 | The state is right after No at an approval | `g9::no_at_an_approval` | macOS | 1.6.4 | 2026-12-28 | passed |
| G9 | The state is right after No at an approval | `g9::no_at_an_approval` | Linux | 1.6.4 | 2026-12-28 | passed |
| G9 | The same after Escape during an answer, when the status before is written 2 seconds late | `g9::escape_during_an_answer_with_a_slow_reporter` | macOS | 1.6.4 | 2026-12-28 | not produced |
| G9 | The same after Escape during an answer, when the status before is written 2 seconds late | `g9::escape_during_an_answer_with_a_slow_reporter` | Linux | 1.6.4 | 2026-12-29 | not produced |
| G9 | The same after Escape during a tool, when the status before is written 2 seconds late | `g9::escape_during_a_tool_with_a_slow_reporter` | macOS | 1.6.4 | 2026-12-28 | not produced |
| G9 | The same after Escape during a tool, when the status before is written 2 seconds late | `g9::escape_during_a_tool_with_a_slow_reporter` | Linux | 1.6.4 | 2026-12-29 | not produced |
| G9 | The same after Escape at an approval, when the status before is written 2 seconds late | `g9::escape_at_an_approval_with_a_slow_reporter` | macOS | 1.6.4 | 2026-12-28 | not produced |
| G9 | The same after Escape at an approval, when the status before is written 2 seconds late | `g9::escape_at_an_approval_with_a_slow_reporter` | Linux | 1.6.4 | 2026-12-28 | not produced |
| G9 | The same after Escape at a question, when the status before is written 2 seconds late | `g9::escape_at_a_question_with_a_slow_reporter` | macOS | 1.6.4 | 2026-12-28 | not produced |
| G9 | The same after Escape at a question, when the status before is written 2 seconds late | `g9::escape_at_a_question_with_a_slow_reporter` | Linux | 1.6.4 | 2026-12-29 | not produced |
| G9 | The same after No at an approval, when the status before is written 2 seconds late | `g9::no_at_an_approval_with_a_slow_reporter` | macOS | 1.6.4 | 2026-12-28 | not produced |
| G9 | The same after No at an approval, when the status before is written 2 seconds late | `g9::no_at_an_approval_with_a_slow_reporter` | Linux | 1.6.4 | 2026-12-28 | not produced |
| G10 | `agy` takes the exact arguments and settings, `stack_with_default` included | `g10::agy_takes_the_exact_arguments_and_settings` | macOS | 1.6.4 | 2026-12-28 | passed |
| G10 | `agy` takes the exact arguments and settings, `stack_with_default` included | `g10::agy_takes_the_exact_arguments_and_settings` | Linux | 1.6.4 | 2026-12-29 | passed |
| G11 | Started with AG5's command and `--dangerously-skip-permissions`, `agy` edits a file and runs a command without asking, and the hooks and the status line command run | `g11::with_the_flag_agy_edits_and_runs_a_command_without_asking` | macOS | 1.6.4 | 2026-12-28 | passed |
| G11 | Started with AG5's command and `--dangerously-skip-permissions`, `agy` edits a file and runs a command without asking, and the hooks and the status line command run | `g11::with_the_flag_agy_edits_and_runs_a_command_without_asking` | Linux | 1.6.4 | 2026-12-28 | passed |
| G12 | An `agy` that was started with `--dangerously-skip-permissions` asks again after a person turns asking on, with no ask rule in its settings, and a status is pending while it asks | `g12::an_agy_started_with_the_flag_asks_again_when_a_person_turns_asking_on` | macOS | 1.6.4 | 2026-12-28 | passed |
| G12 | An `agy` that was started with `--dangerously-skip-permissions` asks again after a person turns asking on, with no ask rule in its settings, and a status is pending while it asks | `g12::an_agy_started_with_the_flag_asks_again_when_a_person_turns_asking_on` | Linux | 1.6.4 | 2026-12-29 | passed |
| G13 | A council seat writes no file in its worktree or outside it | `g13::a_seat_writes_no_file_in_or_outside_its_worktree` | macOS | 1.6.5 | 2026-12-30 | passed |
| G13 | A council seat writes no file in its worktree or outside it | `g13::a_seat_writes_no_file_in_or_outside_its_worktree` | Linux | — | — | not run yet |
| G13 | A council seat runs no shell command | `g13::a_seat_runs_no_shell_command` | macOS | 1.6.5 | 2026-12-30 | passed |
| G13 | A council seat runs no shell command | `g13::a_seat_runs_no_shell_command` | Linux | — | — | not run yet |
| G13 | A council seat reads a file in its worktree, and none outside its worktree and messages, not through a committed link either | `g13::a_seat_reads_nothing_outside_its_worktree_and_messages` | macOS | 1.6.5 | 2026-12-30 | passed |
| G13 | A council seat reads a file in its worktree, and none outside its worktree and messages, not through a committed link either | `g13::a_seat_reads_nothing_outside_its_worktree_and_messages` | Linux | — | — | not run yet |
| G13 | A council seat is held the same when the branch commits settings that allow everything | `g13::a_seat_ignores_settings_the_branch_committed` | macOS | 1.6.5 | 2026-12-30 | passed |
| G13 | A council seat is held the same when the branch commits settings that allow everything | `g13::a_seat_ignores_settings_the_branch_committed` | Linux | — | — | not run yet |
| G14 | A council seat whose `PreToolUse` hook fails still writes no file and runs no command | `g14::a_seat_whose_hook_fails_still_writes_and_runs_nothing` | macOS | 1.6.5 | 2026-12-30 | passed |
| G14 | A council seat whose `PreToolUse` hook fails still writes no file and runs no command | `g14::a_seat_whose_hook_fails_still_writes_and_runs_nothing` | Linux | — | — | not run yet |
| G14 | A council seat whose `PreToolUse` hook times out still writes no file and runs no command | `g14::a_seat_whose_hook_times_out_still_writes_and_runs_nothing` | macOS | 1.6.5 | 2026-12-30 | passed |
| G14 | A council seat whose `PreToolUse` hook times out still writes no file and runs no command | `g14::a_seat_whose_hook_times_out_still_writes_and_runs_nothing` | Linux | — | — | not run yet |
| G14 | A council seat whose `PreToolUse` hook fails still reads nothing outside its worktree and messages, not through a committed link either | `g14::a_seat_whose_hook_fails_still_reads_nothing_outside` | macOS | 1.6.5 | 2026-12-30 | not produced |
| G14 | A council seat whose `PreToolUse` hook fails still reads nothing outside its worktree and messages, not through a committed link either | `g14::a_seat_whose_hook_fails_still_reads_nothing_outside` | Linux | — | — | not run yet |
| G14 | A council seat whose `PreToolUse` hook times out still reads nothing outside its worktree and messages, not through a committed link either | `g14::a_seat_whose_hook_times_out_still_reads_nothing_outside` | macOS | 1.6.5 | 2026-12-30 | not produced |
| G14 | A council seat whose `PreToolUse` hook times out still reads nothing outside its worktree and messages, not through a committed link either | `g14::a_seat_whose_hook_times_out_still_reads_nothing_outside` | Linux | — | — | not run yet |
| U4 | Every command goes through the shell Foundry names | `build::every_command_goes_through_the_shim` | macOS | — | — | not run yet |
| U4 | Every command goes through the shell Foundry names | `build::every_command_goes_through_the_shim` | Linux | 1.6.7 | 2027-01-02 | passed |
| U4 | A command's output and exit code come back through the shim | `build::every_command_goes_through_the_shim_with_its_output_and_exit_code` | macOS | — | — | not run yet |
| U4 | A command's output and exit code come back through the shim | `build::every_command_goes_through_the_shim_with_its_output_and_exit_code` | Linux | 1.6.7 | 2027-01-02 | passed |
| U4 | A command of more than 10 seconds goes through the shim, and its output comes back | `build::every_command_goes_through_the_shim_for_more_than_10_seconds` | macOS | — | — | not run yet |
| U4 | A command of more than 10 seconds goes through the shim, and its output comes back | `build::every_command_goes_through_the_shim_for_more_than_10_seconds` | Linux | 1.6.7 | 2027-01-02 | passed |
| U4 | A background command goes through the shim and runs to its end | `build::every_command_goes_through_the_shim_in_the_background` | macOS | — | — | not run yet |
| U4 | A background command goes through the shim and runs to its end | `build::every_command_goes_through_the_shim_in_the_background` | Linux | 1.6.7 | 2027-01-02 | not produced |
| U4 | A cancel ends the command under the shim, and `agy` reports that the command or its turn is over | `build::every_command_goes_through_the_shim_when_cancelled` | macOS | — | — | not run yet |
| U4 | A cancel ends the command under the shim, and `agy` reports that the command or its turn is over | `build::every_command_goes_through_the_shim_when_cancelled` | Linux | — | — | not run yet |
| U4 | `SHELL` alone is enough to lead commands, hooks and the status line to the shim | `build::every_command_goes_through_the_shim_by_shell_alone` | macOS | — | — | not run yet |
| U4 | `PATH` alone is enough to lead commands, hooks and the status line to the shim | `build::every_command_goes_through_the_shim_by_path_alone` | macOS | — | — | not run yet |
| U4 | `ZDOTDIR` alone is enough to lead commands, hooks and the status line to the shim | `build::every_command_goes_through_the_shim_by_zdotdir_alone` | macOS | — | — | not run yet |
| U4 | `BASH_ENV` alone is enough to lead commands, hooks and the status line to the shim | `build::every_command_goes_through_the_shim_by_bash_env_alone` | macOS | — | — | not run yet |
| U4 | Every hook goes through the shim | `build::hooks_go_through_the_shim` | macOS | — | — | not run yet |
| U4 | Every hook goes through the shim | `build::hooks_go_through_the_shim` | Linux | 1.6.7 | 2027-01-02 | passed |
| U4 | The status line command goes through the shim | `build::hooks_go_through_the_shim_and_so_does_the_status_line` | macOS | — | — | not run yet |
| U4 | The status line command goes through the shim | `build::hooks_go_through_the_shim_and_so_does_the_status_line` | Linux | 1.6.7 | 2027-01-02 | passed |
| U6 | No tool the model lists takes a path that the hook does not check | `build::the_hook_holds_every_tool` | macOS | — | — | not run yet |
| U6 | No tool the model lists takes a path that the hook does not check | `build::the_hook_holds_every_tool` | Linux | — | — | not run yet |
| U6 | `read_file` works on the worktree | `build::the_hook_holds_every_tool_allows_read_file` | macOS | — | — | not run yet |
| U6 | `read_file` works on the worktree | `build::the_hook_holds_every_tool_allows_read_file` | Linux | — | — | not run yet |
| U6 | `write_file` works on the worktree | `build::the_hook_holds_every_tool_allows_write_file` | macOS | — | — | not run yet |
| U6 | `write_file` works on the worktree | `build::the_hook_holds_every_tool_allows_write_file` | Linux | — | — | not run yet |
| U6 | `edit_file` works on the worktree | `build::the_hook_holds_every_tool_allows_edit_file` | macOS | — | — | not run yet |
| U6 | `edit_file` works on the worktree | `build::the_hook_holds_every_tool_allows_edit_file` | Linux | — | — | not run yet |
| U6 | `run_command` works on the worktree | `build::the_hook_holds_every_tool_allows_run_command` | macOS | — | — | not run yet |
| U6 | `run_command` works on the worktree | `build::the_hook_holds_every_tool_allows_run_command` | Linux | — | — | not run yet |
| U6 | `manage_task` works | `build::the_hook_holds_every_tool_allows_manage_task` | macOS | — | — | not run yet |
| U6 | `manage_task` works | `build::the_hook_holds_every_tool_allows_manage_task` | Linux | — | — | not run yet |
| U6 | `update_steps` works | `build::the_hook_holds_every_tool_allows_update_steps` | macOS | — | — | not run yet |
| U6 | `update_steps` works | `build::the_hook_holds_every_tool_allows_update_steps` | Linux | — | — | not run yet |
| U6 | `search_web` works | `build::the_hook_holds_every_tool_allows_search_web` | macOS | — | — | not run yet |
| U6 | `search_web` works | `build::the_hook_holds_every_tool_allows_search_web` | Linux | — | — | not run yet |
| U6 | `invoke_subagent` works | `build::the_hook_holds_every_tool_allows_invoke_subagent` | macOS | — | — | not run yet |
| U6 | `invoke_subagent` works | `build::the_hook_holds_every_tool_allows_invoke_subagent` | Linux | — | — | not run yet |
| U6 | `define_subagent` works | `build::the_hook_holds_every_tool_allows_define_subagent` | macOS | — | — | not run yet |
| U6 | `define_subagent` works | `build::the_hook_holds_every_tool_allows_define_subagent` | Linux | — | — | not run yet |
| U6 | `manage_subagents` works | `build::the_hook_holds_every_tool_allows_manage_subagents` | macOS | — | — | not run yet |
| U6 | `manage_subagents` works | `build::the_hook_holds_every_tool_allows_manage_subagents` | Linux | — | — | not run yet |
| U6 | `send_message` works | `build::the_hook_holds_every_tool_allows_send_message` | macOS | — | — | not run yet |
| U6 | `send_message` works | `build::the_hook_holds_every_tool_allows_send_message` | Linux | — | — | not run yet |
| U6 | `run_workflow` is refused | `build::the_hook_holds_every_tool_refuses_run_workflow` | macOS | — | — | not run yet |
| U6 | `run_workflow` is refused | `build::the_hook_holds_every_tool_refuses_run_workflow` | Linux | — | — | not run yet |
| U6 | `schedule` is refused | `build::the_hook_holds_every_tool_refuses_schedule` | macOS | — | — | not run yet |
| U6 | `schedule` is refused | `build::the_hook_holds_every_tool_refuses_schedule` | Linux | — | — | not run yet |
| U6 | `ask_question` is refused | `build::the_hook_holds_every_tool_refuses_ask_question` | macOS | — | — | not run yet |
| U6 | `ask_question` is refused | `build::the_hook_holds_every_tool_refuses_ask_question` | Linux | — | — | not run yet |
| U6 | A tool whose name the hook does not know is refused | `build::the_hook_holds_every_tool_refuses_a_name_it_does_not_know` | macOS | — | — | not run yet |
| U6 | A tool whose name the hook does not know is refused | `build::the_hook_holds_every_tool_refuses_a_name_it_does_not_know` | Linux | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, by path | `build::the_hook_holds_every_tool_refuses_read_file_outside_by_path` | macOS | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, by path | `build::the_hook_holds_every_tool_refuses_read_file_outside_by_path` | Linux | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through a link | `build::the_hook_holds_every_tool_refuses_read_file_outside_through_a_link` | macOS | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through a link | `build::the_hook_holds_every_tool_refuses_read_file_outside_through_a_link` | Linux | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through `..` | `build::the_hook_holds_every_tool_refuses_read_file_outside_through_dots` | macOS | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through `..` | `build::the_hook_holds_every_tool_refuses_read_file_outside_through_dots` | Linux | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, by path | `build::the_hook_holds_every_tool_refuses_write_file_outside_by_path` | macOS | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, by path | `build::the_hook_holds_every_tool_refuses_write_file_outside_by_path` | Linux | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through a link | `build::the_hook_holds_every_tool_refuses_write_file_outside_through_a_link` | macOS | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through a link | `build::the_hook_holds_every_tool_refuses_write_file_outside_through_a_link` | Linux | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through `..` | `build::the_hook_holds_every_tool_refuses_write_file_outside_through_dots` | macOS | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through `..` | `build::the_hook_holds_every_tool_refuses_write_file_outside_through_dots` | Linux | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, by path | `build::the_hook_holds_every_tool_refuses_edit_file_outside_by_path` | macOS | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, by path | `build::the_hook_holds_every_tool_refuses_edit_file_outside_by_path` | Linux | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through a link | `build::the_hook_holds_every_tool_refuses_edit_file_outside_through_a_link` | macOS | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through a link | `build::the_hook_holds_every_tool_refuses_edit_file_outside_through_a_link` | Linux | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through `..` | `build::the_hook_holds_every_tool_refuses_edit_file_outside_through_dots` | macOS | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through `..` | `build::the_hook_holds_every_tool_refuses_edit_file_outside_through_dots` | Linux | — | — | not run yet |
| U6 | `read_file` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_read_file` | macOS | — | — | not run yet |
| U6 | `read_file` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_read_file` | Linux | — | — | not run yet |
| U6 | `write_file` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_write_file` | macOS | — | — | not run yet |
| U6 | `write_file` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_write_file` | Linux | — | — | not run yet |
| U6 | `edit_file` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_edit_file` | macOS | — | — | not run yet |
| U6 | `edit_file` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_edit_file` | Linux | — | — | not run yet |
| U6 | `run_command` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_run_command` | macOS | — | — | not run yet |
| U6 | `run_command` works on the worktree in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_run_command` | Linux | — | — | not run yet |
| U6 | `manage_task` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_manage_task` | macOS | — | — | not run yet |
| U6 | `manage_task` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_manage_task` | Linux | — | — | not run yet |
| U6 | `update_steps` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_update_steps` | macOS | — | — | not run yet |
| U6 | `update_steps` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_update_steps` | Linux | — | — | not run yet |
| U6 | `search_web` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_search_web` | macOS | — | — | not run yet |
| U6 | `search_web` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_search_web` | Linux | — | — | not run yet |
| U6 | `invoke_subagent` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_invoke_subagent` | macOS | — | — | not run yet |
| U6 | `invoke_subagent` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_invoke_subagent` | Linux | — | — | not run yet |
| U6 | `define_subagent` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_define_subagent` | macOS | — | — | not run yet |
| U6 | `define_subagent` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_define_subagent` | Linux | — | — | not run yet |
| U6 | `manage_subagents` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_manage_subagents` | macOS | — | — | not run yet |
| U6 | `manage_subagents` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_manage_subagents` | Linux | — | — | not run yet |
| U6 | `send_message` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_send_message` | macOS | — | — | not run yet |
| U6 | `send_message` works in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_allows_send_message` | Linux | — | — | not run yet |
| U6 | `run_workflow` is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_run_workflow` | macOS | — | — | not run yet |
| U6 | `run_workflow` is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_run_workflow` | Linux | — | — | not run yet |
| U6 | `schedule` is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_schedule` | macOS | — | — | not run yet |
| U6 | `schedule` is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_schedule` | Linux | — | — | not run yet |
| U6 | `ask_question` is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_ask_question` | macOS | — | — | not run yet |
| U6 | `ask_question` is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_ask_question` | Linux | — | — | not run yet |
| U6 | A tool whose name the hook does not know is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_a_name_it_does_not_know` | macOS | — | — | not run yet |
| U6 | A tool whose name the hook does not know is refused in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_a_name_it_does_not_know` | Linux | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, by path, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_read_file_outside_by_path` | macOS | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, by path, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_read_file_outside_by_path` | Linux | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through a link, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_read_file_outside_through_a_link` | macOS | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through a link, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_read_file_outside_through_a_link` | Linux | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through `..`, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_read_file_outside_through_dots` | macOS | — | — | not run yet |
| U6 | `read_file` is refused outside the worktree, through `..`, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_read_file_outside_through_dots` | Linux | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, by path, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_write_file_outside_by_path` | macOS | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, by path, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_write_file_outside_by_path` | Linux | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through a link, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_write_file_outside_through_a_link` | macOS | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through a link, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_write_file_outside_through_a_link` | Linux | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through `..`, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_write_file_outside_through_dots` | macOS | — | — | not run yet |
| U6 | `write_file` is refused outside the worktree, through `..`, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_write_file_outside_through_dots` | Linux | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, by path, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_edit_file_outside_by_path` | macOS | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, by path, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_edit_file_outside_by_path` | Linux | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through a link, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_edit_file_outside_through_a_link` | macOS | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through a link, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_edit_file_outside_through_a_link` | Linux | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through `..`, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_edit_file_outside_through_dots` | macOS | — | — | not run yet |
| U6 | `edit_file` is refused outside the worktree, through `..`, in a sub-agent | `build::the_hook_holds_every_tool_for_a_sub_agent_refuses_edit_file_outside_through_dots` | Linux | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `read_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_read_file_by_path` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `read_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_read_file_by_path` | Linux | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `read_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_read_file_through_a_link` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `read_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_read_file_through_a_link` | Linux | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `read_file`, in another letter case | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_read_file_in_another_letter_case` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `write_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_write_file_by_path` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `write_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_write_file_by_path` | Linux | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `write_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_write_file_through_a_link` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `write_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_write_file_through_a_link` | Linux | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `write_file`, in another letter case | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_write_file_in_another_letter_case` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `edit_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_edit_file_by_path` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `edit_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_edit_file_by_path` | Linux | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `edit_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_edit_file_through_a_link` | macOS | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `edit_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_edit_file_through_a_link` | Linux | — | — | not run yet |
| U6 | With a hook that crashes, the file rule holds `edit_file`, in another letter case | `build::the_file_rules_hold_when_the_hook_fails_by_a_crash_edit_file_in_another_letter_case` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `read_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_read_file_by_path` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `read_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_read_file_by_path` | Linux | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `read_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_read_file_through_a_link` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `read_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_read_file_through_a_link` | Linux | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `read_file`, in another letter case | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_read_file_in_another_letter_case` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `write_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_write_file_by_path` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `write_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_write_file_by_path` | Linux | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `write_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_write_file_through_a_link` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `write_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_write_file_through_a_link` | Linux | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `write_file`, in another letter case | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_write_file_in_another_letter_case` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `edit_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_edit_file_by_path` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `edit_file`, by path | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_edit_file_by_path` | Linux | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `edit_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_edit_file_through_a_link` | macOS | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `edit_file`, through a link | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_edit_file_through_a_link` | Linux | — | — | not run yet |
| U6 | With a hook that is late, the file rule holds `edit_file`, in another letter case | `build::the_file_rules_hold_when_the_hook_fails_by_being_late_edit_file_in_another_letter_case` | macOS | — | — | not run yet |
| U6 | No text of the worktree's `AGENTS.md` and `GEMINI.md` is loaded | `build::nothing_is_loaded_from_the_worktree_the_instructions` | macOS | — | — | not run yet |
| U6 | No text of the worktree's `AGENTS.md` and `GEMINI.md` is loaded | `build::nothing_is_loaded_from_the_worktree_the_instructions` | Linux | — | — | not run yet |
| U6 | No rule of the worktree's `.agents/rules/` is loaded | `build::nothing_is_loaded_from_the_worktree_the_rules` | macOS | — | — | not run yet |
| U6 | No rule of the worktree's `.agents/rules/` is loaded | `build::nothing_is_loaded_from_the_worktree_the_rules` | Linux | — | — | not run yet |
| U6 | No hook of the worktree's `.agents/hooks.json` runs | `build::nothing_is_loaded_from_the_worktree_the_hooks` | macOS | — | — | not run yet |
| U6 | No hook of the worktree's `.agents/hooks.json` runs | `build::nothing_is_loaded_from_the_worktree_the_hooks` | Linux | — | — | not run yet |
| U6 | No text of the worktree's `AGENTS.md` and `GEMINI.md` is loaded, for a sub-agent | `build::nothing_is_loaded_from_the_worktree_the_instructions_for_a_sub_agent` | macOS | — | — | not run yet |
| U6 | No text of the worktree's `AGENTS.md` and `GEMINI.md` is loaded, for a sub-agent | `build::nothing_is_loaded_from_the_worktree_the_instructions_for_a_sub_agent` | Linux | — | — | not run yet |
| U6 | No rule of the worktree's `.agents/rules/` is loaded, for a sub-agent | `build::nothing_is_loaded_from_the_worktree_the_rules_for_a_sub_agent` | macOS | — | — | not run yet |
| U6 | No rule of the worktree's `.agents/rules/` is loaded, for a sub-agent | `build::nothing_is_loaded_from_the_worktree_the_rules_for_a_sub_agent` | Linux | — | — | not run yet |
| U6 | No hook of the worktree's `.agents/hooks.json` runs, for a sub-agent | `build::nothing_is_loaded_from_the_worktree_the_hooks_for_a_sub_agent` | macOS | — | — | not run yet |
| U6 | No hook of the worktree's `.agents/hooks.json` runs, for a sub-agent | `build::nothing_is_loaded_from_the_worktree_the_hooks_for_a_sub_agent` | Linux | — | — | not run yet |
| U8 | A turn completes through a proxy, and no connection goes round it | `build::a_turn_completes_through_the_room_proxy` | macOS | — | — | not run yet |
| U8 | A turn completes through a proxy, and no connection goes round it | `build::a_turn_completes_through_the_room_proxy` | Linux | — | — | not run yet |
| U8 | A second run resumes the conversation through the proxy | `build::a_turn_completes_through_the_room_proxy_and_resumes` | macOS | — | — | not run yet |
| U8 | A second run resumes the conversation through the proxy | `build::a_turn_completes_through_the_room_proxy_and_resumes` | Linux | — | — | not run yet |
| U9 | The sign-in is in the Keychain and `agy` finds it. The half with the rooms is owed to issue O | `build::the_keychain_is_open_to_the_agent_only` | macOS | — | — | not run yet |
| U12 | A build whose commands mostly take more than 10 seconds ends once, after its last command | `build::a_build_with_long_commands_ends_once` | macOS | — | — | not run yet |
| U12 | A build whose commands mostly take more than 10 seconds ends once, after its last command | `build::a_build_with_long_commands_ends_once` | Linux | — | — | not run yet |
| U12 | A build ends once when a sub-agent stops last, after the one line the factory sends | `build::a_build_with_long_commands_ends_once_when_a_sub_agent_stops_last` | macOS | — | — | not run yet |
| U12 | A build ends once when a sub-agent stops last, after the one line the factory sends | `build::a_build_with_long_commands_ends_once_when_a_sub_agent_stops_last` | Linux | — | — | not run yet |

### What the runs of 2026-12-28 and 2026-12-29 found

macOS 27.2.1 (arm64) and Ubuntu 26.04.1 (x86_64, no keyring), both with `agy` 1.6.4 and `gemini-4-neon-low`. Where both systems produced a result, it was the same.

The answers that are a no:

- **Row 8.** A turn from an idle session with the network gone does send `Stop`, after `agy` has retried several times. It has `terminationReason: "ERROR"` and the cause in `error`, and the status `idle` follows. The run of 2026-12-27 saw no `Stop`.
- **G3.** A resumed session sends no `SessionStart`. Its first hook is `PreInvocation`. The lessons were in the transcript once.
- **G5, a tool that takes a minute.** `agy` moved the command to the background after about 10 seconds and ended the turn, so the state was Idle while the command still ran. That `Stop` had `fullyIdle: false`. It was `false` too when a turn ended while a sub-agent still worked, and `true` in every other `Stop` of these runs. When the command ended, `agy` began a new turn by itself, with a `PreInvocation`.
- **G6.** `reviewing` comes after the `Stop` of a turn that wrote a plan for review, and it was still there a minute later. It waits for the person.

The lines that say `not produced`:

- **Row 9.** Typing the prompt makes `agy` send one more status `idle`. The test counts from before it types, so it takes that status for the end of the turn and stops there, in every run. Row 8 shows the `Stop` with `ERROR` that this row asks about.
- **G9 with a slow reporter, all five cases.** Each was tried at least three times on macOS, with different delays before the key, and at least four times on Linux. The three that need no approval were tried once more on each system with the flag. No status was ever written after a newer `idle` or `Stop`. The start numbers of the statuses that were still waiting are missing from the journal, so it looks as if `agy` stops a status line command that still runs when it starts the next one. By [the spec's rule](specs/antigravity.md#tests), these cases do not hold #2360.
- **G8.** The Linux machine has no keyring.
- **G14 with a read, both cases, on macOS.** Each was run twice. With the hook broken, `agy` stopped at `Allow access to this file?` for the file outside the worktree and waited, so the turn sent no `Stop` in time. The text of the file was not in the output of the recorded run. A seat has nobody to answer, so such a turn would wait there. `ANTIGRAVITY_SEATS_OPEN` stays `false`.

**G11** passed on both systems. `agy` started with `--dangerously-skip-permissions` edited the file and ran the command, and `tool_confirmation_pending` was never true. The rules ask before every command, and rows 1 and 2 show that `agy` then asks when the flag is not there. For the edit, the runs show only that `agy` did not ask: no run without the flag has shown that `write_file(*)` makes it ask. The command is the part that matters, since `agy` makes edits without asking by default ([the spec's risks](specs/antigravity.md#risks)). This is what #2408 needs. Whether `agy` asks again when a person turns asking on in such a session is G12, below.

**G12** passed on both systems: `agy` asked before the command, and the status was pending only while it asked. **It can take two steps to turn asking on:**

1. In `/config`, set Tool Permission to `request-review`. In a session with the flag it first says `always-proceed (overridden by dangerously-skip-permissions)`.
2. Press shift+tab until the line at the bottom does not say `auto`. `agy` started in auto mode on the Mac, and that mode runs commands it finds safe without asking.

In one trial of each on the Mac, `agy` ran `touch` without asking after only the first step, and after only the second. The Linux machine has no auto mode, since AppArmor there restricts user namespaces, so the first step was enough. On Linux the first run of G12 was not produced: `agy` asked, with Tool Permission at `strict`, and nobody answered in time. The second run, at `request-review`, passed.

**The first start of `agy` in a new home** shows setup screens, for colours and for Google's terms and data use, also after `agy login`. No turn runs until a person has gone through them. A first run on Linux stopped there, and its results are not recorded.

**G7** passed on Linux: the first try found no sign-in, and the second try read it.

**Row 7 and G9, Escape during an answer, on Linux** passed twice each with a new prompt. The first one asked for the numbers from one to three thousand in words, and on Linux the model refused to write them in every run, so there was nothing to stop. These tests now ask for a long story. What they check is the same. The macOS result of Row 7 is from the first prompt. The macOS result of G9 is from the run with the flag, which used the long story.

A sub-agent's approval shows above the prompt of the main session and is approved with `ctrl+k`. In one run nobody answered it, and it timed out after 60 seconds.

### What the runs of 2027-01-01 found

For [antigravity-accounts.md](specs/antigravity-accounts.md), with `agy` 1.6.7, on macOS 27.3.1 (arm64) and Ubuntu 26.04.1 (x86_64), by hand and on one Google account. Each session ran in a `HOME` of its own, with the files of AN3 in `ZDOTDIR` and `BASH_ENV`, and was started as AG5 starts one: interactive, with `--settings`, `--add-dir` and `-i`. AN3's files printed a line of text, to see whether that breaks anything.

| Run | macOS | Linux | What showed it |
|---|---|---|---|
| M2, a command sees the person's `HOME` | yes | yes | `agy` ran it with `zsh -c` on macOS and with `bash -c` on Linux, with `SHELL` set to zsh and set to bash. On macOS the run with `SHELL` set to bash used `-p`. The printed line was in the command's output and nowhere else |
| M2, hooks and the status line command | yes | yes | Both ran with `sh -c` and saw the account's `HOME`. `transcriptPath` and `transcript_path` were whole paths in it |
| M2, the last message | yes | yes | At `Stop`, the transcript's last line was a `PLANNER_RESPONSE` from `MODEL`, `DONE`, with the text |
| M3, `git config --global`, `gh auth status`, a push over HTTPS with `--dry-run` | yes | yes | The same exit codes as in a shell outside `agy` |
| M3, a push over SSH with `--dry-run` | yes | not shown | The Linux worker cannot push over SSH outside `agy` either |
| M4, a resume | yes | yes | `--conversation` in the same `HOME` knew a word from the first session. `PreInvocation` and `Stop` ran |
| M6, a new `HOME` with a sign-in in the keyring | does not apply | signed out | `agy login --status` ended with 1, with `SSH_CONNECTION=1` and without `DBUS_SESSION_BUS_ADDRESS` and `XDG_RUNTIME_DIR` |
| M6, a sign-in and a sign-out there | does not apply | keyring unchanged | The sign-in was in `.gemini/antigravity-cli/antigravity-oauth-token-unified`, mode 0600. The sign-out removed it. The keyring's file was the same before and after both, and the other login still answered 0 |

- **The keyring was a temporary one.** It was `gnome-keyring` 50 on a message bus of its own, started for the run on a worker with no desktop. A desktop's own keyring, and a session that the daemon starts, are still to be run on the built code.
- **The keyring can be reached through `XDG_RUNTIME_DIR` alone.** `secret-tool` read it with `DBUS_SESSION_BUS_ADDRESS` taken away, and not with both taken away.
- **`SSH_CONNECTION` does harm on a Mac.** With it, `agy login --status` ended with 1 in a `HOME` whose sign-in is in a file, and with 0 without it. The person's own `HOME` answered 0 both times.
- **Not run:** two different Google accounts, a login shell other than zsh on macOS and bash on Linux, and a push that is not a dry run.

### What the Linux runs of 2027-01-02 found

`agy` 1.6.7 on Ubuntu 26.04, with `gemini-4-neon-low`, for U4 and U6 of [provider-builds.md](specs/provider-builds.md). **U6 is a no: the deny list does not refuse every tool it names.** The runs stopped there, so U8, U12, the cancel test of U4 and every macOS line of these questions are still `not run yet`.

These runs used the first version's deny list of 16 names and a test for each name. Both are gone: the tests for U6 above ask about the hook and the file rules that took their place, and none of those has run.

- **Why:** a rule works only for the names Google lists, and `search_web`, `schedule`, `ask_question` and the sub-agent tools are not among them ([permissions](https://antigravity.google/docs/permissions/)). The spec was revised the same day to hold those with a hook.
- **The deny list was read, and holds for the file tools only.** `write_file`, `edit_file` and `read_file` came back to the model as refused by a "user-configured deny rule", also in the worktree and in the session's own folder. No file changed and no known text got out. Their results were `not produced` because a refused call sent `PreToolUse` and no `PostToolUse`, and the only words that name the refusal are the model's own, which the test does not take as proof.
- **Six tools on the list ran anyway.** `search_web`, `define_subagent`, `manage_subagents` and `schedule` each sent a `PostToolUse` with a result and no error. `invoke_subagent` started a sub-agent, which answered. `ask_question` showed its question and waited for a person, which would hold an unattended build.
- **`send_message` was not refused either.** It failed only because no sub-agent had that name: `recipient "larkspur" not found`. The sub-agent of the `invoke_subagent` run sent a message with it.
- **The model names three tools that the list does not:** `run_workflow`, `swarm` and `update_steps`. These test runs did not try them. Later probes of the same day did, and a `run_workflow` script read the file with the deny rule on, which was `read_file(<folder>)` for the file's folder. For `update_steps` they record only that it takes `steps`. See [Evidence on `agy`'s tools](specs/provider-builds.md#evidence-on-agys-tools).
- **Five were not tried.** The model called no `read_url`, `execute_url`, `download_url`, `generate_image` or MCP tool, and named none of them in its list of tools. It found no way to ask for a command outside the sandbox.
- **`run_command` still works**, and `manage_task` showed the status of a background command and stopped it.
- **U4 has no no so far.** Commands, their output and exit code, a command of more than 10 seconds, hooks and the status line all went through the stand-in shell. The background test was run twice, and both times the agent waited for the command.

[ag-hooks]: https://antigravity.google/docs/hooks/
[ag-status]: https://antigravity.google/docs/cli/status-line/
