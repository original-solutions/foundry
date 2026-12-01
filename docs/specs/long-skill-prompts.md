# Long skill prompts

Product: Foundry, a dark software factory that also runs manual sessions.

Status: draft, for Tom's review. Piece (a) of user-supplied skills. Piece (b), the skill library and delivery, is P5. Piece (c), the field-lessons loop, is P6. This piece depends on neither, and neither waits for it.

## Why

A scheduled task uses a skill by naming it at the start of its prompt, as in `/weekly-deps bump everything, then ...`. Foundry types a session's first prompt into the terminal as one bracketed paste (`claude::typed_prompt`). Claude Code reports a paste of more than three lines or about 800 characters as `<pasted_content>` (`docs/claude-code-contract.md`, "The first prompt"). The leading `/weekly-deps` then sits inside the paste. Claude Code never reads it as a command, so the skill never loads, and the session runs the prompt without it. A schedule fails this way with no error, every time it fires.

New task, New session and schedules all start a session through `Sessions::start_with` (`crates/foundryd/src/api/mod.rs`), so all three have the bug. Attached files (#588) make it more likely, because they put the files' paths on a new line after the task.

The factory already avoids it. It types one short line, `/factory-build <path>`, and writes the body to a private file (`docs/specs/P2-factory.md`, "Messages").

## Goal

A first prompt that starts with `/<skill>` loads that skill, however long the prompt is. Every other first prompt is typed as it is today.

Exit criterion: a schedule whose prompt is `/x` followed by 2,000 characters over 40 lines starts a session in which Claude Code reports the prompt as a typed command, not as `<pasted_content>`. The session reads the full prompt from a file without asking a person for permission.

## Scope

In:

- The rule for which first prompts go through a file, and the line that is typed for them.
- Writing the body file for a session on this machine, reading it, and removing it.
- A short amendment to P2e so that a manual task on Vims follows the same rule.
- A contract test, and a note in `docs/claude-code-contract.md`.

Out:

- Long first prompts that do not start with `/`. They work today: Claude Code reads a pasted prompt as the person's own words.
- Messages sent to a session after its first prompt. A person types those, and the factory already writes bodies for its own.
- Any change to `Schedule`, New task or the factory's claim.
- Building the Vims manual-task path. P2e owns that; this spec changes only its words.

## Design

### Which prompts

`first_prompt` already trims the prompt. A trimmed prompt is a skill prompt when it starts with `/`, then an optional `<plugin>:`, then a name, and then a space, a newline or the end. A name and a plugin are each one or more of `A-Z a-z 0-9 _ -`. So `/weekly-deps`, `/weekly-deps now` and `/my-plugin:weekly-deps` are skill prompts. `/Users/tom/notes.md summarise` is not, because a `/` follows the name. `/` alone is not either. The plugin form matters because P5 may deliver uploaded skills as plugins, which Claude Code can name `/<plugin>:<skill>`.

A skill prompt fits when it is one line of at most 500 characters. A prompt that fits is typed as it is today. The limit stays well under the three lines and about 800 characters the contract measured, so a change in Claude Code's threshold does not reopen the bug.

### The typed line

A skill prompt that does not fit is typed as one line, and the whole prompt goes into a body file, unchanged and including its `/name`.

The line keeps the prompt's first line when that is at most 200 characters, so a skill that reads its arguments still gets them. After it comes ` (full prompt: <path>, read it first)`. When the first line is longer, the line is the `/name` alone, followed by the same words. For example:

```
/fix-issue acme/widgets#7 (full prompt: /var/lib/foundry/sessions/5f…/messages/0c….md, read it first)
```

The path is quoted as the factory quotes one (`factory::with_body_path`). A data directory under a `HOME` that has a space in it still gives one word. The line stays under 500 characters, so Claude Code reports it unchanged.

A pure function in `sessions/claude.rs` makes this choice and does no I/O. It takes the trimmed prompt and returns the line, with the factory's `{body}` placeholder (`factory::BODY_PATH`) where the path goes, and the body when there is one. The host start uses it now, and the Vims manual-task launch uses it when P2e builds.

### The body file

On the host, a plain session's body file is `<sessions dir>/<session id>/messages/<uuid>.md`, mode 0600, in a folder only the service user can read. It is written by `claude::write_new_private` through the factory's `write_body`, the same file the factory's first message uses. `Inner::start` writes it with the session's other files, before the terminal starts, and replaces `{body}` in the line with its path. A start that fails to write it fails as a start that cannot write its settings file does today, and leaves nothing behind.

A factory session keeps its own first message as it is. Its line is already short, and this rule applies only when `start` has no `FactoryLaunch`.

Nothing on any command line carries the prompt, as #69 requires.

### Reading it without a prompt

The body file is outside the worktree. A factory session runs with `--dangerously-skip-permissions`. A plain session does not, and its permission mode is the machine's (contract gap 4). If Claude Code asks before it reads a file outside the worktree, a scheduled run sits at "waiting for you" with nobody there.

So the settings file Foundry writes for a plain session gets one allow rule, `Read(/<that session's messages folder>/**)`, written in the absolute-path form that Claude Code's permission rules use. The rule names one session's folder only. It grants nothing outside that folder and nothing to any other session.

The contract test checks both halves. With the rule, no permission `Notification` comes. If Claude Code turns out not to ask for this read in default mode, the builder drops the rule and says so in the PR. The test then pins that no `Notification` comes without it.

### Removal

The folder goes with the session. Today `remove_files` removes a session's settings file, curl config and given file when its child exits, and `discard` also removes the folder. A plain session's exit now removes its folder as well. A factory session's folder still stays until its workspace is archived, since its turn texts live there. A session that adopt ends is handled the same way.

### Vims

P2e's "Launch" section says a manual task's first prompt is loaded with `tmux load-buffer -` from standard input, then `paste-buffer -p` and Enter. That is the same trap. This spec changes the sentence to this: a manual task's first prompt goes through the same rule. When there is a body, one exec writes it into the session's folder from standard input, as the factory's `body_exec` does, before the line is pasted. The hooks file gets the same allow rule for that folder. No Vims code is in this piece.

### What a person sees

In the terminal, a person sees the short line and then Claude Code reading the file. Opening that read shows the full prompt. The board, Peek and the session card do not show a session's first prompt today (checked in `web/src` on base), so nothing changes there. The schedule keeps its full prompt in Settings → Schedules.

## Risks

- **The model ignores the hint.** The skill loads with the line as its arguments, and the full prompt is only a file the line names. A skill whose steps start straight away might act on the first line before it reads the file. The words "read it first" and the first line's real arguments make this unlikely. The contract test checks that a body-only instruction is followed.
- **Claude Code changes its paste threshold.** The 500-character, one-line limit leaves a wide margin. The contract test sends a prompt over the limit, so a change that also trapped the short line would fail it.
- **Slash names Claude Code rejects.** A prompt that starts with a name no skill or command has, such as `/nope ...`, goes through the file as well. Claude Code then says the command is unknown, as it would today for a short `/nope`. That is the person's typo, and Foundry does not guess.

## Cut

One issue.

| Issue | Files | Blocked by |
|-------|-------|------------|
| fix: a long first prompt that starts with /skill still loads the skill | `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/factory.rs` (make `write_body` reachable from `mod.rs`), `crates/foundryd/src/sessions/tests.rs`, `crates/foundryd/tests/claude_contract.rs`, `docs/claude-code-contract.md`, `docs/specs/P2e-vims-pool.md` | none |

## Tests

Unit tests in `sessions/claude.rs` for the rule:

- `/x` alone, `/x short args` and a 500-character one-line skill prompt are typed as they are;
- a 501-character one-line skill prompt and a two-line one go through a file;
- `/my-plugin:x` long goes through a file;
- `/Users/tom/notes.md` and `/` followed by text, both long, are typed as they are;
- a long prompt with no `/` is typed as it is;
- a first line of 200 characters stays on the typed line, and one of 201 leaves only `/name`;
- the line has `{body}` exactly once, holds no newline, and is under 500 characters for a 200-character path;
- the body is the whole prompt, byte for byte.

Session tests in `sessions/tests.rs`:

- a plain session started with a long skill prompt types the line with the file's path, and the file holds the prompt with mode 0600 under the session's folder;
- the settings file holds the allow rule for that folder and no other `Read` rule;
- the folder is gone after the child exits and after a failed start;
- a factory session's folder is still kept after exit, as today.

A contract test in `tests/claude_contract.rs`, ignored unless `FOUNDRY_CONTRACT=1` as the others are. It starts a plain session through `Sessions::start_with` with `--permission-mode default`. A skill in the session's worktree under `.claude/skills/x/SKILL.md` tells it to reply with a marker. The first prompt is `/x` followed by 2,000 characters over 40 lines, and its last line asks for a second marker. The test checks four things:

- `UserPromptSubmit` reports the typed line, with no `<pasted_content>`;
- no permission `Notification` comes;
- the reply holds both markers;
- the session reaches `Stop`.

`docs/claude-code-contract.md` gains one paragraph under "The first prompt" saying what this test checks.
