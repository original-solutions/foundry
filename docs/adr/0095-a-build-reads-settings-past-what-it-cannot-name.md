# 95. A build reads the held settings past what it cannot name

Status: accepted, 2026-12-02

## Context

A rollback after a failed update trial, or an older release installed by hand, runs a build on the settings row a newer build wrote. That row can hold stamps and overwritten items keyed by a family this build does not know, such as a `skill:<uuid>` stamp read by a build before protocol 12, an overwritten item whose kept or lost value is such a family's, and host entries of a kind this build does not know. A strict read refuses the whole row for one such entry. Every reader of the row goes through `Store::settings`, so the coordinator then refuses every peer's copy, the machine shows the whole fleet offline, and the API and the factory cannot read the machine list (#827).

## Decision

- `Store::settings` parses the row strictly first, and a row the strict parse reads is returned as it is, with no warning.
- When the strict parse fails, `SharedSettings::from_json_lenient` leaves out each entry of `stamps`, `overwritten` and `host` whose key or value this build cannot read, and the rest of the row is read as before. One warning says how many entries were left out. JSON that is not an object, or that still fails without those entries, is the strict parse's error, as before.
- The read writes nothing back. A later `apply_settings` of a merged copy stores the copy without those entries, as an older build already drops fields it does not know when it rewrites the row.
- The newer build gets the left-out entries back from its peers through each family's own `seen` (ADR 0012).
- Only those three maps are read leniently, since they are the ones that hold enum keys or values today. A new variant nested inside a value this build knows is not covered.
- Settings arriving from a peer are still read strictly: a peer sends a copy cut for this build's protocol (ADR 0002).

## Code

- `crates/foundry-proto/src/settings.rs`: `SharedSettings::from_json_lenient`
- `crates/foundryd/src/store/mod.rs`: `Store::settings`
