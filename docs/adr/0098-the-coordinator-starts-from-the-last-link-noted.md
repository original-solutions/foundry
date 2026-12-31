# 98. The coordinator starts from the protocol of the last link noted

Status: accepted, 2026-12-05

## Context

The acting coordinator gates an edit that every machine must be able to read, such as a lesson or turning Vims on, on the protocol of every listed machine (`behind`). It knew a machine's protocol only from the copies of the settings taken since its daemon started, so after a restart a listed machine asleep through it was "not known" and every such edit was refused until that machine linked again (#982). For lessons this lost the final adds of sessions that ended in that window.

## Decision

- `Coordinator::new` starts its protocol map from `factory_catch_up.spoke`, the protocol of the last link to each peer, for the machines the held settings list. Rows of a machine no longer listed stay in the table and are not loaded.
- That column is not new. Every link notes it when it opens, on every build since #545, so a rollback to an older build and the first start of this one still find it current. A table of its own would be empty on the first start, and frozen by a rollback to a build that does not write it.
- Taking a copy of the settings notes its link's protocol there too, written only when it changes, so the column holds the protocol of the last copy even if a link's own note failed. A note that cannot be written is a warning: the copy is still merged.
- A noted protocol is trusted until the machine's next copy, higher or lower, replaces it. A peer that is downgraded and sleeps before it links to this machine again is counted at its older, higher protocol for that gap, and an edit it cannot carry can be numbered. The next link corrects it.
- A link's protocol is the lower of the two machines' own. After this machine is updated to a higher protocol, a sleeping peer is counted at the old one, so an edit gated on the new protocol is refused naming the old number until the peer links. The count only ever understates such a peer.
- A machine that has never linked to this one is still not known, and an edit gated on it is refused as before.

## Code

- `crates/foundryd/src/coordinator.rs`: `kept`
- `crates/foundryd/src/store/factory.rs`: `Store::last_links`
