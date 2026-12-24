# 151. An unsure Director asks a person one question, and a line on the pull request answers it

Status: accepted, 2026-12-24

## Context

When the Director ruled `unsure` on a disputed finding, the run stopped with every ruling listed in the stuck comment. The comment said neither what to post nor where. The certain rulings beside the unsure one were dropped, so a person decided those again. Setting `factory:ready` started a run with the finding still open, and that run met the same dispute.

`docs/specs/stuck-runs.md`, B2a, asks for one question, its choices, and an answer a person can give on GitHub alone. Review-gate reads `settle` lines on a pull request and knows no other form. A finished run's ledger takes no more steps, so the answer cannot be written on the run that asked.

## Decision

- `factory/decision.rs` is the one definition of a person's decision: the lines the session writes, the fallback choices, the comment, the lines a person pastes, the marker, and the comment that points back to an open question. No other file spells any of them.
- An `unsure` finding always has a question with two to four choices, each tagged `settle` or `fix`. Fewer than two usable choices are replaced by both fallbacks, not topped up, because one odd choice beside one stock choice reads as a recommendation. A worker that sends no question gets the fallback from the coordinator, so an older worker needs no floor.
- The question is a step on the run that asked, `director-asked`. The answers are a step on the run they start, `director-answered`, which repeats the question so that it can be read without the earlier run.
- An answer is read only from the pull request's conversation, only from an instructor, and only when it is written after the stop. The newest line for a finding counts. The Director login is not an instructor, so the factory's own `settle` lines answer nothing.
- `factory:ready` with a question open is held where the issue is claimed, before an attempt is spent. The label goes back to `factory:stuck` and the factory posts one comment that points to the question. The pointer does not carry the marker, since it asks nothing new.
- The certain rulings wait for the answer instead of being applied at the stop. A `wrong` one posted at once would settle a finding on a pull request that may yet change. The coordinator posts them as the Director login when the question is answered, in the same marked comment a ruling posts, so a second try finds the first and posts nothing. With no Director token on the coordinator the claim waits and the project's status says why.
- `<!-- foundry-decision <N>-<attempt> -->` is a marker of its own, apart from `foundry-arbiter`, because a reader such as the merge queue must tell "a person must decide" from "the Director decided".
- The web reads `RunDecision` on a live run and on a held-up one, behind `DIRECTOR_QUESTION_SINCE`.
- A run stopped `arbiter-unsure` with no `director-asked` step stopped before this decision. It is answered as it was then, and `factory:ready` starts it.

## Consequences

- An instructor who answers and forgets the label sees nothing happen. The comment says to set it.
- **Resume** in the web continues the build session without asking whether the question is answered, as it did before. Only `factory:ready` and **Retry** are held.
- A `fix` line settles nothing. If the build session does not fix the finding, the next review round raises it again.
- The coordinator now posts with the Director's token itself for a ruling, which only a worker did before.

## Code

- `crates/foundryd/src/factory/decision.rs`: `questions`, `complete`, `decided`, `comment`, `pointer`, `answers`, `open`, `marker`, `is_marker`
- `crates/foundryd/src/factory/runs/question.rs`: `hold`, `given`, `waive`, `answered_paragraph`
- `crates/foundryd/src/factory/runs/ruling.rs`: `ask_person`
- `crates/foundryd/src/factory/ledger/steps.rs`: `DirectorAsked`, `DirectorAnswered`
- `crates/foundryd/src/factory/runs/activity.rs`: `decision_now`
- `crates/foundryd/src/factory/arbiter.rs`: `first_message`
- `crates/foundry-proto/src/factory.rs`: `RunDecision`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_QUESTION_SINCE`
