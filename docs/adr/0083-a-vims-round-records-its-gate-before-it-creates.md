# 83. A Vims round records where its gates come from before it creates them

Status: accepted, 2026-12-01

## Context

A Vims round's gates are made from a template: the project's gate template, or the build template when the project names none. A takeover can adopt a round from `vims show` with no record of that choice, and a gate's provisioning commands and read-only grant have to be undone by whoever finishes the round.

## Decision

A round's build, resume or feedback entry holds `gate_source`, the template key its gates are made from, and `gate_path`, the repo's checkout path in that template. A holder that sends the round's first create writes both before it, so the path always goes with the key it was read beside. An entry a takeover adopts from `vims show` is recorded without them, and they are filled after the create. With no gate template named, they are the adopted workspace's own key and the template's checkout path as it reads then. With a gate template, they are filled from a gate workspace of the round found by its create key. Until then a gate of that round waits, and the wait counts toward `limits.minutes`.

A gate's own entry holds its `source` as its key, `gate_path` copied from its round (for a gate a takeover adopts while its round holds no path, read at adoption from the template its gates are made from, and then copied onto the round), `provisions` (how many of its `setup` commands after the fetch and checkout are `provision` commands; the rest are `gate` commands), and `grant_connection`, the connection its read-only grant is put on and taken from, chosen when its workspace is made and written before its create is sent. A gate a takeover adopts is the exception: its create was sent by an earlier holder, so its `provisions` and `grant_connection` are chosen and written at adoption, after that create, from the default branch's config and the Vims connection list as they read then.

## Code

- `crates/foundry-proto/src/factory.rs`: `gate_source`
- `crates/foundry-proto/src/factory.rs`: `gate_path`
- `crates/foundry-proto/src/factory.rs`: `provisions`
- `crates/foundry-proto/src/factory.rs`: `grant_connection`
