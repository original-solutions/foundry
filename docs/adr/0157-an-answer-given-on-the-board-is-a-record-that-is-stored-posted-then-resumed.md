# 157. An answer given on the board is a record that is stored, posted, then resumed

Status: accepted, 2026-12-25

## Context

[ADR 0153](0153-an-unsure-director-asks-a-person-one-question.md) lets a person answer an unsure Director with a line on the pull request, then `factory:ready` on the issue. A person who has not read the docs has to find the pull request, copy the line in the right form, and remember the label.

`docs/specs/stuck-runs.md`, B2b, asks for the same answer from the board in one place. Three things then happen on two services: the answer is kept, a comment is posted and a label is changed. Any of them can fail with the others done, two people can press at once, and the coordinator can move between them. The run that asked has finished, so its ledger takes no more steps.

## Decision

- The answer is a record of its own, `run_answer`, one per run. It holds what was answered, the address of the posted comment, whether the run was resumed, and which part failed and why. It is not a ledger step, because a finished run's ledger takes none.
- The order is store, post, resume. A post with no stored answer could not be told from another person's, and a resume before the post would start a run that finds the question open. **Retry** reads the record and goes on from the first part that is not done, so it takes no answers.
- One run takes one answer. The record refuses a second one, and a guard on the run refuses a press while another is being sent. Both people are told that the question is answered.
- Before it posts, the coordinator looks for a comment by the Director login with the run's marker. A post that reached GitHub and lost its reply is found, and nothing is posted twice. The record keeps each login a post was tried under, and all of them are searched, so a change of the Director login between two tries does not hide the first. A comment found with other words than the answer's is not taken as its post. The words compared are the answer's as the poster sends them, since it hides secrets and long mixed words before a comment leaves.
- A project that names no Director login posts the answer through its own GitHub connection: the GitHub App's bot where the App serves the repo, else the first of the project's logins with a usable token. A named Director login never falls back to it. When Foundry cannot post, because the named login is refused, the coordinator has no token for it, or no login is named and either the project's connection cannot post or no machine that can take its reviews speaks `REVIEW_SETTLES_SINCE`, nothing is stored. The control gives the lines to paste, and the person answers as ADR 0153 says. A failure that may pass, such as GitHub not answering, stores the answer and is retried.
- This amends ADR 0153, which reads an answer only from an instructor's comment. The posted comment still answers nothing by being read, whoever posted it: it carries the factory's marker, and a comment with that marker is never read as an instructor's. A Director login is not an instructor, but the project's own login, which posts when no Director login is named, can be one. The coordinator reads the record instead, and only once it has a posted address. It takes the place of the posted comment among the instructors' comments, so the newest answer to a finding counts whichever way it was given.
- The comment that posts an answer carries the same marker as the question, `<!-- foundry-decision <N>-<attempt> -->`. `factory/decision.rs` stays the one definition of the marker, the lines and both comments.
- The answer needs a fleet in which every machine reads the record, `RUN_ANSWER_SINCE`. With an older machine present, the coordinator could move to it and the answer would be lost, so the coordinator stores nothing, and the control says which machine to update and gives the lines to paste. When the acting coordinator is itself the older machine, it cannot give them: the control shows the question the card already holds and points to the factory's comment on the issue, which has the lines.
- The card, the peek and One by one mount one component and share one draft, so a choice made in one is there in the others. The draft is in the page's memory, as an unsent reply in One by one is.
- While the question is open, the card has no **Retry** of its own. It would set `factory:ready`, which the claim holds until there is an answer.

## Consequences

- A reload drops an answer that was not sent.
- An answer cannot be changed on the board once it is given. An instructor can still write a newer line on the pull request before the run is claimed.
- A person who answers on the pull request while the control is open is not seen by the control. The board's answer, posted later, counts.
- A release from before `run_answer` cannot read its rows, and one of them stops the factory records that machine has still to send. `docs/install.md` says how to go back.
- Anyone who can open Foundry can answer as the project's Director login, or as its own connection when it names none, as anyone can already press **Retry**.

## Code

- `crates/foundryd/src/factory/runs/answering.rs`: `Desk`, `Answering`, `go_on`, `post`, `resume`, `poster`, `behind`, `cannot_post`
- `crates/foundryd/src/factory/run_answers.rs`: `RunAnswers`, `tried_under`
- `crates/foundryd/src/factory/decision.rs`: `accept`, `answered_comment`, `is_answered_comment`, `is_answered_with`, `lines_to_paste`, `line_of`
- `crates/foundryd/src/factory/runs/question.rs`: `given`
- `crates/foundry-proto/src/factory.rs`: `RunAnswerRecord`
- `crates/foundry-proto/src/messages.rs`: `RUN_ANSWER_SINCE`
- `web/src/flow/DecisionPart.tsx`: `DecisionPart`, `decisionOf`, `questionOf`
- `web/src/flow/decisionDraft.ts`: `usePicks`, `forgetPicks`
