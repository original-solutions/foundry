# 83. A Vims round records where its gates come from before it creates them

Status: accepted, 2026-12-01

## Context

A Vims round's gates are made from a template: the project's gate template, or the build template when the project names none. A takeover can adopt a round from `vims show` with no record of that choice, and a gate's provisioning commands and read-only grant have to be undone by whoever finishes the round.

## Decision

A round's build, resume or feedback entry holds `gate_source`, the template key its gates are made from, and `gate_path`, the repo's checkout path in that template. Both are written before the round's first create, so the path always goes with the key it was read beside. An entry adopted from `vims show` has neither.

A gate's own entry holds its `source` as its key, `gate_path` copied from its round, `provisions` (how many of its `setup` commands after the fetch and checkout are `provision` commands; the rest are `gate` commands), and `grant_connection`, the connection its read-only grant is put on and taken from, chosen when its workspace is made and written before its create is sent.

## Code

- `crates/foundry-proto/src/factory.rs`: `gate_source`
- `crates/foundry-proto/src/factory.rs`: `gate_path`
- `crates/foundry-proto/src/factory.rs`: `provisions`
- `crates/foundry-proto/src/factory.rs`: `grant_connection`
