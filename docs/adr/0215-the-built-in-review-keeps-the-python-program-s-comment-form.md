# 215. The built-in review keeps the Python program's comment form

Status: accepted, 2027-01-02

## Context

The built-in Review Gate ([review-gate.md](../specs/review-gate.md)) replaces the Python program that read a pull request's review state and posted each review. A pull request open during the switch must keep its findings, ids and settles (RG9), and the tools that read the comment must still read it. The new comment also has to say more than the old state block holds: every site's last line, the personas of a finding, each round's counts.

## Decision

- **Same marker, same block.** The review is one comment by the project's reviewing login that starts with the same marker, and ends with the same state block. `posted_pass` in `factory/review.rs` reads it with no change. `class` is the id of the first persona that raised the finding and `domain` is `other`.
- **What the old block cannot hold goes in a second hidden block,** `foundry-review:more`, just before it. It names its round and head. When either differs from the state block's, another program wrote the comment after it, and it is not used. A reader that does not know it loses nothing it had before. It also carries a hash of the texts and personas that ran, so the next review shows what is new only to the same reviewers, and the whole change to any others.
- **The form was learned from public output.** The fixtures are comments and threads of this repository's own merged pull requests. No text or code is copied from `tc-review-gate`, and its checkout was not read (RG2).
- **A settle is a line, `settle <id>: <reason>`,** in a comment by a login that GitHub says may write to the repository, newer than the last comment the state has taken in. A settle from the reviewing login never counts, because anyone who can make a review quote text could otherwise settle. The factory can hand in settles of its own (P2b, R11). A permission that cannot be read stops the read, so no settle is lost without a word.
- **Threads first, the comment last.** The comment is what the gate reads, so nothing passes until all of it is posted. A thread carries its finding's id, and the next try finds it there. A try whose answer was lost writes nothing twice. When the comment never landed and the next review is another one, on a newer commit or with other findings, it closes each thread of ours that is not its own, so no thread stays open that no state holds. An id alone does not make a thread its own, because a lost post's ids are given out again: until the posted state holds the finding, the thread must also be at one of the finding's lines. A thread closed this way is never used again.
- **One rule says when a thread's text has ended.** The post and the factory's read of open threads look for the same closing line. The factory also counts a thread as open again when someone replies to it. The post leaves a thread that has its closing line as it is, so only a person who resolves the thread clears that. A settled finding's thread is closed even when its lines changed since: only the finding raised again opens it.
- **A finding with no site is taken as it is.** The Python program could write one, and refusing it would stop the pull request for good. A finding that a session raises or a person hands in must still have one.
- **The head is read before the first write and after the last.** Moved before: nothing is posted. Moved during: the comment stays, marked stale, and the caller is told.
- **Hidden first, then cut, then escaped.** Known secrets and the token are hidden in what the state holds, so the visible text and the block agree. Text from a finding is escaped so that it cannot end a fold or start an HTML comment. What a comment that is too long loses, and what happens when that is not enough, is in [ADR 218](0218-a-review-comment-that-is-too-long-loses-old-detail-only.md), which replaces the rule this record first had.

## Consequences

- The Python program can go on from a comment written here, which a person checks by hand before the switch. It drops the second block when it rewrites the comment, and with it the round counts and the ends of line ranges.
- A change to the form of the marker, the block or a thread breaks pull requests that are open when it ships.
- Nothing in the factory calls this yet. The re-read of a whole pull request and the review's start call come with later issues of the spec's Cut.

## Code

- `crates/foundryd/src/review_gate/state.rs`: `Past`, `read`, `blocks_without`
- `crates/foundryd/src/review_gate/comment.rs`: `Sheet`, `thread`, `closing`
- `crates/foundryd/src/review_gate/posted.rs`: `PullRequest`, `Failure`
- `crates/foundryd/src/factory/github/read.rs`: `FindingThread`
- `crates/foundryd/src/review_gate/rules.rs`: `Left`
- `crates/foundryd/src/factory/review.rs`: `last_state_block`, `posted_pass`
