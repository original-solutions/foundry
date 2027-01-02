# 195. The council's members, lenses and gate are stored before they work

Status: accepted, 2026-12-31. Amended by [ADR 0209](0209-the-factory-follows-the-council-s-gate.md): the factory obeys the gate, the added lenses and the accounts, and only `decides` is still refused at the route. Amended by [ADR 0220](0220-a-council-entry-names-an-agent-and-the-machine-picks-the-account.md): a seat and a member name no account, so nothing here about one holds any more.

Amends [ADR 0180](0180-a-council-review-keeps-the-seats-it-started-with.md) and [ADR 0096](0096-a-settings-merge-keeps-every-copy-in-step.md).

## Context

[council-decisions.md](../specs/council-decisions.md) gives the council members who vote, lenses a person adds, a gate with a default and a value per project, and an account per seat. Its first issue stores them. Nothing reads them yet: a review still runs from its seats and `.dw/config.yml`. The page of today knows none of these fields, so its saves leave them out, and an older machine drops them from any copy it writes back.

## Decision

- The council's settings hold `members`, `lenses` and `gate` beside the seats, in either shape the seats have. Each is left out when it is empty, so a council with none of them is sent as it was before.
- A member has a seat's type and no lens. A seat and a member can both name an `account`.
- A lens a person adds has an id the daemon makes. A seat names it by that id, in the place of a built-in lens's key. So a lens key this build does not know is still an unknown lens, as ADR 0180 has it, and a lens id is not one.
- A lens keeps its name. A person removes it and adds another to change the name. Names are compared without case, and the three built-in names are taken.
- A save that leaves out `members`, `lenses` or `gate` keeps what is stored, and an empty one clears it. The edit carries which of them its sender left out, and the acting coordinator fills those from what it holds when the edit lands. A save made from an old read therefore undoes nobody's change.
- A list of seats or members still replaces the list whole. The one thing it can lose without knowing is an account, so a list in which any entry leaves `account` out is refused while a stored entry has one.
- `COUNCIL_MEMBERS_SINCE` gates members, added lenses, accounts and a gate that is set. It says that a machine can hold these values and pass them on, not that it obeys them. One constant is enough for that, because all four arrive in one build. An edit that adds them is refused while a listed machine is below `COUNCIL_MEMBERS_SINCE`, and a machine below `COUNCIL_MEMBERS_SINCE` is not listed while the council holds one. Clearing them waits for no machine. The issue that makes the gate, a seat on an added lens and an account work adds `COUNCIL_GATE_SINCE`, which gates using them.
- A machine below `COUNCIL_MEMBERS_SINCE` can pass on a council a newer machine changed, without what it cannot read. When that may have happened, the receiver keeps the whole council it holds, with its stamp, and takes the change from a machine that can carry it. A seat that comes back unchanged except for its account gets the held account.
- A project's own gate value is one of the values a merge puts back when an older machine dropped it, as its model and effort are.
- What does not work yet is refused at the route, not in the wire type: a gate or a project value other than `off`, a seat on an added lens, and an account. `decides` is refused as a default for good. The coordinator can already read and pass them on, so the next issue does not change how they are stored. It opens the route, and refuses to turn them on while a listed machine is below `COUNCIL_GATE_SINCE`, since a machine at `COUNCIL_MEMBERS_SINCE` alone holds them and ignores them.
- Whether a list is ready and whether the council can answer are two functions over the machines' own records. They return an answer and store nothing. They read only what does not pass on its own: a machine that is busy, paused or offline, and an account at its limit, still count.

## Consequences

- A machine that has not yet seen a gate the acting coordinator holds cannot mark it as kept when it passes on a project's edit. Only `off` can be stored today, which reads the same as no value, so nothing changes. The issue that opens the gate has to keep this in mind.
- A person sees and changes the members in Settings → Council, the seats, lenses and default gate in Settings → Council Review Gate, and a project's own gate in Settings → Projects. When this was decided, the routes were the only way to them.

## Code

- `crates/foundry-proto/src/settings.rs`: `CouncilSettings`, `CouncilSeat`, `CouncilLens`, `AddedLens`, `CouncilGate`, `KeptCouncil`
- `crates/foundry-proto/src/ids.rs`: `LensId`
- `crates/foundry-proto/src/factory.rs`: `ProjectFactory`
- `crates/foundry-proto/src/messages.rs`: `COUNCIL_MEMBERS_SINCE`
- `crates/foundryd/src/coordinator/edit_rules.rs`
- `crates/foundryd/src/coordinator/merge.rs`
- `crates/foundryd/src/api/council_settings.rs`
- `crates/foundryd/src/api/council_settings/lenses.rs`: `refuse_removing_a_used_one`
- `crates/foundryd/src/api/factory/settings.rs`: `GATE_NOT_YET`
- `crates/foundryd/src/factory/council/ready.rs`: `cannot_answer`
