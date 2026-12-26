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
- **The last message is only in the transcript.** S6 of the spec's shape says that Foundry never parses another agent's transcript. Its spec either makes an exception for the last line, or a manual session shows no last message, which S5 allows.
- **Turns with no `Stop`.** A cancelled turn, and a turn that fails at the start, show only as `agent_state` going to `idle`. Nothing in that input says that the turn failed. A turn that fails after its retries does send `Stop` with `ERROR`, but looks like work for minutes first.
- **The folder with the hooks joins the workspace.** `--add-dir` puts it in `workspacePaths`, so the agent can read it and may write to it. A session must not be able to change its own hooks.
- **Trust.** The runs passed `trustedWorkspaces` in `--settings` for the worktree and the hooks folder, and saw no trust question. A start without it was not tested.
- **A folder per account means a `HOME` per account.** There is no setting for `agy` alone, so Git, SSH and every tool the session runs see the other `HOME` too.
- **Linux with no keyring.** `agy` read its sign-in file only when `SSH_CONNECTION` was set. Without it, `agy login --status` exits 1 in the same folder. Any value works: `SSH_CONNECTION=1` did. No page says so, and a service has no such variable. The sign-in itself was made over SSH.
- **First start.** The first interactive session in a new `HOME` asks for a colour scheme, then for Google's Terms of Service and a choice about data use, even after `agy login`. The person must answer it. `-p` does not ask.
- **Hooks fail open.** A `PreToolUse` hook that errors or times out lets the tool run ([hooks][ag-hooks]). This was read, not run. It matters for factory work, which this page does not cover.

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

[ag-hooks]: https://antigravity.google/docs/hooks/
[ag-status]: https://antigravity.google/docs/cli/status-line/
