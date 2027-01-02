# 214. A finished review deletes the transcripts of the one before

Status: accepted, 2027-01-02

## Context

Foundry deletes no transcript, because they belong to Claude Code, which removes its own after 30 days. A review of the built-in Review Gate starts about ten sessions, and a pull request can have many reviews. [review-gate.md](../specs/review-gate.md) asks that a person can open a review's sessions again for 7 days, and that a pull request keeps only the sessions of its last finished review, with no transcript of the others left behind. The issue is #2899.

## Decision

- **The exception.** Foundry deletes the transcript of a session the built-in Review Gate started, and of no other. The mark is `review` on the session's record, which only the review's start and a Resume of such a session write. It goes when a later review of the pull request finished, when a later one started and its own review was incomplete or stopped, 7 days after the session ended, or when a person forgets the session. A forgotten session's record is gone, so nothing could find its transcript later.
- **A review with no pull request keeps nothing.** `review-round try` can run without `--pull-request`. No later review could replace such a one, so Foundry captures no conversation for its sessions: they cannot be resumed, and their transcripts stay with Claude Code.
- **Rounds order reviews.** A review takes the next round of its pull request from the records the machine holds, deleted ones included. Two machines that review one pull request before their records meet can take the same round. The workspace's id then breaks the tie, the same way on both.
- **One conversation for each session.** A review's session records the conversation of its first prompt only. A `/clear` by a person starts another transcript. Foundry does not delete that one: Claude Code does, after its 30 days.
- **What is deleted is checked first, on open folders.** The path is resolved one step at a time, from the `projects` folder of the account the session ran on, without following a link. The file must be plain, have one link, be named for the conversation and carry its id inside. It is unlinked from the folder that was opened, after a last look that it is still the file that was read. A transcript that another session's record names is left. What is left is logged with the session's id and the reason, and never with its path.
- **A transcript that fails one of these checks is left, and its record still goes.** No later try would end another way, and the file would hold its record for ever. Claude Code's 30 days still apply to it.
- **A transcript that could not be read or deleted, or that changed while it was checked, keeps its record.** Only the record names the file, so without it nothing could try again. The next pass does, and a Forget answers with the error and keeps the session. 30 days after the session ended, when Claude Code deletes the file itself, a pass deletes the record anyway. A pass stops after 100 that failed, counted apart from the 50 it may delete, and takes those that failed least often first, so that files which keep failing neither hold up the daemon nor keep the others waiting. The counts are kept in memory only.
- **A pass reads the machine's sessions once** to know which conversations another session has. Before each deletion it reads only the session records written since, so a session that took the conversation in between still keeps the transcript. A record this build cannot read is logged and left out, so one bad row does not stop every deletion. Its text is still searched, and a transcript whose conversation id is in it is left: after a rollback, such a record can be a newer build's session that a person resumed.
- **The folder of saved tool output** that Claude Code may keep beside a transcript, `<id>/`, is left. Deleting a folder of files that carry no id would need a wider exception than the spec gives.
- **How a review ended is on its records,** as `outcome`, so that each machine can judge its own sessions alone. A daemon that starts again marks the reviews it was running `incomplete` and ends their sessions. The outcome of a tried review is written last, after its workspace is put away. A factory review writes it when its personas and checker have ended, because the coordinator archives the gate workspace later and may try the review again in it. One that was stopped or ran out of time is marked `incomplete` by the next pass. The write is tried again until it is stored, so that a finished review is not taken for a broken-off one.
- **A workspace record that cannot be read** holds back only its own review's sessions, until their 7 days are over. The sessions of other reviews still go. Its round still counts, so that no later review takes it again. Its project is not known, so it counts for the pull request of that number in every project, which at most skips some rounds there.
- **A workspace made again for a Resume** has no branch to push, so nothing in it is ever upstream. The tidy archives it while its head is still the reviewed one, after a quiet day with no session in it. An ended session counts as in it until its record is deleted, so the quiet day helps only once a later review replaced the review's sessions, their 7 days ended, or a person forgot them.

## Consequences

- A person who wants to keep what a persona said copies it before the next review of the pull request finishes, or keeps the session open.
- A Resume of a review's session adds to the same transcript, and the resumed session is replaced by the next finished review as the first was.
- If Claude Code moves its transcripts, renames them or changes how they carry their id, Foundry deletes nothing and logs each one. The sessions still go.

## Code

- `crates/foundry-proto/src/record.rs`: `ReviewSession`, `ReviewOutcome`
- `crates/foundryd/src/sessions/reviews.rs`: `next_round`, `expire_reviews`, `remove_transcript`
- `crates/foundryd/src/sessions/transcripts.rs`: `remove`
- `crates/foundryd/src/plain_file.rs`: `remove_same`
- `crates/foundryd/src/workspaces/mod.rs`: `restore_at`
