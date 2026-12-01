# 5. A run id names one file and parses one way

Status: accepted, 2026-12-01

## Context

A run id names a run file on disk, and its parts are joined with `__`. An unchecked repo could hold path segments and leave the runs directory. Unicode lowercasing folds U+212A KELVIN SIGN into an ASCII `k`, so two different inputs could map to one repo. GitHub owners use `[A-Za-z0-9-]`, and Enterprise Managed User logins add `_`.

## Decision

`normalise_repo` lowercases ASCII letters only. An owner may hold single underscores between other characters, never first, never last and never `__`. So `RunId::from_str` ends the owner at the first `__`, and every id parses one way. `RunId::is_valid` requires the repo in normalised form, so the id names one file inside the directory it is written in.

## Code

- `crates/foundry-proto/src/factory.rs`: `normalise_repo`
- `crates/foundry-proto/src/factory.rs`: `RunId::from_str`
- `crates/foundry-proto/src/factory.rs`: `RunId::is_valid`
