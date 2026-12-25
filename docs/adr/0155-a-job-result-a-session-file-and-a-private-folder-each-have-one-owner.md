# 155. A job's result file, a file a session can replace and a private folder each have one owner

Status: accepted, 2026-12-25

## Context

Three rules about files were each written out in several modules:

- An arbiter, Director or council job leaves its result in the worktree under a `head` line and a `run` line, and a reader refuses a result of another commit. The Release Manager's has the `head` line only, since it has no run. The Director's and the council's also refuse one of another run; the arbiter's takes a result with no run line, as older ones have none. Each job spelled the lines, the check that the file is plain, and the rename into place.
- A session can replace any file in its worktree with a link. The review round and the factory's file read each walked the path and refused a link.
- A folder that can hold a token, a prompt or a screenshot is open to this user only. Ten modules each spelled the mode.

A change to one copy would leave the others as they were, and no test would say so.

## Decision

- `api/session_job.rs` writes and reads a job's result file, looks at a session's turn, and waits for it to end. The council waits for its three seats itself, because it waits for them at once.
- `plain_file.rs` reads a file from a worktree without following a link in any part of the path. What a factory session leaves under `.factory` is read through it: a job's result, and the receipt, and a review round's request, state, status, report, reviewed file, verdict and result, both in the daemon and in the `foundryd review-round` program (`workspaces/review.rs`). A review result that is a link counts as not posted, so the round runs again. A request or state that is a link loses the round. `workspaces/writable.rs` also opens folders without following a link, to delete them, and reads no file.
- `private_folder.rs` makes a folder only this user can open. `make` leaves a folder that exists as it was, `make_new` refuses one, and `close_to_others` closes one that was open. A caller that must have it closed says so.
- `crates/foundryd/tests/module_graph.rs` fails when a copy of one of these rules, as they were spelled before, comes back. It also refuses a hand loop to a character boundary, which the standard library's `floor_char_boundary` and `ceil_char_boundary` replace. `tail.rs` keeps the last bytes of a text.

## Code

- `crates/foundryd/src/api/session_job.rs`: `head_line`, `first_lines`, `names_head`, `json_result`, `holds_result`, `put_result`, `look_at`, `watch`
- `crates/foundryd/src/plain_file.rs`: `plain_file`, `read_plain`, `is_missing_or_a_link`
- `crates/foundryd/src/private_folder.rs`: `make`, `make_new`, `close_to_others`
- `crates/foundryd/src/tail.rs`: `tail_bytes`
- `crates/foundryd/tests/module_graph.rs`: `session_file_owners`
