# 180. A council review keeps the seats it started with

Status: accepted, 2026-12-30. Amended by [ADR 0195](0195-the-council-s-members-lenses-and-gate-are-stored-before-they-work.md): a save whose seats leave out a stored account is refused, and a lens a person adds is named by its id. Amended by [ADR 0209](0209-the-factory-follows-the-council-s-gate.md): the kept seats hold each added lens's id, name and question, and seats that are not ready are a could-not-run, not a wait. Amended by [ADR 0220](0220-the-council-runs-with-the-members-that-are-available.md): only the seats that are available start, and the step also keeps why the others did not

## Context

The council was three seats, one per lens, and the number was written into the settings type, the review's result, the merge rule, the ids of a shadow review and the page. Issue #2574 makes it a list of any length, in which several seats can share a lens. Three things then have no fixed answer: which seats a review must hear from, what a machine from before the list reads, and which finding ids a review can use.

## Decision

- A review writes the seats it started, in order, in a `council-seats` step of its run, with whether it is the review or a shadow review. The result, the merge rule and the card read that list. None of them reads Settings, so a change there while a review runs changes nothing about it.
- A review whose worker answers that it waits has no seat still open: the worker ended any seat it had already started, and that seat gave no verdict. So the review is started again with the seats Settings names then, so a person can free a waiting review by changing the seat it waits for, and it records those seats again when they differ. The list recorded last counts. The check for a free machine and the start read one same list. A start no machine answered is sent again with the seats on the record, because a seat may be open. A shadow review always keeps the seats it first recorded: the ids it left room for depend on them.
- A review with no such step is from a build before it, and needs three verdicts, one per lens. A verdict list that does not match the seats, in number or in the order of their lenses, is a could-not-run, never a pass.
- The council is one list in the code. On the wire and on disk it has two shapes. A council of one seat per lens is put in lens order and written in the old shape, one key per lens, so an older machine reads it. Any other council is written as `seats`, and `COUNCIL_LIST_SINCE` holds back the save and the listing of a machine below it.
- A copy that holds both shapes is read by its `seats`. An empty `seats` in a stored copy reads as no list, so the council is never empty. A save of an empty list is refused.
- A save of a list replaces it whole: a seat that names no `agent` or `codex` has none. The old body of three keys still keeps what a seat holds when the body leaves it out, because pages from before the list send it.
- A seat has no id of its own. It is told apart by its label, which is the lens, and a number in list order when the lens has more than one seat.
- A shadow review leaves room for the ids of each earlier review whose result it cannot read yet: the finding limit, for each turn and each seat that review started with.
- A posted record that is too long for GitHub loses text, never a verdict or an id. The findings' text is cut to an equal length first, and their places and text are left out if that is not enough. The one exception is a record whose ids alone do not fit: its list stops and says how many more findings there are. No decision reads the comment, so none is lost.
- The message that opens turn 2 is cut the same way to fit one message, but it never leaves out a seat or an id, because each seat must answer every finding. When the ids alone do not fit, the review is a could-not-run.
- The coordinator reads a council's result back up to 4 MB, not the smaller limit of the other files it reads. A larger result is a could-not-run that says why, not a lost review.
- A lens a later build added reads as unknown. The seat stays in the list and the rest of the settings copy is kept. A save or a review that holds such a seat is refused.

## Consequences

- A review in flight while a machine is updated, whose council was also raised above three seats, has no seats on its record and reads as could-not-run. It is asked again.
- A lens with no seat never stops a review from passing. It stops the factory from merging, so a person decides.

## Code

- `crates/foundry-proto/src/settings.rs`: `CouncilSettings`, `CouncilSent`, `LensSeat`, `CouncilLens`
- `crates/foundry-proto/src/messages.rs`: `COUNCIL_LIST_SINCE`
- `crates/foundryd/src/factory/ledger/steps.rs`: `CouncilSeats`, `CouncilSeatStart`
- `crates/foundryd/src/factory/runs/gating/reviewing.rs`: `record_seats`, `restart_council`
- `crates/foundryd/src/factory/runs/shadow.rs`: `ids_kept`, `seats_of`, `SEATS_OF_AN_OLD_RECORD`
- `crates/foundryd/src/factory/council.rs`: `follow_up_within`
- `crates/foundryd/src/factory/council/merge_rule.rs`: `NO_LENS`
- `crates/foundryd/src/factory/council/comments.rs`: `TEXT_IS_CUT`, `ONLY_IDS`
- `crates/foundryd/src/factory/file_read.rs`: `COUNCIL_RESULT_CAP`
- `crates/foundryd/src/api/factory/worker.rs`: `carried_whole`, `result_too_large`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `SeatList`
- `crates/foundryd/src/api/council_settings.rs`
- `web/src/SettingsCouncilGate.tsx`
- `web/src/flow/gateLog.ts`
