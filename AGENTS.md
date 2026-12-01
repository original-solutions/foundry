# Foundry

Read `docs/specs/P1-core.md` (what to build) and `docs/specs/P1-core-plan.md` (how it is cut) before changing code. For the factory, read `docs/specs/P2-factory.md` (what to build) and `docs/specs/P2-factory-plan.md` (how it is cut) beside them. For the factory's GitHub reads, read `docs/specs/P2d-issue-cache.md` beside those. For Settings, read `docs/specs/P3-settings.md` (what to build) and `docs/specs/P3-settings-plan.md` (how it is cut) beside those. For scheduled tasks, read `docs/specs/P4-schedules.md`; its Cut section names each issue's files. For skills, read `docs/specs/long-skill-prompts.md`, `docs/specs/P5-skills.md` and `docs/specs/P6-skill-lessons.md` (what to build) and `docs/specs/skills-plan.md` (how it is cut). Each plan's "Global constraints" apply to every change it covers.

## Rules for a build

- Tests first. No production change without a failing test before it.
- The gate, run from the repo root after `npm --prefix web ci && npm --prefix web run build` and `cargo install cargo-nextest --version 0.9.151 --locked`:
  `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo nextest run --workspace --locked`, `cargo test --workspace --doc --locked`, `npm --prefix web run check`.
- Edit only the files your issue names. Other modules are built by other issues at the same time. If you need something from a module that is still a stub, stop and ask on the issue.
- The scaffold declares every dependency. Add one only when nothing declared does the job, and say so in the pull request.
- No test spends model calls or Vims credit, except the contract tests. They are `#[ignore]` and run only by hand: the ones against Claude Code, in `crates/foundryd/tests/claude_contract.rs`, with `FOUNDRY_CONTRACT=1`; the ones against Vims, in `crates/foundryd/tests/vims_contract.rs`, with `FOUNDRY_VIMS_CONTRACT=1`, `FOUNDRY_VIMS_TEMPLATE` and `FOUNDRY_VIMS_TOKEN`. Both Vims tests spend credit, and `claude_code_launched_in_tmux_is_attached_and_its_hook_line_read` also spends one model call.
- Nothing orders records by wall-clock time. Use the record's version.
- Secrets never reach a log line, an error message or an API response.
- No `unsafe` block without a `// SAFETY:` comment.
- No other comments: no `//`, `/* */`, doc comments or JSDoc (`docs/adr/0001-no-code-comments.md`). The ADR exempts what a tool reads: ESLint directives (`eslint-…`, `/* eslint … */`, `/* global … */`), `@ts-expect-error` and the other `@ts-` directives, `@vitest-environment`, `/// <reference>`, and the fence and code of a `compile_fail` doctest. An ADR's `## Code` list names files and symbols that exist; `no_comments` checks it. A decision goes in an ADR in `docs/adr/`, a workaround gets an issue. Removing commented Rust lowers the baseline in the same commit: `FOUNDRY_COMMENT_BASELINE=write cargo test -p foundryd --test no_comments`.
- Commits and pull requests contain the change only: no co-author trailers and no tool bylines.
