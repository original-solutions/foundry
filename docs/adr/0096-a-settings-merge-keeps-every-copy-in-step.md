# 96. A settings merge keeps every copy in step

Status: accepted, 2026-12-02

## Context

Copies of the shared settings meet in `merge`, and a copy from a peer is merged through `with_copy`. A peer on an older protocol sends a copy without the families and fields it cannot carry, a build before keys were listed sends a machine's entry without its key, and a store takes a copy only with a higher `seq` than it holds. Each of these, merged as it arrives, would leave the result different from both copies, so every merge with such a peer would take a new number, or would leave a store holding the top copy without the lower copy's edits. The merge engine's comments held these decisions until it moved to `crates/foundryd/src/coordinator/merge.rs`, which carries none (ADR 0001).

## Decision

- A copy from a peer below a family's protocol is taken as holding this machine's copy of that family: its values, stamps, "setting overwritten" items and `seen`. A copy from before `ANSWERS_SINCE` is taken as holding this machine's numbered ids. Otherwise every merge with that peer differs from both copies and takes a new number.
- A project's factory fields that a peer's protocol is too old to hold, the Director's settings below `DIRECTOR_SETTINGS_SINCE` and the merge queue's settings below `QUEUE_RECORD_SINCE`, are taken as this machine's own copy of them, not as a change that peer made.
- When both copies hold a project's factory settings under the same stamp and only one has the merge queue's settings, on the setting or on a side of its "setting overwritten" item, the result has them. One stamp is one save, so the other copy was stored by a build that could not hold them, on a machine updated since. Turning them off is a later save with its own stamp, and that save holds. A save such a machine numbered itself before its update, and that no copy with the settings met until after it, has a later stamp and no mark that they are missing, so it still resets them.
- A machine's key that the copy lacks, where the held copy has the same stamp for that machine, is put back, for the same reason.
- The merged `seq` is the higher of the two, plus one unless the result equals every copy at that `seq`, with each family's `seen` as read. A result that is only the lower copy's settings also takes a new number, so a store holding the top copy still takes the lower copy's edits.
- When both copies hold a schedule, the later `fired` holds, and a difference only in `fired` or `armed` raises no "setting overwritten" item.
- A lesson never raises a "setting overwritten" item, and when both copies hold it, its `exported` is the OR of the two.
- Numbered ids are forgotten relative to the newest id held, not to `seq`, so every copy forgets the same ones.
- A provider's `returned` entries, which name the re-add that last took each identity out of the Removed set, are the union of both copies. Each entry also holds `vouched`, the stamp of the last Removed set an acting machine at `RE_ADDS_SINCE` numbered while it held that entry. The entry with the later stamp holds, and at the same stamp the later `vouched` holds. A copy from before `RE_ADDS_SINCE` is taken as holding this machine's entries. An entry counts as known only while the provider's Removed stamp is no later than its own `vouched`: a later Removed set came from a machine that did not hold that entry, through whichever copy it arrived, and may have changed the identity. A Removed set this machine numbers raises `vouched` only on entries that are known when it numbers it, so an unknown entry stays unknown. A re-removal is held back only by a known re-add other than its own, so an unknown entry leaves it as it was before `RE_ADDS_SINCE`.

## Code

- `crates/foundryd/src/coordinator/merge.rs`: `with_copy`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_keys`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_project_fields`
- `crates/foundryd/src/coordinator/merge.rs`: `take_set_queue`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_returned`
- `crates/foundryd/src/coordinator/merge.rs`: `vouch`
- `crates/foundryd/src/coordinator/merge.rs`: `known`
- `crates/foundryd/src/coordinator/merge.rs`: `merge`
- `crates/foundryd/src/coordinator/merge.rs`: `forget_old`
