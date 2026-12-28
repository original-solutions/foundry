# 168. A dismissed card is a shared setting, named by its kind and its subject

Status: accepted, 2026-12-28

## Context

Some cards in Settings → Factory's **Needs a look** and in the Flow board's **Need you** are known and accepted, such as a project that acts as a person's login on purpose. They stayed for as long as their condition held, and hid the new ones. Only an overwritten setting could be dismissed, at one click, with no way back.

A dismissal has to hold on every machine that shows the same coordinator, over a restart, and on every later pass. Attention items are worked out afresh at each read, and some cards have no item at all: the browser places them from session states and factory statuses.

## Decision

- A dismissal is an entry in the shared settings, `SharedSettings::dismissed`: a set of keys, `<kind>:<subject>`. An attention item's key is its id. A card without an item has a key of the same form, such as `credential_login:<project id>` or `workspace_idle:<workspace id>`.
- It is edited, stamped and merged as the other shared settings are, in a family of its own since `DISMISSED_SINCE`. While the acting coordinator is older than that, a dismissal is refused with a 503 and nothing is hidden.
- The key leaves out the reason. A factory that is idle has one key per project whatever it says, because the reason holds counts and times that change on each pass. So a dismissed idle factory stays hidden when it goes idle for another reason.
- An overwritten setting's id carries the stamp of the edit that lost, so a later overwrite of the same setting is another card.
- A dismissal is permanent. Nothing removes it when the condition ends. **Dismissed (n)** lists the dismissed cards whose condition holds now, each with **Restore**.
- The daemon leaves dismissed items out of what it counts, so the webhook and the digest do not tell of them. `GET /api/attention` returns them apart, as `dismissed`.
- A card with several reasons is dismissed whole, and comes back with only the new reason when another one comes up. A session or a workspace whose reasons are all dismissed goes to the column its own state gives it, or off the board.
- `Edit::Dismiss`, which deleted the record of an overwritten setting, stays on the wire for older machines. The web no longer asks for it.

## Code

- `crates/foundry-proto/src/messages.rs`: `DISMISSED_SINCE`
- `crates/foundry-proto/src/settings.rs`: `SetDismissed`, `dismissed_seen`
- `crates/foundryd/src/attention.rs`: `set_dismissed`
- `web/src/Dismissal.tsx`: `DismissButton`, `Dismissed`
- `web/src/factoryReadout.ts`: `readFactory`
- `web/src/flow/place.ts`: `reasonsOf`, `placeOf`
