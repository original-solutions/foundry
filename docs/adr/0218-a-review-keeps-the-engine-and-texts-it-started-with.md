# 218. A review keeps the engine and texts it started with

Status: accepted, 2027-01-02

## Context

**Built-in review** chooses between the Python program and Foundry's own personas ([review-gate.md](../specs/review-gate.md)). It is a shared setting, so a person can change it, or a prompt, while a review runs. A review is also tried again when it could not run, sometimes by another coordinator, and its gate workspace was placed before the review began. A review that changed engine or prompts between two tries would be a different review of the same commit under one number.

The personas are sessions of the daemon. Terminals outlive a daemon's restart, but the task that reads their answers does not.

## Decision

- **What is written.** Before the start call, a run writes the shared rules, the checker's prompt and every persona, for that request. Each text has a `review-prompts` step of its own, because the ledger keeps only the last 64 KB of a text and all of them together can be longer. The last step says how many personas there are, so a set that was not written whole counts as not written. A review whose run has no such set is a review by the Python program.
- **Which engine a request has.** A request with a whole set uses it. A retry of a review that started on the same attempt and commit, and could not run or was dropped, uses what the first one had: its texts, or the Python program when it had none. Any other review reads the settings.
- **A start that was refused fixes nothing.** No review ran, so the next try reads the settings again. A person who switches off a persona that a machine does not know frees the run that way.
- **Placement is written too.** A gate session that is placed for the built-in review writes `gate-session-built-in`, because its machine may have no checkout. When such a machine has none, its review is a built-in one, also after the switch is turned off. The other choice would be a review that can never run there.
- **No fallback (RG1).** A machine that is below `BUILT_IN_REVIEW_SINCE`, or does not know a persona that is on, refuses, and the review could not run. It never runs the Python program or the other personas in its place.
- **Review seats have a mark of their own.** The sessions of a review are marked `review-seat`, not as council seats. When the daemon starts it ends every session with that mark, since nothing reads its answer any more. A council's seats are left as they were.
- **Review seats are left out of the count of live sessions.** A machine's sample carries that count, and its session limit is checked against it, so the sessions of a review keep no build or task away. A record is a seat's when it has `review` and no `resumed_from`: a review session that a person resumes is that person's and counts. The daemon of the machine makes the count, so no other machine needs to know the rule.
- **A refusal is shown without the token.** The worker's words go in the run's record for a built-in review, so the token of that start call is hidden in them by value. The store's hider does not know a token that was minted for the one round.
- **The review's own files leave the worktree while personas read it.** The personas can read the whole worktree, and the blind reader must not see the pull request's words or the earlier findings. The round keeps the request and state files in memory, removes them before the first session, and puts them back for the post. It does the same with the gate session's receipt, which quotes the issue's criteria. A file found there when the last session ends is one a session wrote, and the review is lost. The request of a built-in review leaves out the title and the body.
- **Every GitHub call is inside the step's time.** The post and the read of the state make many calls, so the limit is checked before each, and not only before the first. A post cut short there writes nothing twice on the next try (ADR 215).

## Consequences

- A prompt edited to fix a review that keeps failing reaches a review that was refused, but not the retries of one that started. It counts from the next commit or attempt.
- The run's record holds the texts of each built-in review. Each text is at most 16 KB.
- A review that was running when the daemon restarted is lost, and is tried again from the start.

## Code

- `crates/foundryd/src/factory/runs/gating/reviewing.rs`: `review_prompts`, `below_built_in_review`, `start_review_session`
- `crates/foundryd/src/factory/runs/gating.rs`: `retry_of`, `placed_for_built_in`, `mark_reviewer`
- `crates/foundryd/src/factory/ledger/steps.rs`: `ReviewPrompts`, `GateSessionBuiltIn`
- `crates/foundryd/src/factory/placing.rs`: `built_in_review`
- `crates/foundryd/src/review_prompts.rs`: `known_here`
- `crates/foundryd/src/review_prompts/parts.rs`: `Part`, `Unwhole`
- `crates/foundryd/src/api/live_review.rs`: `LiveReview`
- `crates/foundryd/src/sessions/factory.rs`: `ReviewSeat`, `end_review_seats`
- `crates/foundry-proto/src/record.rs`: `is_review_seat`, `counts_toward_session_limit`
- `crates/foundryd/src/store/mod.rs`: `live_session_count`
- `crates/foundryd/src/workspaces/built_in.rs`: `BuiltInSteps`
- `crates/foundryd/src/review_gate/on_github.rs`: `OnGitHub`, `Within`
- `crates/foundryd/src/api/review_round.rs`: `Pinned`, `put_away`
