# 161. A rule two modules share has one owner

Status: accepted, 2026-12-26

## Context

Six small rules were each written out in several modules:

- The machine that runs an arbiter or a Director job says why it failed with a code, such as `timed-out`. The coordinator read the code. Each side spelled the codes as its own strings.
- A machine is given up on after 5 minutes away while it holds a gate, a review, a ruling, a Director draft or a Release Manager, and after 15 minutes while it holds a build. Nineteen places compared a time with one of the two limits.
- Bytes were written as hex by seven functions and read back by three.
- The owner was cut from an `owner/name` repo in six places.
- A read that met nothing, or a link, was recognised in two.
- Eleven web stores each kept their own set of listeners.

A change to one copy would leave the others as they were, and no test would say so.

## Decision

- `factory/job_failure.rs` names each failure and its code. The code is on the wire and in a result file, so it never changes. A code this build does not know, from a newer machine, reads as no failure it can name: a ruling is then lost with its worker, and a Director draft ends with no answer, as before.
- `gate::is_gone` judges the 5 minutes and `progress::is_lost` the 15. Only their files name the limits, and `resume.rs`, which gives a failing turn the same 15 minutes.
- `foundry_proto::hex` writes hex for every module and reads it back. It takes either case and writes lowercase. Two readers stay apart because they refuse upper case: a lesson id (`crates/foundry-proto/src/ids.rs`) and the release key (`crates/foundryd/src/update.rs`), which is also read at compile time.
- `factory::repo_owner` cuts the owner. A repo with no `/` is its own owner, as before. The GitHub App's own check keeps its cut, because it reaches no such repo.
- `plain_file::is_missing_or_a_link` is also asked by the look for links in the credential folders.
- `web/src/listeners.ts` keeps who listens to a store. A store that also watches the browser asks it whether anyone listens.
- `crates/foundryd/tests/module_graph.rs` and the `one-rule-owners` lint fail when a copy, as it was spelled before, comes back. The Rust test reads `crates/foundryd/src`, and for hex writers also `crates/foundry-proto/src`.

## Code

- `crates/foundryd/src/factory/job_failure.rs`: `JobFailure`
- `crates/foundryd/src/factory/gate.rs`: `is_gone`, `GONE_MINUTES`
- `crates/foundryd/src/factory/runs/progress.rs`: `is_lost`
- `crates/foundry-proto/src/hex.rs`: `encode`, `decode`
- `crates/foundryd/src/factory/mod.rs`: `repo_owner`
- `crates/foundryd/src/plain_file.rs`: `is_missing_or_a_link`
- `web/src/listeners.ts`: `createListeners`
- `crates/foundryd/tests/module_graph.rs`: `rules_shared_by_modules`
- `web/eslint/one-rule-owners.js`: `isListener`
