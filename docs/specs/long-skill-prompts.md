# Long skill prompts

Product: Foundry, a dark software factory that also runs manual sessions.

Status: approved by council 2026-12-01 (claude, grok and sol approve draft 5; gemini timed out and was dropped), merged in #732. Amended after a check against the code: the comment baseline joins the Cut, the contract test compares resolved paths, the quoting helper is named, and citations and test homes are corrected. Piece (a) of user-supplied skills. Piece (b), the skill library and delivery, is P5. Piece (c), the field-lessons loop, is P6. This piece depends on neither, and neither waits for it. See [docs/specs/README.md](README.md) for build status.

## Why

A scheduled task uses a skill by naming it at the start of its prompt, as in `/weekly-deps bump everything, then ...`. Foundry types a session's first prompt into the terminal as one bracketed paste (`claude::typed_prompt`). Claude Code reports a paste of more than three lines or about 800 characters as `<pasted_content>` (`docs/claude-code-contract.md`, "The first prompt"). The leading `/weekly-deps` then sits inside the paste, and Claude Code does not read it as a command. When a scheduled prompt is wrapped this way, the session runs without the skill and nothing reports an error.

New task, New session and schedules all start a session through `start_here` (`crates/foundryd/src/api/actions.rs`), which calls `Sessions::start_with` (`sessions/mod.rs`), so all three have the bug. Attached files (#588) make it more likely, because they put the files' paths on a new line after the task.

The factory already avoids it. It types one short line, `/factory-build <owner>/<repo>#<N> <path>`, and writes the body to a private file (`docs/specs/P2-factory.md`, F12 and the "Architecture" section).

## Goal

A long first prompt that starts with a slash command is typed as one short line: the command, its first line of arguments when they are short, and the path of a private file that holds the whole prompt, with words telling the session to read it first. Every other first prompt is typed as it is today.

Exit criterion: in the contract run below, a prompt of `/x` followed by 2,000 characters over 40 lines loads skill `x`. `UserPromptSubmit` reports the short line, not `<pasted_content>`. The session reads the file and follows an instruction found only at its end, and nothing asks a person for permission.

## Scope

In:

- The rule for which first prompts go through a file, and the line that is typed for them.
- Writing the body file for a session on this machine, letting the session read it, and removing it.
- A short amendment to P2e so that a manual task on Vims follows the same rule.
- A contract test, and a note in `docs/claude-code-contract.md`.

Out:

- Long first prompts that do not start with `/`. They work today: Claude Code reads a pasted prompt as the person's own words.
- Messages sent to a session after its first prompt. A person types those, and the factory already writes bodies for its own.
- Any change to `Schedule`, New task, the web UI or the factory's claim.
- Building the Vims manual-task path. P2e owns that. This spec changes only its words.

## Design

### Which prompts

`first_prompt` already trims the prompt. A trimmed prompt is a skill prompt when it starts with a slash token followed by whitespace (space, tab, `\r` or `\n`) or the end. The slash token is `/`, then an optional `<plugin>:`, then a name, where a name and a plugin are each one or more of `A-Z a-z 0-9 _ -`. So `/weekly-deps`, `/weekly-deps now` and `/foundry:weekly-deps` are skill prompts. `/Users/tom/notes.md summarise` is not, because a `/` follows the name. `/` alone is not either. The plugin form matters because P5 delivers uploaded skills in a plugin named `foundry`, so Claude Code names them `/foundry:<skill>`. The match accepts any plugin name, so it does not depend on that one.

The match only reads the text. It also matches Claude Code's built-in commands and names no skill has. Claude Code decides what those do, as it does for a short one today.

A skill prompt fits when it has no `\n` or `\r` and is at most 500 characters. A prompt that fits is typed as it is today. The limit stays well under the three lines and about 800 characters the contract measured, so a small change in Claude Code's threshold does not reopen the bug. Lengths in this spec are counted in `char`s, as `brief.rs` counts them.

### The typed line

A skill prompt that does not fit is typed as one line. The whole trimmed prompt goes into a body file, byte for byte, its slash token included.

The line is a head followed by ` -- before anything else, use the Read tool to read the full prompt in <path>`. The path comes last, so no punctuation sits against it for a session to take as part of the file name. The head is the prompt's first line, which ends at the first `\r` or `\n` (a `\r\n` is one break), when that is at most 200 characters and the finished line is at most 500. Otherwise the head is the slash token alone, `/plugin:name` included when the plugin form matched. A skill that reads its arguments still gets them in the common case.

If even the token's line is over 500 characters, or the body file's path holds a `\r` or `\n`, the start fails before any file is written, and nothing is typed. The path needs only the sessions dir and the session id, so the function runs before any per-session file is written. This is a new `SessionError` variant whose text says the prompt's command line is unusable: the command name or the data folder's path is too long, or the path holds a line break. The API's existing mapping answers it with 500, so no new status is needed.

For example:

```
/fix-issue acme/widgets#7 -- before anything else, use the Read tool to read the full prompt in /var/lib/foundry/sessions/5f….prompt.md
```

The path is quoted as the factory quotes one: in POSIX single quotes when it holds whitespace or a quote, as it is otherwise. The builder moves that quoting out of `factory::with_body_path` into one helper both use, `claude::quote_path`. It is not `claude::shell_quote`, which always quotes. The finished line is still sent through `typed_prompt`. The function appends the quoted path itself. It does not use the factory's `{body}` placeholder, because the head is the person's text and may hold a `{body}` of its own, which must stay as written.

A pure function in `sessions/claude.rs` makes this choice and does no I/O. It takes the trimmed prompt and the body file's path. It returns either the prompt as it is, or the line and the body, or the too-long error. The host start uses it now, and the Vims manual-task launch uses it when P2e builds.

### The body file

On the host, the body file is `<sessions dir>/<session id>.prompt.md`, beside the session's settings file, curl config and given file. `Inner::start` writes it with `claude::write_new_private` (mode 0600) together with those files, before the terminal starts, and only for a plain session, that is, when `start` has no `FactoryLaunch`. A factory session's first message keeps its own body file, as today.

`remove_files` removes it with the other three, so a failed start (`discard`), a child's exit, and a session that adopt ends all remove it. Adopt's check for a finished or failed session whose files remain (`files` in `sessions/mod.rs`) counts the body file too, so a daemon that stopped part way through `remove_files` and left only the body file has it removed at the next start. `remove_orphan_given` becomes the orphan pass for both suffixes, `.given` and `.prompt.md`, so a daemon that stopped between writing the files and writing the first record leaves neither behind. A running session that adopt takes up keeps its body file. Its first prompt was either typed already or is lost with the old daemon (`FirstPrompt` holds it in memory only), and the file goes when the session ends.

Nothing on any command line carries the prompt, as #69 requires.

### Reading it without a prompt

The body file is outside the worktree. A factory session runs with `--dangerously-skip-permissions`. So does a plain session a person starts or resumes on a fleet machine ([session-permissions.md](session-permissions.md), SP10). A scheduled session does not, and its permission mode is the machine's (contract gap 4). If Claude Code asks before the read, a scheduled run sits at "waiting for you" with nobody there.

The line names the Read tool, because P2 check 6 saw a session read its body file with `cat`, and a Read rule does not cover a shell command. A plain session that has a body file always gets one allow rule in its settings file, `Read(//<path>)`, added to `permissions.allow` beside any other entries there and beside the hooks the settings already hold. Other pieces add permissions of their own (P6 adds an `Edit` rule, P5 adds `permissions.additionalDirectories`), so this piece adds exactly its one rule and assumes nothing about the rest. The leading `//` is Claude Code's form for an absolute path. On every plain start that has a prompt, before the pure function runs (it needs the path to measure the line), `Inner::start` creates the sessions dir privately if it is absent (a fresh daemon has none until its first write), resolves its symlinks, and joins `<session id>.prompt.md`. The file does not exist yet when the path is made, so the dir is resolved, not the file. The line is checked against the limits before any per-session file is written. The line names that same path, so the rule matches what the session reads. Claude Code reads these paths as gitignore patterns, so any `*`, `?`, `[`, `]` or `\` in the path is escaped with `\`. The rule names that one file and nothing else.

The rule stays whether or not a given machine would ask. On a machine that would not ask it does nothing, and one run on one machine cannot show that no machine asks. `settings_json` keeps its signature. A small function appends the rule to `permissions.allow` on the settings value, creating the key when it is absent and keeping any entry already there, on the plain branch of `Inner::start`, so `factory_settings_json` and a factory session's settings do not change.

A permission ask is a `Notification` whose `notification_type` is `permission_prompt`. The idle notice is a different type and does not count. If the contract run still sees an ask with the rule in place, the builder fixes the rule's path form until none comes, and records the form that works in `docs/claude-code-contract.md`.

### Vims

P2e's "Launch" section says a manual task's first prompt is loaded with `tmux load-buffer -` from standard input, then `paste-buffer -p` and Enter. That pastes the whole prompt, which is the same trap. This spec replaces that sentence with the following. A manual task's first prompt goes through the same pure function. When it returns a body, an exec keyed `prompt-body` writes the body to `<session folder>/prompt.md` from standard input, never as an argument, under P2e's key rules and its owner check. It runs after launch and before the `prompt` exec. Then, once `SessionStart` is in the journal as today, the `prompt` exec pastes the line and Enter. When there is a body, launch writes the same allow rule for that file into the hooks file before Claude Code starts. A short prompt gets no rule for a body file. The `kill` exec's script removes the file. P2e's key list gains `prompt-body`. No Vims code is in this piece.

### What a person sees

The terminal shows the short line, then Claude Code reading the file. On the board, `brief.rs` sets a session's title from its first prompt only when that prompt does not start with `/`. A long skill prompt now arrives as a slash command, so it sets no title, as a short skill prompt sets none today. The session's newest step and its trail, which the card and Peek show, hold the short line, cut to 120 characters by `brief::shown`, so the path may be cut off. Today they hold what `UserPromptSubmit` reports, which for a long paste is the `<pasted_content>` wrapper, collapsed to one line and cut the same way. Settings → Schedules still shows the first line of the stored prompt. Nothing under `web/src` changes.

## Risks

- **The skill acts before it reads the file.** The skill loads with the line as its arguments. A skill whose steps start at once might act on the head before it reads the body. The line tells it to read the file first, and the contract run checks that a fixture skill does. A skill that ignores its arguments entirely cannot be helped by any typed line.
- **Claude Code changes its paste threshold.** The one-line, 500-character limit leaves a wide margin. If Claude Code ever began to wrap the short line, the contract run's `UserPromptSubmit` check would fail.
- **Machine policy.** A matching ask rule in a machine's own settings can still require approval, and a matching deny rule can block the read. Both take precedence over the allow rule. The contract run records the version and mode it ran under, as the other contract rows do.

## Cut

One issue.

| Issue | Files | Blocked by |
|-------|-------|------------|
| fix: a long first prompt that starts with /skill still loads the skill | `crates/foundryd/src/sessions/claude.rs`, `crates/foundryd/src/sessions/mod.rs`, `crates/foundryd/src/sessions/factory.rs` (the shared path quoting), `crates/foundryd/src/sessions/tests.rs`, `crates/foundryd/tests/claude_contract.rs`, `crates/foundryd/tests/comment_baseline.txt`, `docs/claude-code-contract.md`, `docs/specs/P2e-vims-pool.md` | none |

`tests/no_comments.rs` fails when a file gains comments over its baseline, or loses some without the baseline being lowered. Moving the documented quoting out of `factory.rs` changes both counts. The builder keeps new code within the comment budget, then rewrites the baseline with `FOUNDRY_COMMENT_BASELINE=write`.

## Tests

Unit tests in `sessions/claude.rs` for the pure function:

- `/x` alone, `/x short args` and a 500-character one-line skill prompt are typed as they are;
- a 501-character one-line skill prompt, a two-line one and one with `\r\n` go through a file;
- `/x` then a tab then text, long, goes through a file;
- `/foundry:x` long goes through a file, and with a 201-character first line its head is `/foundry:x`;
- `/Users/tom/notes.md`, and `/` followed by text, both long, are typed as they are;
- a long prompt with no `/` is typed as it is;
- a first line of 200 characters is the head, and one of 201 leaves only the slash token;
- a 200-character first line with a path long enough to push the line past 500 leaves only the slash token;
- a slash token whose line is over 500 characters, and a body path holding `\n`, are the too-long error;
- a first line ended by a lone `\r` stops there;
- a `{body}` in the first line stays as written;
- a path with a space is quoted, and the line holds no `\n`;
- the body is the whole prompt, byte for byte, with multibyte text in it;
- the helper that adds the rule keeps an entry already in `permissions.allow`.

Session tests in `sessions/tests.rs`, except the restart and orphan cases, which go in `sessions/mod.rs`'s `adopt_tests` beside `a_given_file_no_session_record_names_is_removed_and_a_named_one_is_kept`:

- a plain session started with a long skill prompt types the line with the file's path, and the file holds the prompt with mode 0600;
- `permissions.allow` in the settings file contains the rule for that file's resolved path, exactly once, and the rule names only that file (no glob, no folder), with any `[` or `*` in the path escaped. The test does not check what else `permissions` holds;
- with no sessions dir at setup, the start still writes the body file and the rule;
- a plain session with a short prompt writes no body file and no `.prompt.md` rule;
- a slash token too long to fit fails the start with the new error, and writes no file;
- the body file is gone after the child exits and after a failed start;
- after a restart, a finished session with only its body file left has it removed, and a running session keeps its body file;
- a `.prompt.md` that no record names is removed by the orphan pass;
- a factory session's settings and first message are as they were.

A contract test in `tests/claude_contract.rs`, ignored unless `FOUNDRY_CONTRACT=1` as the others are. It starts a plain session through `Sessions::start_with`, so the real body file, rule and typed line are under test. Its `Config.claude` is the factory contract test's (`env`, the inherited `CLAUDE*` variables unset, a fresh `CLAUDE_CONFIG_DIR`) plus `--permission-mode default`. It passes no `--setting-sources`, as production passes none: the fresh config dir and the test's temporary worktree isolate user and project settings. System-managed policy can still apply. The fresh config dir's `.claude.json` holds `{"hasCompletedOnboarding":true}`. It records hooks by wrapping `sessions.router()`, as the factory contract test does. A fixture skill `x` has the frontmatter Claude Code needs (`name: x`, a description, and `disable-model-invocation: true`, so only the typed command can load it). Its body tells the session to do what its request asks and to put a first marker, which appears nowhere else, in its reply. It does not mention files: the typed line's own words must get the session to read the body, or the test proves nothing. The fixture is `.claude/skills/x/SKILL.md` in the test's worktree. Only the skill puts the first marker in the reply, so that marker proves `/x` loaded and no screen text is checked for it. The prompt is `/x` followed by 2,000 characters over 40 lines, and its last line asks for a second marker. The test checks:

- `UserPromptSubmit` reports the typed line exactly, with no `<pasted_content>`;
- a `PostToolUse` for the built-in `Read` tool on the body file's path comes, so a shell read does not pass. Both paths are compared after resolving symlinks: the harness's data dir is under `/tmp`, which is `/private/tmp` on macOS;
- no `Notification` of type `permission_prompt` comes before `Stop`;
- the reply holds both markers.

Since SP10, `start_with` also adds `--dangerously-skip-permissions`, so the third check no longer shows that a scheduled session reads the file unasked (`docs/claude-code-contract.md`, "The first prompt").

The builder runs it with `FOUNDRY_CONTRACT=1` before opening the PR and pastes the result into the PR. If the builder cannot run it, the PR says the run is owed, and the issue is not done until it has passed once.

`docs/claude-code-contract.md` gains one paragraph under "The first prompt" saying what this test checks, the Claude Code version it ran on, the allow rule's path form, and that no `permission_prompt` came.
