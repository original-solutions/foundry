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

- A `// SAFETY:` comment, with the `//` lines that continue it, when the code on the line directly below it uses the `unsafe` keyword. Clippy's `undocumented_unsafe_blocks` requires it.
- The comments ESLint reads as directives (`eslint-disable…`, `/* eslint … */`, `/* global … */`), TypeScript's `@ts-expect-error`, `@ts-ignore`, `@ts-nocheck` and `@ts-check`, `@vitest-environment` and `/// <reference>`.
- A `compile_fail` doctest in a `///` or `//!` comment: its fence and the code inside it. `rustdoc` runs it, and no unit test can show that code fails to compile. Three hold one today: the one on `RunId` in `crates/foundry-proto/src/factory.rs` proves code outside the module cannot build a `RunId` without the repo check, the one on `Commenting` in `crates/foundryd/src/factory/github/mod.rs` proves a tracker built without a hider cannot post, and the one on `Sending` in `crates/foundryd/src/factory/runs/directing.rs` proves code outside the tests cannot build a second set of sends in flight beside `Sending::process()`. The prose around a doctest counts like any other comment.

## Enforcement

The existing comments go away over several passes, so the check only tightens:

- Rust: `crates/foundryd/tests/no_comments.rs` counts comment lines in every `.rs` file under `crates/` and compares each file to `crates/foundryd/tests/comment_baseline.txt`. A file over its count fails. A file under its count also fails until the baseline is lowered with `FOUNDRY_COMMENT_BASELINE=write cargo test -p foundryd --test no_comments`, so a deleted comment cannot come back. That command refuses while any file is over its count, so it only lowers the baseline or drops entries.
- ADRs: the same test fails when an ADR's `## Code` list names a file that is gone, or a symbol whose names are no longer words in that file's code, so a decision is moved with the code it governs. It does not check which type holds a member: `RunId::is_valid` still passes if `is_valid` moves to another type in the same file.
- Web: `web/` holds no comments, so `npm --prefix web run check` fails on any new one. The `foundry/no-comments` rule in `web/eslint/no-comments.js` covers every `.ts`, `.tsx`, `.js`, `.mjs` and `.cjs` file, and `web/eslint/no-comments.test.ts` covers every `.css` and `.html` file. `no-empty` allows an empty `catch`, which would otherwise need a comment to pass.

Both run inside the gate, so no gate command changed.

## Consequences

- `cargo doc` output is close to empty. Nothing publishes Foundry's rustdoc, and the specs in `docs/specs/` are the API description.
- The doc tests go with the doc comments, except a `compile_fail` one, which only a doc comment can hold. Each other one's behaviour must be held by a unit test first.
- A change that removes code with comments in it also lowers the baseline in the same commit.
- `/delete-comment` (in the skills hub) runs the sorting pass on a module: tautologies and stale comments are deleted, excuses become issues, decisions become ADRs here.
