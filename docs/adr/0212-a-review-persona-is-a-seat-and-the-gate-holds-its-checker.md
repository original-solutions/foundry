# 212. A review persona is a seat, and the gate's own code holds the checker

Status: accepted, 2027-01-01. Amended by [ADR 0216](0216-a-review-keeps-the-engine-and-texts-it-started-with.md): the factory uses the review while **Built-in review** is on, edits reach it through the start call, and a restart ends the sessions of a review

## Context

Foundry reviewed pull requests with a Python program from another organisation's private repository. [review-gate.md](../specs/review-gate.md) replaces it with personas and a checker of Foundry's own. Until the factory uses them, `foundryd review-round try` starts one review by hand.

Council seats already are read-only sessions that the daemon starts, confines, watches and ends ([council.md](../specs/council.md), CN2). A second copy of that code could drift from the first, and a gap in either would let a session read what it must not.

## Decision

- **What is replaced (RG1).** The review gate takes over reading the state, the review and the post, and nothing else. This change holds the review. The Python path in `workspaces/review.rs` works as before, and nothing in the factory uses the new review yet.
- **Where it comes from (RG2).** The prompts and the code are new. No text or code is copied from `tc-review-gate`, and its checkout was not read.
- **One owner for seats.** `Seats` in `seats.rs` opens, asks, watches and ends the sessions of a council and of a review. Each gives it a `SeatHost`. A review uses no second turn, no vote and no finding id of the council.
- **The checker is held in code (RG6).** The checker joins, drops, lowers and fixes findings. A lowered severity needs a quote that Foundry finds in the code or the issue. So does a drop, except one for a settled finding: that one must still be settled, and name the same lines. A fix needs, for each scenario joined in the finding, a quote from the code or a line the change removed. Words from the pull request's own text never count. An action that lacks what it needs has no effect, and the report says so. A join needs no quote, because it loses nothing: the one finding keeps the highest severity and every site, scenario and persona. An answer that leaves out a finding, gives one twice or adds one is not read.
- **No pass on part of a review.** A persona or a checker that fails twice ends the review `incomplete`, naming it. The answers of the others are not used.
- **A repo's own persona** is a `## Persona: <name>` section of the base's `.review.md`. The section's text is its prompt and its id is `review-md-` and the name in lower case, with a hyphen between words. No document gave a form before this one.
- **`try` runs the default prompts of the build,** not the edits the fleet holds, so that two machines on one build review a head the same way. Edits reach a review through the start call, which a later issue adds.
- **The gate's own code gets no hold.** A pull request that changes `review_gate/` merges by the same rules as any other. The installed build reviews it, so it cannot change its own review, but it does change later ones. This can be turned round with one rule that holds that folder.

## Consequences

- A change to how seats are confined changes the council and the review together.
- A review is as strict as `rules.rs` is, whatever a prompt says. A prompt can still make a review find nothing.
- The repo's `.review.md` is in the workspace like any other file, so the blind reader is not given it but could open it there.
- The daemon keeps a tried review in memory. A restart forgets a running one, and its workspace stays until a person archives it.
- A caller that leaves before the review's workspace is ready gets no review: the daemon archives the workspace and spends no model call. A caller that leaves later does not stop the review.

## Code

- `crates/foundryd/src/seats.rs`: `Seats`, `SeatHost`
- `crates/foundryd/src/api/live_seat.rs`: `start`, `look`, `send`, `end`
- `crates/foundryd/src/review_gate/run.rs`: `Review`, `ReviewHost`
- `crates/foundryd/src/review_gate/rules.rs`: `settle`
- `crates/foundryd/src/review_gate/quote.rs`: `Texts`
- `crates/foundryd/src/review_gate/prompts.rs`: `Prompts`, `own_persona`
- `crates/foundryd/src/api/review_try.rs`: `Tries`
