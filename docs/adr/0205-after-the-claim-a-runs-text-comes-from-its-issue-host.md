# 205. After the claim, a run's text comes from its issue host

Status: accepted, 2027-01-01

## Context

A run on a tracker's ticket is built from the text its claim kept (`docs/specs/plugins.md`, "A ticket's run"). The brief, the receipt check, the gate session, review-gate's request, the council, the arbiter and the Director each asked GitHub for the issue by number.

## Decision

- `RunIssue` is the one place that answers a run's key, address, title, body and the comments that instruct. It asks the run's issue host for them through `issue_text` and `instructor_comments`.
- For GitHub, `issue_text` is the issue as it is now, so an edit after the claim is handled as before. A host that is not GitHub answers the text its claim kept.
- `claimed` answers nothing for a key with no prefix, and does so before it asks for the tracker. A run on GitHub therefore makes no call and takes no lease check it did not make before, and its brief is byte for byte the same.
- A ticket's brief ends with the section `## The issue`, always last. Each text from the ticket is in a fence longer than any run of backticks in it, and the title, the address and an author's name are kept to one line, so none of it can end the section or start another.
- The section gives way to the rest of the brief when the message is full. Comments keep at least half of the room, newest first, since they are what changes the work. Each cut says so and points at the address.
- The branch a ticket's run lands on (`## Base`) and the title its sessions are named with are the claimed ones too. `with_claimed_text` puts the claimed title and body in place of the live ones in an issue that was read for its state.
- A read of an issue's state, labels or approval is not a read of its text. Those still go to the issue host's `issue`.

## Code

- `crates/foundryd/src/factory/run_issue.rs`: `RunIssue`
- `crates/foundryd/src/factory/run_issue.rs`: `IssueSection`
- `crates/foundryd/src/factory/github/read.rs`: `IssueText`
- `crates/foundryd/src/factory/runs/mod.rs`: `issue_section`
- `crates/foundryd/src/factory/runs/mod.rs`: `with_claimed_text`
- `crates/foundryd/src/factory/text.rs`: `named_block`
