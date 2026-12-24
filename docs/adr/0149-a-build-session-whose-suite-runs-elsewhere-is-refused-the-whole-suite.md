# 149. A build session whose suite runs elsewhere is refused the whole suite, as guidance and not as a bound

Status: accepted, 2026-12-23

## Context

With `review` on, the factory runs the suite once, outside the build session (G2 and G3 of [gate-session.md](../specs/gate-session.md)), and the launch message says "Do not run `factory.gate`". The message was the only thing that said so. The build of #2145 started the whole Rust suite ten times, at 23 to 36 minutes each, while CI ran the same suite.

A factory session's tool calls already go through the daemon's `PreToolUse` check ([ADR 0143](0143-a-factory-sessions-tool-calls-are-checked-against-roots-kept-in-its-folder.md)), which allowed every Bash command. A factory session may not write its checkout's `.claude/settings.json`, and the rule depends on the project's `review` setting, so a hook in the repository could not hold it.

## Decision

- **The daemon refuses the command, in the check it already has.** A Bash command that runs `cargo nextest run` or `cargo test` with nothing that narrows it or stops it running tests is denied, with or without `--workspace` or `--all`. The reason says what to run instead. Nothing of the command runs, and the refusal ends no session, marks no run stuck and spends no retry.
- **What narrows is a closed list**: a filter expression, a package, or a test name given as a plain argument before `--`. `--no-run`, `--doc` and `--help` stop it running the suite. A partition, a thread count and `--lib` do not narrow, because the sessions that ran the suite ran every partition of it. A filter that only excludes passes.
- **A run that names no member counts as the whole suite.** At the root of a workspace with no root package, Cargo runs every member when none is named, so leaving out `--workspace` changes nothing. Without `--workspace`, a named test, binary, example or bench target narrows the run too; beside `--workspace` or `--all` it does not. The check reads the command alone and looks up no path, so it cannot tell the workspace root from one crate. A manifest path or a folder given with `-C` therefore never narrows, and neither does running inside one crate's folder: each is refused, and `-p <crate>` runs the same tests.
- **The command is read as a shell would split it, not searched for text.** Quotes, comments and heredoc bodies are data, so a commit message that quotes the command is allowed. Separators, loops, substitutions and wrappers such as `nohup`, `time` and `env A=b` are seen through, so the same command inside them is refused.
- **It guides an honest session and is not a security bound.** A suite started from a script file the session wrote is not caught, nor is one handed to `eval` or to a shell through a heredoc. The sandbox is the bound, and it does not depend on this rule.
- **The coordinator says where the suite runs.** The start and the resume call carry `suite_elsewhere`, set from the project's `review` setting, for a first start, a resume and a feedback round. A worker below `SUITE_ELSEWHERE_SINCE`, or one whose protocol is not known, is sent the call without it, since an older worker refuses a start with a field it does not know. That worker starts the session as before.
- **The fact is kept in `reach.json`**, beside the roots, so the refusal holds across a daemon restart. A file written before the field existed reads as `false` and refuses nothing new.

## Consequences

- A session that wants the whole suite is told no each time, and narrows. One that insists can still get past the rule, and pays the suite's time.
- Only Cargo is known. Another project's runner, such as Vitest or Artisan, is not refused.
- A new way to narrow a run needs a change to the list.
- A project with `review` off, a gate session, a session a person started and a setup terminal are not touched. A run on Vims makes no `PreToolUse` call to a daemon, so its session is not refused either.
- A session started before a change of the `review` setting keeps what it was started with.

## Code

- `crates/foundryd/src/sessions/whole_suite.rs`: `runs_it`, `REFUSED`
- `crates/foundryd/src/sessions/hooks.rs`: `tool_decision`
- `crates/foundryd/src/sessions/claude.rs`: `Reach`
- `crates/foundryd/src/factory/runs/mod.rs`: `suite_elsewhere`
- `crates/foundryd/src/factory/fleet.rs`: `start_request`
- `crates/foundry-proto/src/messages.rs`: `SUITE_ELSEWHERE_SINCE`
