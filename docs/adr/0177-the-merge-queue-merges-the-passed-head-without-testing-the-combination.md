# 177. The merge queue merges the passed head without testing the combination

Status: accepted, 2026-12-30. Amended by [ADR 0181](0181-a-merge-queue-on-automatic-asks-nobody.md): the four holds that wait for a person are gone. Amended by [ADR 0221](0221-the-merge-queue-re-runs-a-failed-check-once-then-sends-it-back.md): a failed required check is run again once, then sends the pull request back.

## Context

Until this record the merge queue (`docs/specs/merge-queue.md`) tested each pull request together with the ones ahead of it. It made a merge commit on a `foundry-queue/` branch, waited for the required checks to run there, and merged only when the tree GitHub was about to make was the tree that had passed. ADR 0165 let that proof stand in for the council's evidence.

A pull request in the queue has already passed its gate, its review and every required check on its own head. The second run took about 20 minutes each time, and a change of the default branch started it again. On 2026-12-30 Tom decided that it only makes a pull request wait.

## Decision

- The queue merges the head that passed the gate straight onto the default branch, one pull request after another in the queue's order, several in one pass. It makes no ref, no commit and no merge commit on GitHub, and it starts no GitHub Actions run of its own.
- Before each merge it judges the pull request again on facts read then, and it reads whether GitHub says the pull request is mergeable. The squash merge carries `sha` set to the gated head, so a head that moved is refused.
- A pull request GitHub says conflicts with the default branch gets the round **Resolve conflicts** starts, with no press and no limit on how many. The ones behind it go on. A round whose session cannot resolve the conflict ends the run as stuck, and that is what bounds it.
- A pull request whose mergeability GitHub has not worked out is asked about again on the next pass, and the ones behind it do not wait.
- The default branch's checks neither stop nor slow the queue. A required check that has failed on its tip is shown, `{branch} is red: {checks}`, and the queue goes on. The pull request that repairs the branch must be able to merge, and the queue cannot tell which one that is.
- The accepted cost: two pull requests that merge cleanly as text and break each other land, and `check.yml` on the default branch finds it after the merge.
- Ledger steps the older build wrote still parse. A pull request that had a test branch under it keeps its place and merges by this rule, and the branches the project's own ledger names are deleted.
- This amends ADR 0165: nothing stands in for "the tip is the base" any more, and a conflict is found by GitHub's answer and not by building a candidate. The four holds that wait for a person, and every other condition there, stay.

## Code

- `crates/foundryd/src/factory/queue/drive.rs`: `work`, `take`, `checks_on`, `clean`
- `crates/foundryd/src/factory/queue/drive/merge.rs`: `merge`, `refused`, `still_stands`, `judged_again`
- `crates/foundryd/src/factory/queue/rules.rs`: `line`
- `crates/foundryd/src/factory/queue/board.rs`: `red`
- `crates/foundryd/src/factory/queue/candidate.rs`: `delete`
- `crates/foundryd/src/factory/github/read.rs`: `PullToMerge`
- `crates/foundryd/src/factory/runs/feedback.rs`: `ask_to_resolve_conflicts`, `resolves_unasked`
