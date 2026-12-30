# 165. A merge queue on `auto` merges without the council's evidence

Status: accepted, 2026-12-27. Amended by [ADR 0177](0177-a-merge-queue-on-automatic-asks-nobody.md): the four holds, the hold on what cannot be read and the keys a press waives are gone.

## Context

ADR 0148 lets the factory merge with no person only when every condition of council.md CN8 holds. Those conditions need `review: council`, a small diff and a ruleset that requires an up-to-date branch. On a repo where several pull requests are ready at once, the last one makes each merge put every other pull request behind its base, so each is checked again in turn, and most waited for a person.

The merge queue (`docs/specs/merge-queue.md`) tests a pull request together with the ones ahead of it, on the default branch's tip, before it merges. That gives different evidence from the council's: not that the change is small and three seats agree on it, but that the exact tree about to land has passed every required check. On 2026-12-24 Tom chose to accept that evidence in place of the council's for a project that sets `merge_queue: auto`.

This record amends ADR 0148, which said the factory merges with no person only under CN8.

## Decision

- A project whose `merge_queue` setting is `auto` merges with no person when the pull request meets the queue's own conditions and none of the four holds below stands. A person turns it on in Settings. It is `off` for every project until then, and no issue sets it.
- `auto` drops these conditions of CN8:
  - CN8, 1: a clean council pass. The project's own review must have passed the head, whichever review that is. A project with `review: off` waits for a press, since nothing read its diff.
  - CN8, 2: every seat `WIN: high` and `RISK: low`.
  - CN8, 3, in one part only: a build outside Vims. The rest of it stays: the required checks are not empty, and all are green on the head and bound to the pull request's own run.
  - CN8, 4, in one part only: no finding settled by a person. A finding settled by a ruling still holds.
  - CN8, 6: at most `merge.max_lines` changed lines, and no binary file.
  - CN8, 8, in two parts: the default branch's tip is the base the suite and the council ran against, and a ruleset requires an up-to-date branch. A project whose ruleset requires that cannot turn the queue on, because it would refuse every merge after the first. The third part stays: the merging login cannot bypass any active ruleset.
  - CN8, 9: GitHub says the pull request is mergeable. The queue finds a conflict itself when it builds the candidate, and sends the pull request back for it.
- `auto` keeps the rest of CN8: 5, 7, 10, 11, 12 and the rule on an instructor's words. Under `auto`, four of these are holds, and each waits for a person's press:
  - it changes a protected path (CN10), or a symlink or submodule;
  - its acceptance receipt lists a criterion that needs a person;
  - an instructor wrote on it or on its issue, an edit of the issue's body included, or a comment is marked as a person's decision;
  - a ruling settled one of its findings, in any run of the issue.
- What cannot be read holds too. So does a problem in the project's `merge` block, and a candidate that changes a protected path the reviewed diff did not.
- A press counts only for the head its card showed. It waives the holds that card showed, each by its key, so an instructor's words written later still hold. On `press`, where nothing merges unpressed, a press also covers a protected path, a criterion and a ruling the card did not name.
- A proof stands in for "the tip is the base". The queue sends a merge only when two things were true at its last read: the tree of GitHub's merge of the gated head on the default branch's tip equals the tree of a candidate that passed every required check, and the default branch's tip is still the commit that merge was made on. A candidate built on the tip itself is its own merge. One built on another candidate counts only when GitHub's merge of the gated head on the tip has the same tree. GitHub's `merge_commit_sha` is not that merge, because GitHub does not make it again when the default branch moves (#2247). The queue asks for a new one.
- One gap stays open. The merge call pins the head and not the base, so a person's merge between the last read and the send can land a combination nobody tested. The queue reads what landed, says on the board when the combination was not tested, and builds the rest again on the new tip.
- CN11's shadow evidence is not needed to set `auto`. The evidence is the two-week trial in the spec's exit criterion, read from the ledger's `queue-` steps.
- A private repository on a GitHub plan without rulesets has no branch rules. GitHub answers that read with a 403 that says to upgrade, and the queue reads it as an empty set, so such a project needs `required_checks`. Foundry's own checks are then the only guard: GitHub refuses no merge there, whoever sends it. Any other failure of the read still stops the queue.
- `autonomy: merge` and a merge queue are never both on. The queue refuses a project whose `autonomy` is not `pr`, and CN8's own merge is not sent while the queue is on.
- Every machine that could take the coordinator's lease must speak `MERGE_QUEUE_SINCE` before a person can set `press` or `auto`, an offline machine included. An older one that joins later stops the queue. An older coordinator would not know the queue and would merge past it.

## Code

- `crates/foundryd/src/factory/queue/entry.rs`: `project`, `read`, `judge`, `Hold`, `Press`, `may_join`, `NOT_AUTONOMY_PR`, `UP_TO_DATE_REQUIRED`, `waits_for`
- `crates/foundryd/src/factory/queue/drive/merge.rs`: `merge`, `judged_again`, `lands_as_tested`, `ask_landing`, `read_what_landed`
- `crates/foundryd/src/factory/queue/rules.rs`: `decide`, `Hold`, `Landing`
- `crates/foundryd/src/factory/ledger/steps.rs`: `QueueOrdered`, `QueueSentBack`
- `crates/foundryd/src/factory/github/read.rs`: `branch_rules`, `plan_has_no_rulesets`
- `crates/foundryd/src/coordinator/edit_rules.rs`: `merge_queue_verdict`
- `crates/foundryd/src/api/factory.rs`: `queue_cannot_run`
- `crates/foundry-proto/src/messages.rs`: `MERGE_QUEUE_SINCE`
- `crates/foundry-proto/src/factory.rs`: `MergeQueue`
- `crates/foundry-proto/src/settings.rs`: `names_behind`
