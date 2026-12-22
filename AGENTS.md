# Foundry

## Where to read

Find the row for the area your issue changes. Read its spec, and its area rules when the row names them. Read a plan only when your issue names one of that plan's tasks.

`docs/code-map.md` says where each crate, `foundryd` module and web area lives, and the order to build a feature that crosses the wire.

**Feature map:** `docs/feature-map/README.md` indexes every user-facing area. To find the code behind something a user sees, open that area's file: its `Source:` line names the entry files, and `Driving it` shows how to reproduce and prove the behaviour. To find the area a file belongs to, run `grep -l <path> docs/feature-map/*.md`. When your change alters a mapped behaviour, update the area file only with steps you drove on your own branch's build, after doctor showed the served path is your checkout (`docs/feature-map/launch.sh <your checkout> <run-dir>`). Otherwise name the area in your PR for follow-up. `launch.sh` repeats the setup in `web/e2e/global-setup.ts`: a change to one makes the same change to the other.

| Area | Code | What to build | Area rules | Plan |
|------|------|---------------|------------|------|
| Core: machines, sessions, terminals, sync and the web shell | `crates/foundryd/src/sessions/`, `crates/foundryd/src/sync/`, `crates/foundryd/src/store/`, `crates/foundryd/src/workspaces/`, `crates/foundryd/src/api/`, `crates/foundry-holder/`, `crates/foundry-proto/`, `web/src/` | `docs/specs/P1-core.md` | the "Global constraints" of `docs/specs/P1-core-plan.md` | `docs/specs/P1-core-plan.md` |
| Factory | `crates/foundryd/src/factory/` | `docs/specs/P2-factory.md`; for its GitHub reads, `docs/specs/P2d-issue-cache.md` | the "Global constraints" of `docs/specs/P2-factory-plan.md` | `docs/specs/P2-factory-plan.md` |
| Vims | `crates/foundryd/src/factory/vims/` | `docs/specs/P2c-vims-host.md`, `docs/specs/P2e-vims-pool.md`, `docs/specs/P2f-overflow.md` | the "Global constraints" of `docs/specs/P2e-vims-pool-plan.md` | `docs/specs/P2e-vims-pool-plan.md` |
| Pool pressure | `crates/foundryd/src/factory/pressure.rs`, `crates/foundryd/src/gateway.rs`, `Pass::claims` in `crates/foundryd/src/factory/pass.rs` | `docs/specs/pool-pressure.md` | the "Global constraints" of `docs/specs/P2-factory-plan.md` and of `docs/specs/pool-pressure-plan.md` | `docs/specs/pool-pressure-plan.md` |
| CI as the gate | `crates/foundryd/src/factory/gate.rs`, `crates/foundryd/src/factory/config.rs`, `.github/workflows/check.yml`, `.dw/config.yml` | `docs/specs/ci-gate.md` | none | none |
| Settings and the coordinator | `crates/foundryd/src/coordinator.rs`, `crates/foundryd/src/join.rs`, `crates/foundry-proto/src/settings.rs`, `web/src/SettingsPage.tsx` | `docs/specs/P3-settings.md` | the "Global constraints" of `docs/specs/P3-settings-plan.md` | `docs/specs/P3-settings-plan.md` |
| Scheduled tasks | `crates/foundryd/src/schedule.rs`, `crates/foundryd/src/api/schedules.rs`, `web/src/SettingsSchedules.tsx` | `docs/specs/P4-schedules.md` (its Cut section names each issue's files) | none | none |
| Skills and lessons | `crates/foundryd/src/skills/`, `crates/foundryd/src/api/skills.rs`, `crates/foundryd/src/api/lessons.rs`, `web/src/SettingsSkills.tsx` | `docs/specs/machine-skills.md`; then `docs/specs/long-skill-prompts.md`, `docs/specs/P5-skills.md` and `docs/specs/P6-skill-lessons.md` as machine-skills amends them | none | none |
| Updates | `crates/foundryd/src/update.rs`, `web/src/UpdateChecklist.tsx` | `docs/specs/manual-updates.md` | none | none |

## Invariants

- One binary per machine, with no runtime to install. No Node on any machine at run time. A machine that reviews (`review: true`) is the exception: it runs review-gate from its checkout with Python 3.11 or later, outside the binary (`docs/specs/P2b-review-stage.md`, R6).
- The daemon binds only to the machine's Tailscale address and to localhost.
- A session on a fleet machine is a terminal a person can open, never a headless agent. Its state comes from Claude Code's hooks, never from reading the screen, and every model call it makes goes through the gateway when the machine has one (`ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` are set on the session), and on the account its start chose ([ai-accounts.md](docs/specs/ai-accounts.md)) when the machine has no gateway. A run on Vims is the one exception (`docs/specs/P2c-vims-host.md`, V2). The `claude` processes review-gate starts are its reviewers, not sessions (`docs/specs/P2b-review-stage.md`, R8). The review session that watches a `review_gate` round is a P1 session in the gate workspace (`docs/specs/gate-session.md`, G1) that starts with `--tools Read` and `--setting-sources ""` (`docs/specs/P2b-review-stage.md`, R7). The arbiter session is a P1 session in its own workspace that starts with `--tools Read,Grep,Glob` and `--setting-sources ""` on the `fable` model (`docs/specs/arbiter.md`, A3). The director session is a P1 session in its own workspace that starts with `--tools Read,Grep,Glob` and `--setting-sources ""` on the `fable` model (`docs/specs/director.md`, D3). A council seat is a P1 session that starts with `--tools Read,Grep,Glob` and `--setting-sources ""`, holds no GitHub token, and whose Read, Grep and Glob the daemon's `PreToolUse` check confines to its workspace and its own message files, refusing when the daemon does not answer (`docs/specs/council.md`, CN2).
- No factory setup terminal gets a GitHub token. A review round's token travels in the worker's review start call, lives only in the worker's memory and its `prepare` and `post` steps (`prepare` is the step that runs `pr-state`); for a council review it is also read by the coordinator to post the council's record (`docs/specs/council.md`, CN7), and never reaches the review session, a marker, a record, a log line or an error (`docs/specs/P2b-review-stage.md`, R7). The director's token is read only for the Director login the project's fleet setting names, and is held on every machine that can coordinate. The coordinator's post step reads it to post an answer or a retry. For a ruling it travels the same way as a review round's and lives only in the worker's post step (`docs/specs/arbiter.md`, A12). It never reaches a session (`docs/specs/director.md`, D10).
- A machine writes only its own records. A receiver accepts a record only from its owner, and only when its version is newer.
- A new wire field is `#[serde(default)]` on the Rust side, skipped when empty, and optional on the TypeScript side. A record, message or settings copy written before the change still parses, and so does one from a later build.
- A protocol is named by its `*_SINCE` constant in specs, plans, code and tests, never by its number. The change that adds a constant sets it to `PROTOCOL + 1` as `main` has it on the day it is built, and raises `PROTOCOL` to it.
- Web copy follows the spec's wording exactly where the spec quotes it.
- On a case-insensitive disk `./Settings` and `./settings` are one file, so no web file pairs a `.tsx` and a `.ts` whose names differ only in case.

## Rules for a build

- Tests first. No production change without a failing test before it.
- The gate:
  - When your launch prompt says "Do not run `factory.gate`" (`docs/specs/gate-session.md`, G2 and G3): do not run `factory.gate` locally; the suite runs once outside the build session, in CI or in the factory's setup terminal. Run the targeted tests covering the criteria and files you implemented or changed. They pass before you push.
  - Otherwise, from the repo root, run every command under `factory.provision` in `.dw/config.yml`, then every command under `factory.gate`, in order. It passes before you report.
- While iterating, run only the tests you are changing; when your launch prompt does not say "Do not run `factory.gate`", the gate still runs in full before you report:
  - one Rust test or group, `cargo nextest run -p <crate> -E 'test(<name>)'`;
  - every Rust test except the fleet tests, which start three daemons each, `cargo nextest run --workspace --locked -E 'not binary(fleet)'` (only when your launch prompt does not say "Do not run `factory.gate`");
  - one web test file, `(cd web && npx vitest run src/<File>.test.tsx)`.
- Regenerate a generated file in the change that makes it stale:
  - `web/src/generated/wire.ts`, after changing a `foundry-proto` type the web reads, with `FOUNDRY_BLESS=1 cargo nextest run -p foundry-proto wire_ts`;
  - `web/src/generated/limits.ts`, after changing `crates/foundryd/src/web_limits.rs`, with `FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_limits`;
  - `web/src/generated/rest.ts`, after changing a response type `crates/foundryd/src/web_types.rs` lists, with `FOUNDRY_BLESS=1 cargo nextest run -p foundryd web_types`;
  - `crates/foundryd/tests/comment_baseline.txt`, after removing a Rust comment, with `FOUNDRY_COMMENT_BASELINE=write cargo test -p foundryd --test no_comments`, which also resolves a merge conflict in the baseline when run again on the rebased branch.
- Before changing a file, list the ADRs that govern it with `grep -l '<path>' docs/adr/*.md`, where `<path>` is the file's path from the repo root, and read each.
- Edit only the files your issue names. Other modules are built by other issues at the same time. If you need something from a module that is still a stub, stop and ask on the issue. `crates/foundryd/tests/comment_baseline.txt` may always change. A change that adds a field, a variant or a prop also fixes every full literal, exhaustive match and pass-through the compiler or type check then breaks, in any file, and the pull request names each. When another open issue edits the same file, stay inside the function or block your issue names, and add your tests in a `mod` block named for your issue's subject, not at the end of a shared test module.
- The scaffold declares every dependency. Add one only when nothing declared does the job, and say so in the pull request.
- No test spends model calls or Vims credit, except the contract tests. They are `#[ignore]` and run only by hand: the ones against Claude Code, in `crates/foundryd/tests/claude_contract.rs`, with `FOUNDRY_CONTRACT=1`; the ones against Vims, in `crates/foundryd/tests/vims_contract.rs`, with `FOUNDRY_VIMS_CONTRACT=1`, `FOUNDRY_VIMS_TEMPLATE` and `FOUNDRY_VIMS_TOKEN`. Both Vims tests spend credit, and `claude_code_launched_in_tmux_is_attached_and_its_hook_line_read` also spends one model call. A change that adds a contract test runs it before opening its pull request and pastes the result. If it cannot, the pull request says the run is owed and uses `Refs #N`, not `Closes #N`.
- Nothing orders records by wall-clock time. Use the record's version.
- Secrets never reach a log line, an error message, a record or an API response.
- No `unsafe` block without a `// SAFETY:` comment.
- No other comments: no `//`, `/* */`, doc comments or JSDoc (`docs/adr/0001-no-code-comments.md`). The ADR exempts what a tool reads: ESLint directives (`eslint-…`, `/* eslint … */`, `/* global … */`), `@ts-expect-error` and the other `@ts-` directives, `@vitest-environment`, `/// <reference>`, and the fence and code of a `compile_fail` doctest. An ADR's `## Code` list names files and symbols that exist; `no_comments` checks it. A decision goes in an ADR in `docs/adr/`, a workaround gets an issue. Removing commented Rust lowers the baseline in the same commit: `FOUNDRY_COMMENT_BASELINE=write cargo test -p foundryd --test no_comments`.
- Commits and pull requests contain the change only: no co-author trailers and no tool bylines.
