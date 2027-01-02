# 221. The council votes on an unsure ruling before a person

Status: accepted, 2027-01-02

Amends [ADR 0153](0153-an-unsure-director-asks-a-person-one-question.md): a person is asked only what the council did not decide. Amends [ADR 0219](0219-the-council-answers-a-question-in-one-gate-slot.md): a question can also come from a ruling.

## Context

A ruling of `unsure` stopped the run until a person answered ([arbiter.md](../specs/arbiter.md), A6). The council now answers the Director's questions in the thread, and [director-acts.md](../specs/director-acts.md) says the same council serves its rulings. It does not say where a ruling's question is kept, what the members are shown, who posts a ruling no session made, or what the person is told when the vote decides nothing.

## Decision

- The question is a `council` action on the event that says the ruling was saved. It is written in the same transaction as `ruling-saved`, so a ruling asks once, and a coordinator that takes over reads the votes from the same record. The queue, the gate slot and the time limits are those of ADR 0219.
- An action that carries a `commit` is a ruling's question. Its members' worktree is at that commit, not at the default branch. It gets no turn of the Director's conversation after the vote, because the run acts on the answer itself.
- Each `unsure` finding is its own question with two fixed choices, that it stands and that it is wrong. Findings are not joined in one question, because one vote can name only one choice.
- Foundry writes the brief from the finding and the build session's objection. The Director's own question and its reason stay out of it, so that the members are not led. The page shows the reason beside the votes.
- The question for a person is written on the run before the council is asked, and is hidden while the council votes. A build from before this decision that takes over in the middle of a vote finds that question and asks the person.
- The coordinator posts a ruling the council decided, in the comment a ruling posts and with the same login and the same search for an earlier one. No session made this ruling, so no worker has it to post.
- The text of a comment the coordinator would post again is compared whole with what the login has already posted, and the same text is not posted twice. What is posted has the marker's commit hidden, so the marker alone does not find it. When a build session can hold the login, only the same whole text counts as an earlier ruling, because that session could have posted any other.
- The project's own effective **Disputed finding** decides whether the vote goes on and whether its decision is posted, as it decides whether the Director is asked.
- A council with an Antigravity member does not run on a commit whose pull request changes a file Antigravity follows as an instruction, as ADR 0173 says for a review. The person is asked.
- The run's card says the council is voting. It no longer says that the Director is ruling.
- The council's choice is applied only when it leaves no finding `unsure`. Otherwise the person is asked only about the findings still `unsure`, and the decided ones are kept as ADR 0153 keeps certain rulings.
- When GitHub refuses the post for good, or the ruling is ended by Pause or by **Disputed finding** `off` during the vote, the person is asked about the ruling as the Director gave it, with the votes and the reason. A passing GitHub error is tried again at the next pass. A pull request head that moved ends the ruling as it ends any other.
- The work clock stays stopped from the ruling's ask until the council's ruling is saved.
- A listed machine known to be below `RULING_COUNCIL_SINCE` sends the ruling to the person.

## Consequences

- A disputed finding can be settled with no person. The comment says so, and an instructor's comment changes it.
- A run can wait up to two hours on a vote: 60 minutes for a machine and 60 for the members. Several `unsure` findings are voted on one after another, so their waits add up.
- A vote lost to a summary of the thread goes to the person, and the members are not asked again.

## Code

- `crates/foundry-proto/src/messages.rs`: `RULING_COUNCIL_SINCE`
- `crates/foundry-proto/src/director_thread.rs`: `DirectorAct`, `DirectorEvent`
- `crates/foundryd/src/factory/runs/ruling_council.rs`: `acts`, `read`, `decided_note`, `STANDS`, `WRONG`, `WAITS`
- `crates/foundryd/src/factory/runs/ruling.rs`: `council_asked`, `council_ends`, `post_decided`, `waits_on_the_council`, `unforgeable`
- `crates/foundryd/src/factory/runs/question.rs`: `same_text`
- `crates/foundryd/src/api/council_question.rs`: `followed`
- `crates/foundryd/src/api/council_review.rs`: `instructs`
- `crates/foundry-proto/src/factory.rs`: `RunActivity`
- `crates/foundryd/src/factory/director_thread.rs`: `asked_by`
- `crates/foundryd/src/factory/director_thread/asking.rs`: `SPLIT`, `TO_A_PERSON`
- `crates/foundryd/src/factory/arbiter.rs`: `comment_noting`
- `crates/foundryd/src/factory/decision.rs`: `About`
