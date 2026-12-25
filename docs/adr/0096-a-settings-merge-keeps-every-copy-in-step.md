# 96. A settings merge keeps every copy in step

Status: accepted, 2026-12-02

## Context

Copies of the shared settings meet in `merge`, and a copy from a peer is merged through `with_copy`. A peer on an older protocol sends a copy without the families and fields it cannot carry, a build before keys were listed sends a machine's entry without its key, and a store takes a copy only with a higher `seq` than it holds. Each of these, merged as it arrives, would leave the result different from both copies, so every merge with such a peer would take a new number, or would leave a store holding the top copy without the lower copy's edits. The merge engine's comments held these decisions until it moved to `crates/foundryd/src/coordinator/merge.rs`, which carries none (ADR 0001).

## Decision

- A copy from a peer below a family's protocol is taken as holding this machine's copy of that family: its values, stamps, "setting overwritten" items and `seen`. A copy from before `ANSWERS_SINCE` is taken as holding this machine's numbered ids. Otherwise every merge with that peer differs from both copies and takes a new number.
- A machine's key that the copy lacks, where the held copy has the same stamp for that machine, is put back, for the same reason.
- The merged `seq` is the higher of the two, plus one unless the result equals every copy at that `seq`, with each family's `seen` as read. A result that is only the lower copy's settings also takes a new number, so a store holding the top copy still takes the lower copy's edits.
- When both copies hold a schedule, the later `fired` holds, and a difference only in `fired` or `armed` raises no "setting overwritten" item.
- A lesson never raises a "setting overwritten" item, and when both copies hold it, its `exported` is the OR of the two.
- Numbered ids are forgotten relative to the newest id held, not to `seq`, so every copy forgets the same ones.
- A provider's `returned` entries, which name the re-add that last took each identity out of the Removed set, are the union of both copies. Each entry also holds `vouched`, the stamp of the last Removed set an acting machine at `RE_ADDS_SINCE` numbered while it held that entry. The entry with the later stamp holds, and at the same stamp the later `vouched` holds. A copy from before `RE_ADDS_SINCE` is taken as holding this machine's entries. An entry counts as known only while the provider's Removed stamp is no later than its own `vouched`: a later Removed set came from a machine that did not hold that entry, through whichever copy it arrived, and may have changed the identity. A Removed set this machine numbers raises `vouched` only on entries that are known when it numbers it, so an unknown entry stays unknown. A re-removal is held back only by a known re-add other than its own, so an unknown entry leaves it as it was before `RE_ADDS_SINCE`.
- A project's merge queue settings, `merge_queue` and `release_manager`, are part of its factory setting but carry a stamp of their own in `queue_stamps`, with their own `queue_seen`. A machine numbers that stamp only when an edit changes one of the two. A merge takes them from the copy with the later queue stamp, whichever copy's factory setting holds, and records a "setting overwritten" item when neither copy had seen the other's queue stamp. A copy from before `MERGE_QUEUE_SETTINGS_SINCE` is taken as holding this machine's queue settings, queue stamps and `queue_seen`, and is refused nothing for them. An overwritten item records in `queue_stamp` the stamps of the queue settings it shows as kept (`held`) and as overwritten (`lost`). An item from such a copy has neither, unless this machine already holds the same item and its stamps. Of two copies of one item, the one with the later `held`, then the later `lost`, gives the queue settings of both sides, so an item made where a relayed factory setting had left its queue change behind gives way to one made where both were held: comparing with the defaults cannot tell a queue a person set to `off` from one an older build dropped. An edit says which of the two settings, and of the allowed machines, the Director login and the priority, it does not name (`keeps`), and whether its one login stands for the held list that starts with it. An edit from a build that cannot say so is given `keeps` for the settings that build does not know. Those are read from the settings held under the store lock when it is numbered, because the copy the request was built from may be behind. The factory setting's own stamp cannot say whether an older peer dropped a queue change on the way, and the protocol last heard from a machine is not proof of what it ran when it numbered that stamp. With one stamp, a later edit of another field would silently undo a change nobody here saw, and refusing the copy would hold back edits that have nothing to do with the queue.

## Code

- `crates/foundryd/src/coordinator/merge.rs`: `with_copy`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_keys`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_returned`
- `crates/foundryd/src/coordinator/merge.rs`: `vouch`
- `crates/foundryd/src/coordinator/merge.rs`: `known`
- `crates/foundryd/src/coordinator/merge.rs`: `keep_queue_settings`
- `crates/foundryd/src/coordinator/merge.rs`: `later_queue_first`
- `crates/foundryd/src/coordinator/merge.rs`: `forget_guessed_queues`
- `crates/foundryd/src/coordinator/merge.rs`: `settle_items`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `keep_unnamed`
- `crates/foundryd/src/coordinator/merge.rs`: `merge`
- `crates/foundryd/src/coordinator/merge.rs`: `forget_old`
