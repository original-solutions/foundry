# 168. A dismissed card is a shared setting, named by its kind and its subject

Status: accepted, 2026-12-28

## Context

Some cards in Settings → Factory's **Needs a look** and in the Flow board's **Need you** are known and accepted, such as a project that acts as a person's login on purpose. They stayed for as long as their condition held, and hid the new ones. Only an overwritten setting could be dismissed, at one click, with no way back.

A dismissal has to hold on every machine that shows the same coordinator, over a restart, and on every later pass. Attention items are worked out afresh at each read, and some cards have no item at all: the browser places them from session states and factory statuses.

## Decision

- A dismissal is an entry in the shared settings, `SharedSettings::dismissed`: a set of keys, `<kind>:<subject>`. An attention item's key is its id, and `Item::card` adds the occurrence below. A card without an item has a key of the same form, such as `credential_login:<project id>` or `workspace_idle:<workspace id>`.
- It is edited, stamped and merged as the other shared settings are, in a family of its own since `DISMISSED_SINCE`. While the acting coordinator is older than that, a dismissal is refused with a 503 and nothing is hidden.
- A thing that happens at a time is dismissed for that occurrence. The key of a session's wait, a held run and a scheduled start over its limit ends `@<when it began, in milliseconds>`, the item's `raised_at`. The next wait of the session, or the next hold of the run, is another card. A session on Vims runs on no machine of the fleet, so the machine that owns its relay stamps `since` on its record at each write that changes the state, whether a read of the journal, the schedule or a failed launch changed it, and also when a read shows that the session left its state and came back to it. A later owner keeps it. The time only names the occurrence and orders nothing. The wire carries the key as the item's `card`, left out where it is the id.
- Any other key has no time, because its cause has no start that holds over a restart or a change of coordinator. It covers that kind of alert for that project, machine or workspace for good: it stays hidden when the cause clears and comes back, until **Restore**. The dialog asks the same question for both, and says under it which of the two a dismissal is. Dismissing an occurrence is permanent too: the next one is a new card.
- The key leaves out the reason. A factory that is idle has one key per project whatever it says, because the reason holds counts and times that change on each pass. So a dismissed idle factory stays hidden when it goes idle for another reason.
- An overwritten setting's id carries the stamp of the edit that lost, so a later overwrite of the same setting is another card.
- Nothing removes a dismissal when its condition ends. The set is bounded instead: the acting coordinator keeps the newest 256 dismissals, by stamp, of subjects that are not a listed project or machine, and drops those of a project or machine with it. A dismissal of a listed project or machine is never dropped, and there are only as many of those as there are kinds.
- **Dismissed (n)** lists the dismissed cards whose condition holds now, each with **Restore**.
- The daemon leaves dismissed items out of what it counts, so the webhook and the digest, its wedged runs and scheduled starts included, do not tell of them. The tab's title and the jump to the next terminal that needs you leave them out too. A dismissal hides and takes no action away: `Retry` and an item's other actions find a dismissed item. `GET /api/attention` returns them apart, as `dismissed`.
- A card with several reasons is dismissed whole, and comes back with only the new reason when another one comes up. A session or a workspace whose reasons are all dismissed goes to the column its own state gives it, or off the board.
- `Edit::Dismiss`, which deleted the record of an overwritten setting, stays on the wire for older machines. The web no longer asks for it.

## Code

- `crates/foundry-proto/src/factory.rs`: `HostSession`
- `crates/foundry-proto/src/messages.rs`: `DISMISSED_SINCE`
- `crates/foundry-proto/src/settings.rs`: `SetDismissed`, `dismissed_seen`
- `crates/foundryd/src/attention.rs`: `set_dismissed`, `standing`
- `crates/foundryd/src/coordinator/merge.rs`: `forget_dismissed`, `DISMISSED_KEPT`
- `crates/foundryd/src/digest.rs`: `standing_wedge`
- `crates/foundryd/src/factory/vims/relay/journal.rs`: `JournalRead`
- `crates/foundryd/src/factory/vims/relay/owner.rs`: `apply`, `write`
- `crates/foundryd/src/raise.rs`: `card`, `item_id`, `occurrence`
- `web/src/cards.ts`: `cardKey`, `waitCard`, `heldCard`, `comesBack`
- `web/src/Dismissal.tsx`: `DismissButton`, `Dismissed`
- `web/src/factoryReadout.ts`: `readFactory`
- `web/src/needing.ts`: `rowDismissed`
- `web/src/flow/place.ts`: `reasonsOf`, `placeOf`
