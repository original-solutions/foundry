# 109. A gate waiting for room goes before every new claim

Status: accepted, 2026-12-11

## Context

A run whose gate found no room, a busy fleet or no free gate slot, waited and asked again next pass. A claim of the same or another project's pass could take the machine or slot that freed in between, so a gate could wait behind any number of new runs, and of two waiting gates the younger could go first. Finishing work already started should come first.

## Decision

The `Book` in `pass/book.rs` keeps a gate queue, shared by every project's pass.

- An entry is one run whose gate or review step waits for room: a busy `Waiting`, or `Queued` for want of a gate slot. It holds the run, whether it needs a machine or only a slot, its login, whether it needs review-gate, the protocol floor its own placement applies, and when it began to wait, in milliseconds. The floor is `REVIEW_SETTLES_SINCE` for a gate that hands settles to the next review, `RULING_UNNAMED_SINCE` for a ruling that would post as a login a build session can hold, and none otherwise.
- The first pass a gate waits for an attempt records `gate-queued <attempt> <gate|review> <ms>` once, and a later attempt records a new step, and so does a later wait in the same attempt once a gate or review has been requested. A run still in the queue whose `limits.minutes` clock runs again records the step again with the time it first queued, so the clock stops and the run keeps its place. Only a run still building is seeded. After a restart the book is seeded from these steps, so the order comes back. The step does not hold the floor, so a seeded entry has none, and keeps every machine its need allows, until its project's next pass refreshes it.
- The queue is ordered oldest first, ties broken by run id, and a new entry goes behind every entry already in it.
- An entry leaves when its gate or review is placed, or when the run leaves its gate step any other way. A rival ignores an entry its project has not refreshed across two of the rival's passes, as it does a waiting mark.
- A claim's placement passes over every machine a waiting gate that needs one could take (it holds the gate's login, review-gate when the gate needs it, and the protocol, the entry's floor included), as `<machine>: kept for a waiting gate`. When every machine was passed over for that, the issue waits with `waiting behind <n> gate(s)`. A gate waiting only for a slot keeps no machine, even from a younger gate that already took a slot. A claim that reuses its triage run's slot is held back too. Feedback rounds and resumes are not held back for a gate, and nor is a claimed run that needs a machine.
- A gate is placed under the book's lock, counting the placements the book holds, and only on a machine no older live entry could take and would compete for there. A gate session ignores a machine's session limit, as a gate and a review do: it is placed however many sessions the machine has, whatever they are doing and whichever runs they belong to. The placement does not tell an idle build session from a working one. A run's build session stays open, idle, until the run finishes, so a gate session held to the limit could wait for good behind its own run's session or a sibling's. A paused machine, a session limit of 0, still takes no gate session, and a claim still counts the gate sessions the book holds and the machine's samples count. A gate session waiting for room keeps no machine from a younger local gate or review; it keeps its machines from younger gate sessions and from every claim. A freed gate slot goes to the oldest entry waiting for a slot, a gate at a host included. A gate placed in a review terminal is held on its machine until a newer sample counts its session, or until its placement went nowhere: the run's ledger shows no gate session in flight and no workspace for it.
- A busy wait says `waiting for room, <k> of <n> in the gate queue`, then why each machine was passed over.

The cost is accepted: every machine a gate waiting for one could use is closed to new claims until that gate is placed or leaves the queue, even when the gate goes to another of those machines, and a claim can wait behind another project's gates. A machine at its session limit can take gate sessions past it, up to the fleet's gate slots. Only its load, its free disk and a pause bound them, and its load sample lags.

## Code

- `crates/foundryd/src/factory/pass/book.rs`: `Queueing`, `for_gates`, `enqueue`, `take_gate`, `seed`, `leave`
- `crates/foundryd/src/factory/placing.rs`: `Floor`, `ForGates`, `GateRoom`, `could_take`, `place_check`, `place_claim`
- `crates/foundryd/src/factory/runs/gating.rs`: `queued`, `waiting_for_room`
- `crates/foundryd/src/factory/ledger/steps.rs`: `GateQueued`
