# 1. Code carries no comments

Status: accepted, 2026-12-01

## Context

Foundry's Rust and TypeScript held about 27,000 comment lines, close to one line in ten. Most were one of three things:

- A restatement of the code beside it.
- A description of code that has since changed, so it misleads.
- An excuse. "Ported from the runner", "keep in sync with", "for now" let a workaround through review, and the next change copied the workaround because the comment made it look intended.

The few that mattered recorded a decision nobody could recover from the code. Those sat in the one place a reader skims past and a refactor deletes.

## Decision

Source files in `crates/` and `web/` carry no comments: no `//`, no `/* */`, no `///` or `//!` doc comments, no JSDoc.

- A decision goes in an ADR in this folder. The ADR names the files and functions it governs.
- A workaround gets an issue on the tracker, not a comment that excuses it.
- Everything else is said by a name, a type or a test, or not at all.

Exempt, because a tool reads them:

- `// SAFETY:` on an `unsafe` block. Clippy's `undocumented_unsafe_blocks` requires it.
- ESLint and TypeScript directives (`eslint-disable…`, `@ts-expect-error`), `@vitest-environment` and `/// <reference>`.

## Enforcement

The existing comments go away over several passes, so the check only tightens:

- Rust: `crates/foundryd/tests/no_comments.rs` counts comment lines in every `.rs` file under `crates/` and compares each file to `crates/foundryd/tests/comment_baseline.txt`. A file over its count fails. A file under its count also fails until the baseline is lowered with `FOUNDRY_COMMENT_BASELINE=write cargo test -p foundryd --test no_comments`, so a deleted comment cannot come back.
- TypeScript: the `foundry/no-comments` rule in `web/eslint/no-comments.js`, with ESLint's bulk suppressions in `web/eslint-suppressions.json` holding the existing ones per file. A new comment fails `npm --prefix web run check`. A suppression nothing uses also fails it, until `npx eslint . --prune-suppressions` (run in `web/`) lowers the count.

Both run inside the gate, so no gate command changed.

## Consequences

- `cargo doc` output is close to empty. Nothing publishes Foundry's rustdoc, and the specs in `docs/specs/` are the API description.
- The doc tests go with the doc comments. Each one's behaviour must be held by a unit test first.
- A change that removes code with comments in it also lowers the baseline in the same commit.
- `/delete-comment` (in the skills hub) runs the sorting pass on a module: tautologies and stale comments are deleted, excuses become issues, decisions become ADRs here.
