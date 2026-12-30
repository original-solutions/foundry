# 153. An unsure Director asks a person one question, and a line on the pull request answers it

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
- The certain rulings wait for the answer instead of being applied at the stop. A `wrong` one posted at once would settle a finding on a pull request that may yet change. The coordinator posts them under the project's Director login or, when that is blank, through the project's own GitHub connection, when the question is answered, in the same marked comment a ruling posts, so a second try finds the first and posts nothing. It makes the same check of the login a ruling makes, and looks for the earlier comment under that login. A ruling that a comment of this run or an earlier attempt already gives for this head is not posted again. A `wrong` ruling holds only for the head the Director read: when the pull request's head has moved, it is neither posted nor recorded as decided, and the next review can raise the finding again. With no Director token on the coordinator the claim waits and the project's status says why.
- A merge ends the question. The issue is then held by [ADR 0152](0152-a-merged-pull-request-holds-its-issue-until-an-instructor-edits-the-body.md) until an instructor edits it to what is still owed, so asking for an answer about the merged change as well would hold it twice, and the old rulings and answers are not about the work that is left. `factory:ready` after the edit starts a run that is told none of them, and no kept ruling is posted.
- A comment on the issue resumes no run while its question is open, because the question is answered on the pull request.
- An answer belongs to the run it starts. A person's Resume continues the same conversation, and its message does not repeat the answer. A replacement session started after an interruption, in the answered run or in a person's resume of it, is given the answer again. A run that carries on an earlier run's branch also records where it came from, so a resume is known by the comment floor only a resume writes. A later fresh attempt is told it only when no session was, or when it carries on the pull request the question was about. Once an attempt opened its pull request for review, or a newer answer exists, the older answer is not repeated: it would tell a session to do work that is done.
- `<!-- foundry-decision <N>-<attempt> -->` is a marker of its own, apart from `foundry-arbiter`, because a reader such as the merge queue must tell "a person must decide" from "the Director decided".
- The comment gives each ruling once. The stop's reason names the `unsure` findings, the decided list has the others, and the last output is the build session's message alone, so no ruling reads as the build session's words.
- The web reads `RunDecision` on a live run and on a held-up one, behind `DIRECTOR_QUESTION_SINCE`.
- A run stopped `arbiter-unsure` with no `director-asked` step stopped before this decision. It is answered as it was then, and `factory:ready` starts it.

## Consequences

- An instructor who answers and forgets the label sees nothing happen. The comment says to set it.
- **Resume** in the web continues the build session without asking whether the question is answered, as it did before. Only `factory:ready`, **Retry** and a comment on the issue are held.
- A `fix` line settles nothing. If the build session does not fix the finding, the next review round raises it again.
- The coordinator now posts with the Director's token itself for a ruling, which only a worker did before.

## Code

- `crates/foundryd/src/factory/decision.rs`: `questions`, `complete`, `decided`, `comment`, `pointer`, `answers`, `open`, `marker`, `is_marker`
- `crates/foundryd/src/factory/runs/question.rs`: `hold`, `given`, `waits`, `pull`, `waive`, `answered_paragraph`
- `crates/foundryd/src/factory/pass/stuck_comments.rs`: `stuck_session`
- `crates/foundryd/src/factory/github/mod.rs`: `ruling_poster`
- `crates/foundryd/src/factory/runs/ruling.rs`: `ask_person`
- `crates/foundryd/src/factory/ledger/steps.rs`: `DirectorAsked`, `DirectorAnswered`
- `crates/foundryd/src/factory/runs/activity.rs`: `decision_now`
- `crates/foundryd/src/factory/arbiter.rs`: `first_message`, `is_posted`, `asks_text`
- `crates/foundryd/src/factory/runs/resumed.rs`: `resumed_by_person`
- `crates/foundry-proto/src/factory.rs`: `RunDecision`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_QUESTION_SINCE`
