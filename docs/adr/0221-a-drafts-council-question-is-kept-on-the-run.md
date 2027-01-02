# 221. A draft's council question is kept on the run's Director record

Status: accepted, 2027-01-02

Amends [ADR 0219](0219-the-council-answers-a-question-in-one-gate-slot.md): a question can also come from a run's draft, and its state is then not in the Director thread.

## Context

The council is asked about a run's missing information, either because the project asks it before every answer or because the Director is unsure ([council-decisions.md](../specs/council-decisions.md), CD3; [director-acts.md](../specs/director-acts.md), "The Director's other work"). ADR 0219 keeps a question on a `council` action in the Director thread. A draft has no action there: it belongs to a run, and its state is the run's Director record, which the project's pass moves. The specs do not say where such a question is kept, who writes it, or how the council's choice becomes a draft.

## Decision

- The question, its choices, the votes and the decision are kept in `council` on the run's Director record. The record is in its `waiting` state while the council has the question.
- Two writers share the record and never the same fields. `Asking`, which already runs every question, writes only the votes, the machine, the choice and the reason. It writes them only while the record is the version it read, and reads again when it is not. The pass alone moves the record's state.
- Questions from the thread and from drafts share one queue, one gate slot and the limits of ADR 0219. One council runs at a time.
- The session that asks does not write the draft. Once the council decides, a second session is started, told the question and the choice, and its answer becomes the draft. It goes through the same checks as any draft, and a person sends it. A second session that asks the council again sends the run to the person.
- With the project's switch on, an `answer` from the first session is not used: the run goes to the person. So no draft can exist that the council was not asked about.
- With the switch on and a council that cannot answer, no session starts. The run goes to the person with the reason the council cannot answer. With the switch off, the first session is not told about the council, and an unsure Director goes to the person as before.
- A session that must be told to ask the council, or told its choice, never starts on a machine whose Foundry is older than `COUNCIL_FIRST_SINCE` or has not said what it is. The run stays as it is, with a reason that names the machine, and the session starts once the machine is updated. When another machine is new enough, the session is placed there, and waits for it while it is busy.
- A run that waits this way holds no gate slot. When the second session is lost, the run goes back to waiting and the session is started once more.
- The switch is read when a session starts. Changing it while a question is open changes nothing for that question.
- The question is shown on the run's peek. Settings → Council goes on showing only questions from the Director's conversation.
- A question whose run no longer waits for it is stopped, and frees its gate slot.

## Consequences

- A run puts at most one question to the council for each stop. A later stop is a new record and can ask again.
- A question rests while the Director is paused or its answers to missing information are off: its council is stopped and its votes so far are cleared. Afterwards the same question is asked again from the start, with its full wait, so a pause can cost a second council.
- A decided question costs a second Director session.
- A draft can wait as long as ADR 0219 lets a question wait, while the run is already waiting for a person. A person can answer on the issue at any time, which ends the question.

## Code

- `crates/foundry-proto/src/factory.rs`: `DirectorQuestion`, `DirectorRecord`, `HeldDraft`
- `crates/foundryd/src/factory/director.rs`: `COUNCIL_LINE`, `Council`, `first_message`, `allowed`
- `crates/foundryd/src/factory/director_records.rs`: `keep_question`
- `crates/foundryd/src/factory/director_thread/asking.rs`: `Asking`, `Home`, `draft_key`
- `crates/foundryd/src/factory/runs/directing.rs`: `Council`, `WAITS_FOR_THE_COUNCIL`, `CANNOT_BE_TOLD`, `waits_for_room`
- `crates/foundryd/src/factory/runs/directing/drafter.rs`: `ASKED_TWICE`
- `crates/foundryd/src/factory/council/ready.rs`: `cannot_settle_drafts`
- `crates/foundryd/src/factory/worker.rs`: `DirectorCouncil`, `DirectorResult`
- `web/src/CouncilQuestion.tsx`: `CouncilQuestion`
- `web/src/flow/FlowPeek.tsx`: `DraftCouncil`
