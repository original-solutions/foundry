# 218. A review comment that is too long loses old detail only

Status: accepted, 2027-01-02

## Context

The built-in review keeps one comment on a pull request, and its state is in it ([ADR 215](0215-the-built-in-review-keeps-the-python-program-s-comment-form.md)). GitHub takes at most 65,536 characters. The state holds every finding the reviews ever raised, so a long run fills the comment with findings that are fixed. The first rule cut the text of open findings and never the state, so the builder lost what it needed, and a run with many fixed findings still ended with a person.

## Decision

- **Old detail goes first, in a fixed order.** The quotes and reasons under Fixed and Left out, then the scenario, fix, sites and joined wordings of fixed findings in the two hidden blocks, then the entries under Left out. The order and what is never cut are in [review-gate.md](../specs/review-gate.md), "The comment". The post tries each step in turn and takes the first that fits.
- **Open and settled findings are never cut for length,** in the text or in the state. The builder works from the first, and a person decided the second. Two rules of the comment hold at any length. The text shows at most 4,000 characters of each title, scenario, fix and reason. The state block always has the whole title of each finding in it, the whole scenario and fix of an open one, and the whole scenario and reason of a settled one. It has the whole scenario of a fixed finding only until the second step cuts it, and never its fix. A longer reason under Fixed or Left out, or title of a dropped finding, has no other copy. And a settled finding whose lines changed is listed in the state block only.
- **Names are never cut either.** The personas that ran, those switched off, those added and those with an edited prompt stay in the text, and so do the binary files no one read, up to 200. They say what the review covered and what it did not.
- **Fixed findings lose their detail one at a time, by id from the lowest.** Ids are given out in order, so this is the order of the rounds that raised them. The state does not record the round that fixed a finding, and a new field for it would change a form that RG9 fixes.
- **A cut field is empty, not missing.** A reader of the full form reads the short one with no change, `posted_pass` included.
- **A fixed finding with no detail takes the new one's words when it is raised again.** The finding that is joined to it brings its scenario and fix, so an open finding is never without them.
- **The length is counted in characters, over the whole body, after secrets are hidden.** The body is built for each step and measured, so no text is cut in its middle, and no fold, fence or block can be left open.
- **Does not fit is an answer of its own.** `Failure::DoesNotFit` says that this review's findings are too many. `Failure::HandedOff` says that a person already has the pull request. When an earlier review is posted, its length is checked before the first thread is written, and its comment stays as it is. Names of findings without a thread are known only after the threads are written. When those names end the fit, the threads stand and the comment is still left. A caller goes by the answer and never by that comment, which can be a pass on the same head.
- **A try whose answer was lost knows its comment in every form.** The state in the comment is compared with the full state and with each shorter one. The names of findings without a thread are not known on such a try, so it does not build the comment again. When the head moved, it puts the warning in front of the comment that is there, and only when that fits.
- **The warning that the head moved has to fit too.** In the try that wrote the comment, the comment with the warning goes through the same steps. When it fits at none of them, the comment stays without the warning, and the caller is still told that the head moved.
- **A body too long for one argument goes to `gh` through its input.** Linux takes at most 131,071 bytes in one argument, and 65,536 characters outside ASCII can be more. `gh` reads such a field from its standard input. A shorter one is sent as before.

## Consequences

- A fixed finding's words can be gone from the comment. The state has lost them for good, and no later review can read them back. A finding that got a review thread still shows its title, scenario and fix there, each up to 10,000 characters.
- A run stops for length only when its open and settled findings, the titles of its fixed ones, and the names of personas and binary files fill a comment.
- Reading a shortened comment and writing it again does not bring the detail back.

## Code

- `crates/foundryd/src/review_gate/posted.rs`: `MOST_CHARS`, `Failure`
- `crates/foundryd/src/review_gate/state.rs`: `blocks_without`
- `crates/foundryd/src/review_gate/comment.rs`: `Detail`
- `crates/foundryd/src/review_gate/finding.rs`: `absorb`
- `crates/foundryd/src/factory/github/gh.rs`: `LONGEST_ARGUMENT`, `long_field_as_stdin`
