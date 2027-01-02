# 216. A review comment that is too long loses old detail only

Status: accepted, 2027-01-02

## Context

The built-in review keeps one comment on a pull request, and its state is in it ([ADR 215](0215-the-built-in-review-keeps-the-python-program-s-comment-form.md)). GitHub takes at most 65,536 characters. The state holds every finding the reviews ever raised, so a long run fills the comment with findings that are fixed. The first rule cut the text of open findings and never the state, so the builder lost what it needed, and a run with many fixed findings still ended with a person.

## Decision

- **Old detail goes first, in a fixed order.** The quotes and reasons under Fixed and Left out, then the scenario, fix, sites and joined wordings of fixed findings in the two hidden blocks, then the entries under Left out. The order and what is never cut are in [review-gate.md](../specs/review-gate.md), "The comment". The post tries each step in turn and takes the first that fits.
- **Open and settled findings are never cut,** in the text or in the state. The builder works from the first, and a person decided the second.
- **Fixed findings lose their detail one at a time, by id from the lowest.** Ids are given out in order, so this is the order of the rounds that raised them. The state does not record the round that fixed a finding, and a new field for it would change a form that RG9 fixes.
- **A cut field is empty, not missing.** A reader of the full form reads the short one with no change, `posted_pass` included.
- **A fixed finding with no detail takes the new one's words when it is raised again.** The finding that is joined to it brings its scenario and fix, so an open finding is never without them.
- **The length is counted in characters, over the whole body, after secrets are hidden.** The body is built for each step and measured, so no text is cut in its middle, and no fold, fence or block can be left open.
- **Does not fit is an answer of its own.** `Failure::DoesNotFit` says that this review's findings are too many. `Failure::HandedOff` says that a person already has the pull request. When an earlier review is posted, its length is checked before the first thread is written, and its comment stays as it is. Names of findings without a thread are known only after the threads are written. When those names end the fit, the threads stand and the comment is still left.
- **A try whose answer was lost knows its comment in every form.** The state in the comment is compared with the full state and with each shorter one.
- **The warning that the head moved has to fit too.** The comment with the warning goes through the same steps. When it fits at none of them, the comment stays without the warning, and the caller is still told that the head moved.

## Consequences

- A fixed finding's words can be gone from the comment. The report of the review that raised it still has them.
- A run stops for length only when its open and settled findings, and the titles of its fixed ones, fill a comment.
- Reading a shortened comment and writing it again does not bring the detail back.

## Code

- `crates/foundryd/src/review_gate/posted.rs`: `MOST_CHARS`, `Failure`
- `crates/foundryd/src/review_gate/state.rs`: `blocks_without`
- `crates/foundryd/src/review_gate/comment.rs`: `Detail`
- `crates/foundryd/src/review_gate/finding.rs`: `absorb`
