# 163. macos-check does not compile the factory and API tests

Status: accepted, 2026-12-26

## Context

`macos-check` runs the tests whose behaviour differs on macOS: the `foundryd` modules `MACOS_MODULES` names, the test binaries and the holder. It selected no test of `factory` or `api`, but still compiled them all as part of the `foundryd` library's test build. That one `rustc` process needed more memory than the 7 GB runner has, so it swapped, and the step that builds and runs the tests took 25 minutes (#2326).

## Decision

- **One cfg leaves them out.** The `macos-check` job sets `--cfg macos_check` in `RUSTFLAGS`, and one step of the `lint` job does too. Nothing else sets it: every other build, on a machine or in CI, compiles every test. `Cargo.toml` declares the cfg, so `unexpected_cfgs` accepts it.
- **`lint` checks that build on Linux.** Its step runs `cargo check -p foundryd --lib --profile test --locked` with the cfg in the step's own `env`, whenever `lint` has work to do. `macos-check` no longer builds the tests for a change outside its paths (#2515), so a test that uses a helper the cfg leaves out would otherwise merge and fail on `main`. The cfg breaks the build on Linux the same way, so no macOS runner is needed. It is not in the job's `env`, because clippy there covers every test.
- **Each test-only item in `factory/` and `api/` carries it.** A new test module, or a helper only tests use, under `crates/foundryd/src/factory/` or `crates/foundryd/src/api/` has two attributes:

  ```rust
  #[cfg(test)]
  #[cfg(not(macos_check))]
  mod tests {
  ```

  An item inside one that has them needs neither.
- **A helper that code outside the two folders uses does not carry it.** The tests `macos-check` runs need it: `factory::ledger::testing` is one. When leaving out the other tests makes part of such a helper unused, it has `#[cfg_attr(macos_check, allow(dead_code))]`.
- **The second attribute is a line of its own, not `#[cfg(all(test, not(macos_check)))]`.** The source checks in `module_graph.rs` and `round.rs` find test code by the exact text `#[cfg(test)]`, and would read a joined attribute's module as product code.
- **No other code carries it.** `macos-check` runs the tests of the modules `MACOS_MODULES` names, of the holder and of the test binaries, so the cfg there would drop a test from macOS without a failure. The tests in `the_tests_macos_check_leaves_out` fail when one of them has it.

## Consequences

- `each_test_module_in_api_and_factory_is_left_out` fails when a new test module in the two folders lacks the second line, with two exemptions: `factory::ledger::testing` and `factory::vims::rules::testing`. Without that line, `macos-check` compiles the module, runs none of it, and takes longer.
- A `factory` or `api` module that gains macOS-only code and joins `MACOS_MODULES` loses the attribute from its whole folder first, because `MACOS_MODULES` names top-level modules. The tests fail until it does.

## Code

- `.github/workflows/check.yml`: `macos_check`, `MACOS_MODULES`
- `Cargo.toml`: `macos_check`
- `crates/foundryd/src/factory/config.rs`: `the_tests_macos_check_leaves_out`
- `crates/foundryd/src/factory/ledger/mod.rs`: `testing`
- `crates/foundryd/tests/module_graph.rs`: `MARK`
- `crates/foundryd/src/factory/runs/round.rs`
