# 96. A settings merge keeps every copy in step

Status: accepted, 2026-12-02

## Context

Copies of the shared settings meet in `merge`, and a copy from a peer is merged through `with_copy`. A peer on an older protocol sends a copy without the families and fields it cannot carry, a build before keys were listed sends a machine's entry without its key, and a store takes a copy only with a higher `seq` than it holds. Each of these, merged as it arrives, would leave the result different from both copies, so every merge with such a peer would take a new number, or would leave a store holding the top copy without the lower copy's edits. The merge engine's comments held these decisions until it moved to `crates/foundryd/src/coordinator/merge.rs`, which carries none (ADR 0001).

## Decision

- A copy from a peer below a family's protocol is taken as holding this machine's copy of that family: its values, stamps, "setting overwritten" items and `seen`. A copy from before `ANSWERS_SINCE` is taken as holding this machine's numbered ids. Otherwise every merge with that peer differs from both copies and takes a new number.
- A project's factory fields that a peer's protocol is too old to hold, the Director's settings below `DIRECTOR_SETTINGS_SINCE`, the allowed machines below `ALLOWED_MACHINES_SINCE` and the merge queue's settings below `QUEUE_RECORD_SINCE`, are taken as this machine's own copy of them, not as a change that peer made.
- The merge queue's two settings on a project carry a stamp of their own, `queue_stamp`, as a schedule's limits carry `limit_stamp`. A save names in `fields` which of the two it chooses. The machine that numbers it takes only the named ones from the save, keeps its own copy of the rest, and moves the stamp only when that changes the pair. The pair and stamp a save carries are otherwise ignored, so a Pause saved from a copy that is behind, or by a build that cannot hold the pair, chooses no queue.
- A merge gives a project the queue pair with the later stamp, whichever copy's save holds the rest. When each side of a split changed the pair and the two differ, the earlier one is what a "setting overwritten" item shows as replaced, also when one side had already seen the other's latest save of the project. The item always shows the project's current pair as the one kept, after a merge and after a save. When two items meet, the one that stays shows as replaced the latest choice either holds that differs from the current pair, or the current pair when there is none, so an item offers only a queue that was replaced and its pairs do not depend on the order machines meet in.
- An item that lost only a queue pair never takes the place of one that lost another setting. The two become one item at the later of their stamps, which keeps the other setting's lost body and `lost_stamp` and shows the queue pairs as above, so the lost setting stays offered whatever order machines meet in. The one exception is a copy that has seen both saves behind the other item and holds only the queue's: someone there dismissed the other, and it does not come back. The `lost_stamp` of an item that lost only a queue pair is that pair's own `queue_stamp`.
- A change relayed below `QUEUE_RECORD_SINCE` whose author's protocol is unknown is refused while this machine holds a queue pair or a queue stamp on any project, and taken when it holds none, since a fleet that never chose a queue must still take other changes. The limit this leaves: a queue choice inside a change taken that way is dropped but its save is marked seen. The choice comes back with any copy that still holds it, and a later choice made on the copy that dropped it replaces it with no "setting overwritten" item.
- A build that cannot hold the pair drops the stamp with it, so a copy it stored or a save it numbered before its update has no stamp, reads as older than any choice, and resets nothing. When neither copy has a stamp, a pair that is not the default holds: only a side of an item an older peer relayed is filled in without one.
- A machine's key that the copy lacks, where the held copy has the same stamp for that machine, is put back, for the same reason.
- The merged `seq` is the higher of the two, plus one unless the result equals every copy at that `seq`, with each family's `seen` as read. A result that is only the lower copy's settings also takes a new number, so a store holding the top copy still takes the lower copy's edits.
- When both copies hold a schedule, the later `fired` holds, and a difference only in `fired` or `armed` raises no "setting overwritten" item.
- A lesson never raises a "setting overwritten" item, and when both copies hold it, its `exported` is the OR of the two.
- Numbered ids are forgotten relative to the newest id held, not to `seq`, so every copy forgets the same ones.
- A provider's `returned` entries, which name the re-add that last took each identity out of the Removed set, are the union of both copies. Each entry also holds `vouched`, the stamp of the last Removed set an acting machine at `RE_ADDS_SINCE` numbered while it held that entry. The entry with the later stamp holds, and at the same stamp the later `vouched` holds. A copy from before `RE_ADDS_SINCE` is taken as holding this machine's entries. An entry counts as known only while the provider's Removed stamp is no later than its own `vouched`: a later Removed set came from a machine that did not hold that entry, through whichever copy it arrived, and may have changed the identity. A Removed set this machine numbers raises `vouched` only on entries that are known when it numbers it, so an unknown entry stays unknown. A re-removal is held back only by a known re-add other than its own, so an unknown entry leaves it as it was before `RE_ADDS_SINCE`.

## Code

- `crates/foundryd/src/coordinator/merge.rs`: `with_copy`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_keys`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_in_factories`
- `crates/foundryd/src/coordinator/merge.rs`: `choose_queue`
- `crates/foundryd/src/coordinator/merge.rs`: `later_queue_first`
- `crates/foundryd/src/coordinator/merge.rs`: `show_queue`
- `crates/foundryd/src/coordinator/merge.rs`: `join_queue_item`
- `crates/foundry-proto/src/factory.rs`: `queue_with`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_returned`
- `crates/foundryd/src/coordinator/merge.rs`: `vouch`
- `crates/foundryd/src/coordinator/merge.rs`: `known`
- `crates/foundryd/src/coordinator/merge.rs`: `merge`
- `crates/foundryd/src/coordinator/merge.rs`: `forget_old`
