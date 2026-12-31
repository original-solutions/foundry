# Splitting foundryd into crates

Product: Foundry. A change to how `foundryd` is built, not to what it does.

Status: draft 2026-12-30. See [docs/specs/README.md](README.md) for build status.

## Why

`crates/foundryd/src` is one crate of 716,230 lines. About 190,000 are product code and the rest are unit tests. Rust compiles a crate as a whole, so a one-line change in `coordinator.rs` recompiles every module and all of their unit tests into one 429 MB test binary. `cargo nextest run -p foundryd` then relinks the integration-test binaries too. There are 15 of them today.

The modules already form layers. `crates/foundryd/tests/module_graph.rs` fails when two product modules import each other, directly or through others. What is missing is a build boundary that cargo can see.

## Goal

An edit to one area recompiles that area's crate and the crates that depend on it. Nothing below it is rebuilt.

Exit criterion: on the worker and by the method in [Today's cost and the target](#todays-cost-and-the-target), after a one-line change in the coordinator, the build part of rerunning the coordinator's tests takes 10 seconds or less, and the whole command takes 80 seconds or less. Today they take about 30 and 105 seconds.

## Scope

In:

- Five new library crates, and `foundryd` as the binary on top of them.
- Moving the unit tests that name a module above their own crate.
- The checks, CI job lists and release script that name a path or a package the split changes.

Out:

- Any change to behaviour, the API, the peer protocol, the store or the release files.
- A second binary or process. See [One binary per machine](#one-binary-per-machine).
- Making the tests themselves faster. The coordinator's 730 tests take about 71 seconds after the build, and the split does not change that.
- Splitting the factory. `foundry-factory` keeps 401,448 lines, so an edit to it still builds a large test binary. It is the obvious next split, but its modules need their own layering first.
- Dropping the `macos_check` cfg of ADR 0163. The split may make it unnecessary, since `macos-check` could then leave out whole crates. Decide that from its memory use after issue I.

## Decisions

| # | Question | Decision |
|---|---|---|
| C1 | How many crates | Six: five new ones and `foundryd`. Nine was tried on paper, with the bottom crate cut in three and attention apart from the API. It has no cycle either, but it does not shorten a coordinator, session, factory or API edit, and it leaves more tests to move |
| C2 | Where the lines fall | At edges the product code already respects. No trait is added to break an edge, and no product code moves to another module, with one exception: `impl Source for Login` goes from `attention.rs` to `sessions/account_choice.rs`, because Rust refuses an impl whose trait and type are both in other crates |
| C3 | Old paths | `foundryd` re-exports each moved module (`pub use foundry_core::store;`), and each new crate imports the modules below it at its root. `crate::store::…` in product code and `foundryd::store::…` in the integration tests keep working, so a move does not rewrite every `use` line |
| C4 | A test that names a higher module | It moves up, to the crate of the highest module it names. A dev-dependency on the higher crate was rejected: cargo accepts that loop, but builds the lower crate twice, and the two copies' types do not match |
| C5 | Test helpers other crates use | A `testing` feature on the crate that owns them, turned on only under `[dev-dependencies]`. `foundry-proto` does this today with `fixtures`. A separate helper crate was rejected: helpers such as `MemorySecrets` and `FakeVims` reach private fields |
| C6 | Order | From the bottom up. A crate cannot leave `foundryd` while it depends on a module still in it |
| C7 | Crate names | `foundry-core`, `foundry-sessions`, `foundry-factory`, `foundry-coordinator`, `foundry-api`, next to today's `foundry-proto` and `foundry-holder` |

## The crates

Module names are those `crates/foundryd/src/lib.rs` declares today. Lines are those under `src/` and include unit tests.

| Crate | Modules | Lines | Depends on |
|---|---|---|---|
| `foundry-core` | `accounts`, `antigravity`, `base64`, `claude_auth`, `cli_install`, `cli_version`, `clock`, `codex_auth`, `file_stamp`, `gateway`, `git_auth`, `github_http`, `grok_auth`, `home`, `join`, `lessons`, `link_walk`, `lister`, `lock`, `machine`, `placement`, `plain_file`, `private_folder`, `process`, `raise`, `redraw`, `removal`, `sandbox`, `schedule`, `secrets`, `session_keys`, `sign_in_terminal`, `skills`, `status`, `store`, `sync`, `tail`, `tailscale`, `terminals`, `update`, `usage`, `wall`, and the test helpers `test_env`, `test_holder`, `test_log` | 84,760 | none of the five |
| `foundry-sessions` | `cli_update`, `codex_models`, `sessions`, `workspaces` | 94,494 | `foundry-core` |
| `foundry-factory` | `factory`, `github_sign_in` | 401,448 | `foundry-core`, `foundry-sessions` |
| `foundry-coordinator` | `coordinator` | 24,036 | `foundry-core`, `foundry-sessions`, `foundry-factory` |
| `foundry-api` | `api`, `attention`, `digest` | 94,477 | `foundry-core`, `foundry-sessions`, `foundry-factory`, `foundry-coordinator` |
| `foundryd` | `daemon`, `dashboard`, `service`, `storage`, `web_gate_steps`, `web_limits`, `web_types`, `main.rs` with the `workspaces/review.rs` it includes, the integration tests and the `perf_bench` example | 17,015 | all five |

Any of the six may also use `foundry-proto` and `foundry-holder`, which depend on none of them.

### The direction of every dependency

Each row lists every crate-to-crate edge in the product code and the modules that make it. An edge only ever points to a crate higher in the table above, so there is no cycle.

| From | To | Made by |
|---|---|---|
| `foundry-sessions` | `foundry-core` | all four modules |
| `foundry-factory` | `foundry-core` | both modules |
| `foundry-factory` | `foundry-sessions` | `factory` uses `cli_update`, `codex_models`, `sessions`, `workspaces` |
| `foundry-coordinator` | `foundry-core` | `coordinator` |
| `foundry-coordinator` | `foundry-sessions` | `coordinator` uses `workspaces` |
| `foundry-coordinator` | `foundry-factory` | `coordinator` uses `factory` |
| `foundry-api` | `foundry-core` | all three modules |
| `foundry-api` | `foundry-sessions` | `api` uses `cli_update`, `sessions`, `workspaces`; `attention` uses `sessions` |
| `foundry-api` | `foundry-factory` | `api` uses `factory`, `github_sign_in`; `attention` and `digest` use `factory` |
| `foundry-api` | `foundry-coordinator` | all three modules use `coordinator` |
| `foundryd` | `foundry-core` | `daemon`, `dashboard`, `service`, `storage`, `main.rs` |
| `foundryd` | `foundry-sessions` | `daemon` uses `cli_update`, `sessions`, `workspaces`; `storage` uses `workspaces`; `main.rs` uses `sessions` and `workspaces` |
| `foundryd` | `foundry-factory` | `daemon` uses `factory`, `github_sign_in`; `main.rs` uses `factory` |
| `foundryd` | `foundry-coordinator` | `daemon` uses `coordinator` |
| `foundryd` | `foundry-api` | `daemon` uses `api`, `attention`, `digest` |

These edges come from a scan of every `crate::` and `super::` path outside `#[cfg(test)]` at commit 38107ae2a. After the split cargo enforces them: it refuses a loop between crates.

### What an edit rebuilds

| Edit in | For that crate's own tests | For the `foundryd` binary, also |
|---|---|---|
| `foundry-core` | `foundry-core` | every other crate, as today |
| `foundry-sessions` | `foundry-sessions` | factory, coordinator, api, `foundryd` |
| `foundry-factory` | `foundry-factory` | coordinator, api, `foundryd` |
| `foundry-coordinator` | `foundry-coordinator` | api, `foundryd` |
| `foundry-api` | `foundry-api` | `foundryd` |

A crate built as a dependency is built without its unit tests. A coordinator edit therefore stops compiling the other areas' tests, which are most of the 716,230 lines.

## Today's cost and the target

Measured on 2026-12-30 at commit 38107ae2a on one Foundry worker: Apple M4 Pro, 12 CPUs, 24 GB, macOS, with other sessions running (load average 8 to 11). The profile is the default `test` one, with incremental builds on and a warm `target/`.

The change was to the text of `const STEP` in `crates/foundryd/src/coordinator.rs`. The command was the one below with `--no-fail-fast` added, because three of the 730 tests failed: they make a folder in `/tmp`, which the measuring session's sandbox refuses. Without the flag nextest would have stopped early.

```bash
cargo nextest run -p foundryd --lib -E 'test(coordinator::)'
```

| What ran | Time |
|---|---|
| The command after the one-line change | 104.9 s: 30.1 s to build, 70.8 s of tests, the rest nextest's start |
| The build part alone, two more one-line changes | 42.0 s and 31.4 s |
| The command with nothing changed | 0.24 s to build, 71.1 s of tests |
| The library's tests, the binary and all 15 integration-test binaries built after the change, none run | 53.8 s |
| `cargo build -p foundryd --lib --tests` from an empty `target/` | 222 s |

After the split the same tests run with:

```bash
cargo nextest run -p foundry-coordinator --lib -E 'test(coordinator::)'
```

The module keeps its name inside the crate, so the filter still matches.

| Part | Today | Expected after | Where the number comes from |
|---|---|---|---|
| Build | 30 to 42 s | 5 to 7 s | `foundry-proto` stands in for the new crate: 24,232 lines against 24,036. Its unit tests rebuild in 4.2 s after a one-line change. Linking against all the code below adds up to 2.1 s, the time to rebuild `tests/cli.rs` against the whole library |
| Tests | 71 s | 71 s | Nothing in the split changes them. They mostly wait on timers and child processes |
| Whole command | about 105 s | 75 to 80 s | The sum, with nextest's start |

The expected numbers are estimates until issue H measures them. The build gets about five times faster, but the whole loop only about a quarter shorter, because the tests are now the larger part. A person who runs one coordinator test instead of all 730 gets nearly the whole gain.

## How it works

### Moving a module

A move is `git mv` of the module's files to `crates/<crate>/src/`, at the same depth, plus the edits that make it compile:

- `foundryd` and the crates between re-export or import the module (C3).
- An item marked `pub(crate)` that another crate now uses becomes `pub`. Only those change, and the ones [the API's daemon tests](#tests-that-reach-up) use. `cli_version`, `codex_models`, `link_walk`, `private_folder` and `tail` are private modules today and become `pub mod`.
- `attention.rs` implements `raise::Source` for `sessions::account_choice::Login`. Once `raise` is in `foundry-core` and `Login` in `foundry-sessions`, that impl does not compile in `foundry-api` (E0117). Issue E moves it next to `Login`. It uses only `raise` and `claude_auth`, both in `foundry-core`. It is the only such impl in the product code.
- A `macro_rules!` macro that crosses a crate line gets `#[macro_export]`, and its own module re-exports it with `pub use`, so callers keep the module path, as in `crate::skills::hub_not_reached!()`. A macro its body calls is written `$crate::…`. Five macros cross:

  | Macro | Declared in | Used from |
  |---|---|---|
  | `hub_not_reached` | `skills/deliver.rs` | `factory` |
  | `install_there` | `skills/deliver.rs` | `factory` |
  | `factory_build_install` | `skills/hub.rs` | `factory`, where `install_there` expands to it |
  | `github_web` | `git_auth.rs` | `factory`, where `factory_build_install` expands to it |
  | `forward_tracker` | `factory/github/mod.rs` | the API's tests |

  They stay macros: the factory calls the first two inside `concat!`, which takes no constant.
- `workspaces/review.rs` stays in `foundryd`. Only `main.rs` includes it, by `#[path]`, and it already names the library from outside.
- `tests/daemon.rs` and `tests/fleet/main.rs` include `src/test_env.rs` by `#[path]`. That path follows the file to `foundry-core`.
- `include_str!` and `CARGO_MANIFEST_DIR` paths are corrected where they pointed inside `crates/foundryd`. Paths to the repo root keep working, since the depth is the same. Fixtures that integration tests also read stay in `crates/foundryd/tests/fixtures/`.
- `crates/foundryd/build.rs` and the embedded web page go with `api/assets.rs` to `foundry-api`.
- Each new `Cargo.toml` takes the workspace's version, edition and lints, and lists only the dependencies its code uses.

The default log level applies to every crate, so logs keep the same lines. Their target changes from `foundryd::store` to `foundry_core::store`. A person who sets `RUST_LOG=foundryd=debug` must name the new crate as well.

### Tests that reach up

The product code has no cycle, but the unit tests do. These files name a module that will be in a higher crate:

| Leaves with | Files with such tests | They name |
|---|---|---|
| `foundry-core` | `accounts.rs`, `accounts/key_tests.rs`, `join.rs`, `lister.rs`, `machine.rs`, `placement.rs`, `schedule.rs`, `skills/deliver.rs`, `store/settings_tests.rs`, `sync/call.rs`, `sync/factory.rs`, `sync/link.rs`, `sync/mod.rs`, `terminals.rs` | `api`, `attention`, `coordinator`, `factory`, `sessions`, `workspaces` |
| `foundry-sessions` | `sessions/factory.rs`, `sessions/tests.rs`, `workspaces/tests.rs` | `api`, `attention`, `coordinator`, `digest`, `factory` |
| `foundry-factory` | `factory/fleet.rs`, `factory/mod.rs`, `factory/runs/gating/tests/council.rs`, `factory/runs/stop.rs`, `factory/vims/relay/manual.rs` | `api`, `coordinator` |
| `foundry-api` | `api/tests.rs` | `daemon` |

`coordinator`'s tests name nothing above it.

Each such test moves by C4 before its crate is cut, while everything is still one crate and the move is easy to check. A test that needs only a constant or a small helper from above may take it as a value or have the helper moved down instead. No test is dropped, and no assertion changes.

Some of these tests run on macOS today. `macos-check` selects tests by top module (`MACOS_MODULES`), and `skills`, `terminals`, `sessions` and `workspaces` are on that list, while `api`, `factory`, `coordinator`, `attention` and `digest` are not. A test that moves from the first group to the second would stop running on macOS with no failure. So:

- Such a test goes into a module named `macos_too` in the area that receives it. The area declares it as `#[cfg(test)] mod macos_too { mod tests; }`, so the file is `api/macos_too/tests.rs` for `api`. The module graph test already takes a path that ends in `tests.rs` as a test file. It would fail on a file named `macos_too.rs`, as one it never scanned.
- `macos-check` also selects `test(/::macos_too::/)`, and the `macos` path filter also matches `macos_too/tests.rs` files. Issue A adds both, before any test moves.
- A `macos_too` module never has the `#[cfg(not(macos_check))]` line of ADR 0163. A helper it shares with the tests around it loses that line too, as `factory::ledger::testing` does today. Issue A adds a test for the first rule and a line to the ADR.

A move can also bring a test into a job. The Grok sign-in tests in `accounts.rs` name `sessions`, so they move there, and `macos-check` starts to run them. That is allowed. The issue's pull request lists each test that joins a job, and the job must pass with it. What no move may do is take a test out of a job.

`release-cfg` selects `daemon`, `tailscale` and `secrets`. No test leaves those three.

The tests in `api/tests.rs` that name `daemon` are most of that file: at least 232 of its 291 tests start a whole daemon through its `Daemon` helper, which calls `daemon::build`. Neither job runs them today, and both would if they moved into `daemon`. So issue I moves them to a test module of their own in `foundryd`, `crates/foundryd/src/api_tests.rs`, which neither job selects. Tests that start no daemon stay in `api/tests.rs`. The new module keeps the `#[cfg(not(macos_check))]` line that `api/tests.rs` is declared with today, because it uses test helpers of `api` that have the line too. ADR 0163 allows the line only in `api/` and `factory/`, so issue I adds this module to the ADR. These tests also use private modules of `api`: `arbiter`, `carry`, `council_review`, `director`, `review_round` and `session_job`. Those modules stay private. `api` re-exports the items the tests need from a `testing` module behind the `testing` feature (C5), and each of those items becomes `pub`.

### Test helpers and TypeScript types

`#[cfg(test)]` is false in a crate built as a dependency, so two kinds of test-only code need a feature when they are used from another crate:

- Helpers become `#[cfg(any(test, feature = "testing"))]`. They include `test_env`, `test_holder`, `test_log`, `MemorySecrets`, the store's fault switches, and the factory's `FakeVims` and `testing` modules. Where a helper has a `#[cfg(not(test))]` twin, as in `store/factory.rs`, `lessons.rs` and `sessions/factory.rs`, both take the same condition, and the helper left unset must do what its twin does.
- Types the web reads become `#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]`, as `foundry-proto` does with its `ts` feature.

Neither feature may be named under `[dependencies]`, so a release build has neither. A test in issue A holds that rule.

## Rules that read the source

Each check below must still fail for the reason it fails today. The danger is a scan that finds nothing in `crates/foundryd/src` and passes. So issue A teaches the readers about several crates before any file moves, and each keeps or gains a lowest count of files it must find.

### Which crates the checks read

The checks do not keep a list of crates to update. They read the workspace members in the root `Cargo.toml` and take every one except `foundry-proto`, `foundry-holder` and `foundry-fake-agent`. That is only `foundryd` until issue C. A new crate is read from the change that adds it to the workspace, and a crate nobody thought about is checked, not skipped. "Each crate cut from `foundryd`" below means this set, with `foundryd` in it.

### No comments, and its baseline

`crates/foundryd/tests/no_comments.rs` already counts comments in every `.rs` file under `crates/`, so a new crate is covered the day it appears. `crates/foundryd/tests/comment_baseline.txt` is keyed by path. A move renames the file's row by hand in the same change, with the same count. `FOUNDRY_COMMENT_BASELINE=write` cannot do it, since it only lowers counts and would read the new path as a file that gained comments. A test that moves by itself, in B, D, F or the first step of I, leaves its comments behind, because the file that receives it may not gain any. A new file such as `api_tests.rs` starts at none. The row of the file it left is then lowered with `FOUNDRY_COMMENT_BASELINE=write`.

The same file also checks the docs:

- Every `pub mod` of `crates/foundryd/src/lib.rs` needs a row in `docs/code-map.md`. Issue A makes it read the `lib.rs` of [each crate cut from `foundryd`](#which-crates-the-checks-read), and match a row by the crate and the module.
- Every path in an ADR's Code section and in the code map must exist. A move updates those paths in the same change.

### The module graph

`crates/foundryd/tests/module_graph.rs` starts at one `lib.rs` and follows `crate::` and `super::` paths. After a move, an edge written `foundry_core::store` would vanish from it. Issue A makes it:

- start at the `lib.rs` of every crate cut from `foundryd`, and build one graph of all their modules;
- read `foundry_core::x`, and `crate::x` where `x` is imported from a lower crate, as an edge to module `x`;
- treat `#[cfg(any(test, feature = "testing"))]` as test code, as it treats `#[cfg(test)]`;
- find the files its allowlists name (`API_IMPORTERS`, `SECRETS_REACHES`, `GITHUB_TOKEN_READERS` and the single-owner rules) in whichever crate holds them, and fail when a named file is in none;
- fail when a member's dev-dependencies name a crate above it, which cargo would allow;
- accept `#[macro_export]` on a macro that the same file re-exports with `pub use`. The scan refuses that attribute today, because it also puts the macro at the crate root, where a call does not say which module it reaches. With the re-export, a caller names the module, and the scan reads that edge as it does today. The `$crate::…` paths in the body are read as they are today. `#[macro_export]` with no re-export is still refused, and so is a call through the crate root, as a reach to an unknown module.

Cargo takes over refusing loops between crates. This test keeps refusing loops inside a crate, and keeps the rules cargo cannot know, such as `sessions` never reaching `coordinator`.

### The generated files

| Test | Where it lives after | What changes |
|---|---|---|
| `wire_ts` | `foundry-proto`, as today | Nothing |
| `web_limits` | `foundryd`, as today | The constants it reads from `api`, `factory`, `machine`, `secrets`, `sessions` and `sync` must be `pub` |
| `web_types` | `foundryd`, as today | It turns on the `ts` feature of the crates below. It treats only `foundry_proto::` types as imports, so it still declares a type from any other crate |
| `web_gate_steps` | `foundryd`, as today | The items it reads from `factory` must be `pub` |

All four compare with `web/src/generated/`. The three in `foundryd` stay there because it is the only crate that sees every type. The file contents and the `FOUNDRY_BLESS=1` commands in `AGENTS.md` do not change. A move that changes a generated file is a mistake in the move.

### One binary per machine

The new crates are libraries with no `[[bin]]` and no `main.rs`. They are linked into `foundryd`, so a machine still runs one `foundryd` binary with no runtime to install, and `foundry-holder` ships beside it as it does today. `.github/workflows/release.yml` keeps building `-p foundryd -p foundry-holder`. Issue A adds a test that fails when a crate cut from `foundryd` declares a binary, and one line to the rule in `AGENTS.md` saying that these crates are a build boundary, not a deployment one.

### CI and release

`cargo clippy --workspace` and `cargo nextest run --workspace` pick up a new crate with no change. The places that name a path or a package do not, and each move updates the ones it affects:

- **Path filters in `.github/workflows/check.yml`.** The `release_cfg`, `macos` and `web` patterns name files under `crates/foundryd/src/`. `foundry-core` takes `secrets`, `tailscale` and most of the macOS list. `foundry-sessions` takes `sessions` and `workspaces`. `foundry-factory` takes `factory/status.rs`, and `foundry-api` takes `attention.rs` and `api/`.
- **Package lists in the same file.** The `release-cfg`, `macos-check` and `lint` steps pass `-p foundryd`. They must also name the crate that now holds the tests, or those tests silently stop running there. The `binary_id(foundryd)` filter widens with them. Today's tests compare module names only, so they would pass with a crate missing. Issue A adds one that finds the crates holding a module of `MACOS_MODULES` or `RELEASE_CFG_MODULES`, or a `macos_too` module, and fails when such a crate is missing from the `-p` list of a step that must build it, from the `binary_id` filter, or from the `macos` or `release_cfg` path filter.
- **The tests that hold `check.yml` to the source**, in `crates/foundryd/src/factory/config.rs`. Some scan only `foundryd`'s own `src` and must scan every crate cut from it. This is part of issue A. The same file also lists example paths, such as `crates/foundryd/src/secrets.rs`, with the jobs each must start. Those paths change with the filters, so every move that edits `check.yml` edits them too.
- **The release key.** `.github/workflows/release.yml` and `.github/scripts/release.py` (`UPDATE_RS`) read `RELEASE_KEY_HEX` out of `crates/foundryd/src/update.rs`, and `crates/foundryd/tests/release_workflow.rs` writes that path in its fixture. All three change with `foundry-core`. If one is missed, the next release fails.
- **`.github/secret_scanning.yml`** excludes `crates/foundryd/src/fixtures/app-key.pem`, a test key, by path. It changes with `foundry-core`. No test catches a stale path here.
- **The two index pages**, `README.md` and `docs/specs/README.md`. Every path they name must exist, by `web/guide.test.ts`, and a test in `factory/config.rs` deletes each path they name and expects the web suite to start. That test also names `crates/foundryd/src/api/council_settings.rs` itself, so issue I changes it there too.
- **Integration tests that include a source file.** `tests/daemon.rs` and `tests/fleet/main.rs` include `src/test_env.rs`, which moves with `foundry-core`. `tests/codex_contract.rs` and `tests/grok_contract.rs` include `src/sessions/claude.rs` and `src/sessions/codex.rs`, which move with `foundry-sessions`. A path left behind does not compile.
- **Two web tests**, `web/src/cards.test.ts` and `web/src/factoryReadout.test.ts`, read `raise.rs`, `attention.rs` and `factory/status.rs` by path.

## Risks

- **A check passes because it reads nothing.** This is the main risk of moving files under tests that scan paths. Issue A lands first, and each move's pull request states the number of files each scan read before and after.
- **A test is lost in a move.** Each issue compares the sorted test names of `cargo nextest list --workspace` before and after, with crate and module prefixes removed. The lists must match, apart from tests the issue says it adds. It also lists the tests `macos-check` and `release-cfg` select before and after, with each job's own filter and flags, because a moved test can leave a job and still be in the workspace list. A job may gain tests, which the pull request names, and may lose none.
- **Open branches conflict.** A move touches hundreds of files. Git follows a renamed file, but a new file on an old branch lands in the old folder. Merge each move when few pull requests touch that area, and rebase the rest after it.
- **Queued issues name old paths.** After each move, open factory issues that name a moved file need their paths corrected before a run picks them up.
- **More public items.** `pub(crate)` no longer keeps an item inside the daemon once a crate line runs through it. Nothing outside this repo uses these crates, and the module graph test still holds the ownership rules.
- **A crate builds twice.** `-p foundry-coordinator` and `--workspace` can turn on different features in the crates below, and cargo keeps a build for each. The first run of each command costs more and `target/` grows. Measure both in issue H.
- **The gain comes late.** The coordinator depends on three of the crates below it, so its edits get faster only at issue H. If the work stops after C or E, those crates still build alone and nothing is half-moved.

## Cut

Nine issues. Each one builds, passes the gate and merges on its own, and the daemon behaves the same after each. A and F can start at once, and B and D after A. The moves C, E, G, H and I land in that order.

| # | Issue | Files | Blocked by |
|---|-------|-------|------------|
| A | The source checks read several crates. The module graph, the code map check and the `check.yml` checks read the crates from the workspace members, so no later issue edits a list. The graph accepts a re-exported `#[macro_export]`. `macos-check` also runs `macos_too` modules. New checks: every crate with tests a job selects is in that job's `-p` list and path filter, no upward dev-dependency, no second binary, no `testing` or `ts` under `[dependencies]`. Each is proved on a made-up two-crate tree | `crates/foundryd/tests/module_graph.rs`, `crates/foundryd/tests/no_comments.rs`, `crates/foundryd/src/factory/config.rs`, `check.yml`, ADR 0163, `AGENTS.md` | none |
| B | The tests of the future `foundry-core` name nothing above it | The 14 files in the first row of [Tests that reach up](#tests-that-reach-up), the test files that receive them, the `macos_too` modules for those from `skills` and `terminals`, and the comment baseline | A |
| C | Cut `foundry-core`, with its `testing` and `ts` features | Its modules, the Cargo files, `check.yml`, `factory/config.rs`, `release.yml`, `.github/scripts/release.py`, `release_workflow.rs`, `.github/secret_scanning.yml`, `tests/daemon.rs`, `tests/fleet/main.rs`, `web/src/cards.test.ts`, the path pages | A, B |
| D | The tests of `sessions` and `workspaces` name nothing above them | `sessions/factory.rs`, `sessions/tests.rs`, `workspaces/tests.rs`, the test files that receive them, the `macos_too` modules, and the comment baseline | A |
| E | Cut `foundry-sessions`. `impl Source for Login` moves from `attention.rs` to `sessions/account_choice.rs` first, in the same issue | Its modules, `attention.rs`, the Cargo files, `check.yml`, `factory/config.rs`, `tests/codex_contract.rs`, `tests/grok_contract.rs`, the path pages | C, D |
| F | The tests of `factory` name nothing above it | The five factory files in the third row, the test files that receive them, and the comment baseline | none |
| G | Cut `foundry-factory` | Its modules, `factory/config.rs` among them, the Cargo files, `check.yml`, `web/src/factoryReadout.test.ts`, the path pages | E, F |
| H | Cut `foundry-coordinator`, measure it against the exit criterion, and write the result in this spec | `coordinator.rs`, `coordinator/`, the Cargo files, `check.yml` and `factory/config.rs` if the crate holds a `macos_too` module, the path pages, `docs/specs/foundryd-crates.md` | G |
| I | Cut `foundry-api`. The tests in `api/tests.rs` that name `daemon` move to `api_tests.rs` in `foundryd` first, in the same issue | `api/`, the new `crates/foundryd/src/api_tests.rs`, `crates/foundryd/src/lib.rs`, which declares it, ADR 0163, `attention.rs`, `digest`, `build.rs`, the Cargo files, `check.yml`, `factory/config.rs`, `web/src/cards.test.ts`, the path pages | H |

In the Files column, "the Cargo files" are the root `Cargo.toml` and `Cargo.lock`, the new crate's `Cargo.toml`, and `Cargo.toml` and `src/lib.rs` of `foundryd` and of each crate that imports the moved modules. The checks find the new crate by themselves, so no move edits `module_graph.rs` or `no_comments.rs`.

"The path pages" are the files that name source files by path: `crates/foundryd/tests/comment_baseline.txt`, `docs/code-map.md`, the Code sections in `docs/adr/`, `AGENTS.md`, `README.md`, `docs/specs/README.md`, and every other file in the repo that names a moved file. Those include `docs/install.md` (`update.rs`, `store/mod.rs`), `docs/claude-code-contract.md` (`sessions/claude.rs`), any page in `docs/feature-map/` that names a moved file, in its Source line or below it, the other specs, and any `web/src/*_cases.json` file that points at one.

Tests fail on a stale path in the comment baseline, the code map, the Code sections and the two index pages. No test reads the paths in the rest, `AGENTS.md` among them. So each move ends with a search of the whole repo for `foundryd/src/` and `foundryd/build.rs`. The search leaves out `crates/` because some specs do, such as P4, P5, P6 and `unattended-work.md`. It must find no path that points a reader or a tool at a file or folder that was there before the move and is gone after it. Three kinds of hit stay as they are: sample data in a test or a `_cases.json` file, a URL pinned to a commit, and a statement about a named past commit, such as the measurements in this spec. The pull request lists the hits it leaves.

An issue that names one of these groups in its Files runs that search first and writes the files out.

"The test files that receive them" include the file that declares a new test module, such as `api/mod.rs`.

B, D and F change only test code. If one of them is too large for a review, it can be cut again by file, since each test moves on its own.

## Tests

- **The source checks (A).** On a made-up tree of two crates, each check fails for a loop, a forbidden edge written `foundry_core::x`, a missing code map row, a file in no crate, an upward dev-dependency, a second binary, a `testing` feature under `[dependencies]`, a `#[macro_export]` with no re-export, a `macos_too` module that `macos_check` leaves out, and a crate that holds a module of `MACOS_MODULES` or `RELEASE_CFG_MODULES`, or a `macos_too` module, and is missing from a job's `-p` list, its `binary_id` filter or its path filter. A crate added to the made-up workspace is read with no other edit. On the real tree they pass with the same file counts as before.
- **Each test move (B, D, F).** The set of test names in the workspace is the same. `macos-check` and `release-cfg` lose no test, and the pull request lists any they gain. `cargo nextest run --workspace` passes.
- **Each crate (C, E, G, H, I).** `cargo nextest run -p <crate>` passes by itself, which shows that the crate declares every dependency it needs. The gate passes on the workspace. No file in `web/src/generated/` changes. The `release-cfg` and `macos-check` jobs lose no test.
- **The target (H).** The two commands in [Today's cost and the target](#todays-cost-and-the-target) on the same worker, three one-line changes, with all three times written down.
