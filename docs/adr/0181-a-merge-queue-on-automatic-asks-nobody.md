# 181. A merge queue on Automatic asks nobody

Status: accepted, 2026-12-30. Amends [ADR 0165](0165-a-merge-queue-on-auto-merges-without-the-councils-evidence.md), [ADR 0148](0148-the-factory-merges-only-under-the-councils-merge-rule.md) and [ADR 0177](0177-the-merge-queue-merges-the-passed-head-without-testing-the-combination.md), which kept the four holds that wait for a person.

## Context

ADR 0165 let a merge queue on `auto` merge with no person, and kept four holds: a protected path, a receipt criterion that needs a person, an instructor's words, and a finding settled by a ruling. Evidence that could not be read held too. Each waited for a person's press.

The holds stopped finished work. #2559 had passed its gate and scored 5/5, and its card gave seven reasons to wait, all of them old comments and edits. Nothing was left to do on it. An instructor who writes on an issue before or while it is built is working with the factory, and what they wrote was there before the head was gated.

## Decision

- Under `auto`, a pull request that meets the conditions below joins the queue by itself. Tom decided this on 2026-12-30.
- The conditions are those ADR 0165 kept outside its holds: the factory's own open pull request, not a draft, to the default branch; the run at `factory:pr-open` with its issue open; no feedback or conflict round waiting; the head the gate and the project's review passed, or one that review was carried to ([ADR 0178](0178-a-review-is-carried-through-a-round-that-only-resolved-a-conflict.md)); every required check green on it; no review that requests changes.
- "The review passed" is read from the run's own ledger. A `score:5` label is not read, because anyone who can label could set it.
- The queue does not read an instructor's words, protected paths, the receipt's criteria, rulings, the files a review read, or the `merge` block of `.dw/config.yml`. None of them holds a pull request, in either mode, and neither does a read of them that fails.
- An open review thread no longer keeps a pull request out. The review's own findings are scored before its head passes.
- Under `press`, the one hold is that nobody has pressed for this head. A press is for a head, not for a list of reasons, so nothing written after it takes it back. A new head needs a new press.
- A project with `review: off` still waits for a press under `auto`, because nothing scored its diff.
- An instructor still stops a pull request by writing. A comment read while the run is at `factory:pr-open` starts a feedback round, and the pull request is out of the queue until the round's head has passed. The label `queue:out` and a review that requests changes stop it too, and both are read again for the send.
- The two holds the queue records itself stay: a merge GitHub refused, and a merge whose answer was lost.
- `autonomy: merge` is unchanged. ADR 0148's rule on an instructor's words, the protected paths of council.md CN10 and the read of rulings hold there as before.

## Consequences

- A pull request that changes `.github/`, `.dw/` or an agent's rules can merge before a person has looked at it. What is left is the review that scored the diff and the required checks. A project that wants a person before each merge uses `press`.
- An instructor's comment stops a merge only once it has been read. Comments are read once every `feedback_seconds`, 10 minutes by default, and the queue does not read them for the send. One written since the last read, or one the coordinator cannot read, does not stop that merge. Reading them for the send was refused, because the queue would again read what instructors wrote. Taking the pull request out of the queue, or a review that requests changes, is the sure way to stop it.
- A comment that was read is not lost when a later read fails. It is recorded as owed a round before anything else that can fail, and keeps the pull request out until its round is decided or a read finds nothing. Every conflict round reads the comments first, whether or not a read is due, carries what it finds, and does not start while that read fails, so no round settles a comment it does not hold. When the read or the start of a conflict round fails, it is tried again after one minute, then after twice as long each time, and never later than the next read of the comments is due. Feedback a round left out because it did not fit one message keeps the pull request out in the same way.
- A comment on the pull request, or a review that only comments, written before the gate passed starts no round, and one written after it does. The feedback step reads the pull request from the gate's pass on, and the issue from the report. The pass that counts is the last one before the run reached `pr-open`: a new commit or an arbiter's ruling gates the pull request again, and a comment from before that starts no round. On a run gated in CI (`gate_in_ci`) the gate passes only once the required checks are green, and the review can run before that, so a comment made while the review runs may come before the pass. On a run gated on a machine the gate passes before the review starts, and it does not wait for the required checks. This is intended: what was written before the head was gated does not hold it.
- A Director's `wrong` ruling can merge with nobody having read it.
- The queue makes fewer calls to GitHub on each pass: no timeline, no comments with their edits, and no list of the files a pull request changes for the protected paths.

## Code

- `crates/foundryd/src/factory/queue/entry.rs`: `judge`, `may_join`, `Facts`, `Hold`, `Press`
- `crates/foundryd/src/factory/queue/drive.rs`: `judge`
- `crates/foundryd/src/factory/runs/feedback.rs`: `waiting`, `feedback_window`
- `crates/foundryd/src/factory/council/merge_rule.rs`: `changes_condition`
- `web/src/flow/QueueActions.tsx`: `personLine`, `besidePress`
