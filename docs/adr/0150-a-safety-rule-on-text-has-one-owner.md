# 150. A fence, a hidden answer and a read-only session's write check each have one owner

Status: accepted, 2026-12-24

## Context

Three rules keep unsafe text from doing harm, and each was written out in several files:

- Text from an issue, a pull request or a session is put inside a fence longer than any run of the fence's character in it, so it cannot close the fence and read as an instruction. The arbiter, the council, the Director, the gate comment and the issue comments each measured that run themselves.
- An API answer has the known secrets hidden, and a read is refused with `503` when the secret store cannot be read. The factory routes, the digest, the events socket and the Director's work each opened the store and wrote the refusal themselves.
- A gate, review, arbiter or Director session may not write. Three modules compared the worktree's head and `git status` with the commit the session started at.

A change to one copy would leave the others as they were, and no test would say so.

## Decision

- `factory/text.rs` builds every fence, and every code span whose marks are counted against the text inside. A plain pair of single backticks around a name or a commit is still written in place. It gives no protection from a backtick in that name, and the guard does not look for it. `data_block` takes text as it is given. `unverified_block` cleans it first, then measures the text it will write.
- `api/hidden.rs` hides an answer. When the secret store cannot be read, what a caller gets depends on what was asked:
  - A read is refused with `503`.
  - A factory write checks the store first, through `View::hidden_text` in `api/factory.rs`, and is refused with a `503` that says nothing was done.
  - A factory write that was made before the store stopped being readable is answered `200`, never `503`, because a caller repeats a write it is told was not done. The strings hiding would have covered are replaced with `[hidden: the secret store could not be read]`, and `"unreadable": true` says so. A project's default login is no secret and stays as it is.
  - A factory status or a relay session on the events socket is held back and tried again.
- All the strings of an answer are hidden in one read of the store. They are joined by a private-use character between two line breaks: a line break keeps a URL's password inside its own string, and a character that is in no secret keeps a secret from matching across two strings. When a string already holds that character, each string is hidden on its own, since a joined text would split back at the wrong place. An answer is never half hidden.
- `factory/receipt.rs` decides whether a read-only session wrote. A gate or review read always carries the head, and an empty one counts as a write. An arbiter's or Director's read may have no head: the worker has no such workspace, its worktree does not hold the commit, or the worker is too old to send one. No head is then no commit, and only the paths count. In the first two cases the read has no paths either, so the check finds no write. `git status` leaves out gitignored paths, so the check is not told about them.
- A council seat is the one read-only session `receipt.rs` does not judge. The council review in `api/council_review.rs` runs on the machine that holds the worktree. It takes a snapshot of the head and `git status` before any seat opens, and compares the worktree with that snapshot after each turn, not with a start commit, so it can name the turn that wrote. Both checks leave out `.factory`, each in its own code: a change to which paths a read-only session may touch is made in both.
- The API's one-word rule for an option of Claude Code, and the sentence that refuses a value, have one definition each, in `api/factory.rs`.
- `crates/foundryd/tests/module_graph.rs` fails when a copy of one of these rules, as they were spelled before, comes back.

## Consequences

- When the secret store cannot be read, every answer hidden through `api/hidden.rs` logs the same line, `not shown: the secret store could not be read`. The answers are unchanged.
- The council's body file still does not clean the text it fences.

## Code

- `crates/foundryd/src/factory/text.rs`: `data_block`, `unverified_block`, `code_block`, `code_span`
- `crates/foundryd/src/api/hidden.rs`: `answer`, `shown`, `hide_known`, `hide_strings`, `not_shown`, `all_unreadable`
- `crates/foundryd/src/factory/receipt.rs`: `read_only_session_wrote`
- `crates/foundryd/src/api/council_review.rs`: `snapshot`, `unchanged`
- `crates/foundryd/src/api/factory.rs`: `one_word`, `one_word_rule`, `hidden_text`, `made`
- `crates/foundryd/tests/module_graph.rs`: `fence_owner`, `session_wrote_owner`, `hidden_answer_owner`, `one_word_owner`
