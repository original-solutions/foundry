# 219. The council answers a question in one gate slot

Status: accepted, 2027-01-02. Amended by [ADR 0220](0220-the-council-runs-with-the-members-that-are-available.md): the members that are available answer, and members on fewer than two models decide nothing

Amends [ADR 0195](0195-the-council-s-members-lenses-and-gate-are-stored-before-they-work.md): the members it stores now answer.

## Context

An unsure Director asks the council's members, and their vote answers it ([director-acts.md](../specs/director-acts.md), DA18 to DA21; [council-decisions.md](../specs/council-decisions.md), CD1, CD2 and CD10). Each member is a session, so a question needs a machine, and the same machines run pull request reviews. The specs say how long a question waits and who votes. They do not say what holds its place, what ends it when its machine fails, or what becomes of a decision whose comment cannot be posted.

## Decision

- A member's session is a council seat's session with no lens. It starts with the same arguments and is held by the same checks. The two turns, their time limits and the check that a worktree is unchanged have one owner, `seat_turns.rs`, which a council review and a question both use.
- A question's state is the `council` action's own record in the Director thread. It keeps when its turn came, its machine, when that machine was given it, how often one gave it back, each vote and the choice. Nothing else stores it, so a coordinator that takes over carries on from the record.
- All members of a question run on one machine, and the question takes one gate slot there. It is placed behind every pull request gate that waits, so a review goes first.
- A listed machine known to be below `COUNCIL_ASK_SINCE` sends the question to the person at once. A machine whose version is not known, because it is offline, does not. The machine the question is placed on must be online.
- No member holds a GitHub token. While the project's factory is on, the machine must hold one of the project's logins, because it fetches the members' worktree with it. Otherwise the question needs no login.
- A question waits at most 60 minutes from its turn for a machine or an account. A machine that refuses the start, or finds no free account, gives the question back, and it is asked again 5 minutes after it was given out, not at every look. The members have 50 minutes, as a review has. The coordinator gives up 60 minutes after it gave the question to the machine: those 50 minutes and 10 to set the worktree up. Until then a machine that does not answer keeps the question, because its members may still be voting.
- A question names at most ten issues and runs, so that its brief and the reads for it stay bounded.
- The turn after a decision carries the place of the question it serves. Its actions are refused on any issue or run the question did not name. When one of them fails, the turn that reports it carries the same place.
- A question with no decision gets a turn that can take no action, in which the Director puts the question to the person.
- A decision is posted once on each issue whose build it alters, under a key made from the question's place. When the comment cannot be posted the action still counts as done, and its result says that the comment is missing. The action has already happened, so calling it refused would be false.
- The Council page shows the newest question the council decided. With none decided it shows the newest one asked. With none asked it shows the example vote.

## Consequences

- A busy fleet can use up a question's 60 minutes on pull request reviews. The question then goes to the person with the reason it waited.
- A machine that goes offline while its members vote holds the next question for up to 60 minutes from when it was given the question.
- A change to how a seat's turn is read or timed changes both a review and a question.

## Code

- `crates/foundry-proto/src/messages.rs`: `COUNCIL_ASK_SINCE`
- `crates/foundry-proto/src/director_thread.rs`: `CouncilAsked`, `CouncilVote`
- `crates/foundryd/src/api/seat_turns.rs`: `Turns`
- `crates/foundryd/src/api/council_question.rs`: `Questions`
- `crates/foundryd/src/factory/director_thread/question.rs`: `brief`, `answer`, `decided`
- `crates/foundryd/src/factory/director_thread/asking.rs`: `Asking`, `WAIT_WITHIN`, `ANSWER_WITHIN`, `SETUP_WITHIN`, `ASK_AGAIN_AFTER`
- `crates/foundryd/src/factory/pass/book.rs`: `place_question`, `hold_question`
- `crates/foundryd/src/factory/placing.rs`: `tokenless`
- `crates/foundryd/src/api/council_settings.rs`: `newest_question`
