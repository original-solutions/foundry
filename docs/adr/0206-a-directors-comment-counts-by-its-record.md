# 206. A Director's comment counts by its record, and closing says why first

Status: accepted, 2027-01-01.

## Context

A message in the Director thread can change an issue's work or close the issue ([director-acts.md](../specs/director-acts.md), DA11 and DA12). A build ignores any comment with a factory marker, because anyone can write a marker. The project's own login writes the Director's comment, so neither the login nor the marker shows that a person asked for it.

ADR 0199 has the Director press the card's own buttons. No card has a button that comments on an issue or closes one. A close is two writes to GitHub, and a coordinator can stop between them.

## Decision

- `comment` and `close` each get a route on the machine that holds the project's lease: `POST /api/projects/{id}/issues/{issue}/director-comment` and `/director-close`. The acting coordinator presses them over loopback, as ADR 0199 has it for the others.
- A build is given the text from the action record, and only from one that is `done`. The comment on GitHub is the public copy. A press of the route by itself posts a comment and leaves no record, so it reaches no session.
- Each text has an id made from its action's key. The run's ledger keeps the id when the text is sent or put in a launch message, so a run has each text once. The ids are compared, never the times. A text put in a launch message counts as had only when a session started after it, so a run whose launch failed gives the text again.
- The Director's texts follow the instructors' ones, and the launch message says that the issue's body and an instructor's comment win.
- A comment does not resume a stuck run. `retry` and `resume` are actions of their own, and a person who wants both asks for both.
- The marker holds the action's key: `<!-- foundry-director-act {key} -->`. A route that finds a comment with that marker by the project's own identity does not post it again. A stranger's copy of the marker is not found.
- Because the routes look before they post, a `comment` or `close` found as `asked` is pressed again. This differs from ADR 0199, where one is only looked at. The press finishes a close whose comment is already there.
- A close reads the issues it releases before it closes, from GitHub's links and from the `Depends on` lines of the project's open issues, and again when it finds the issue closed with its own comment.
- A close reads the issue's open pull requests, and then its runs, again right before it comments, and again right before it closes. The comment or the close is sent only after all of those reads, so a change made after its own read is not seen. A pull request opened after the open pull requests are read is missed during the rest of the check, which reads each pull request an earlier run opened and then the issue's labels, and during the write itself. A run claimed after the runs are read is missed during the write, and during the label read too when its label is not there yet. A lock shared with the claim was not added for that.
- While no machine holds the project's lease, the route refuses with the reason `no_lease`. A `comment` or `close` found as `asked` and refused so stays `asked` and is pressed again on each look, up to 150 looks, about 5 minutes, which is longer than a lease takes to pass to another machine. After that its result is `unknown`. The looks are counted for each action and start again when a coordinator takes the role again. While one waits, later actions on the same project wait behind it and other projects' actions go on. A first press refused so is `refused`, because nothing was posted.
- A build reads only the actions on its own issue, through an index on the repo and the issue. A `done` comment is kept when a summary covers its reply, because a later attempt still needs it. It goes with a later summary once the Director has closed the issue after the comment.

## Consequences

- A comment whose result is `unknown` reaches no build, though it may be on GitHub. A person reads the line and asks again.
- The comment that closes an issue is an explanation and never an instruction, so no build is given it.
- A Director's comment on an issue whose pull request is open starts one feedback round, as an instructor's does, and keeps the pull request out of the queue until the round passes. That begins when the factory reads the comment, at the fleet's **Check PRs for feedback every** setting. Until then the pull request can merge (ADR 0181).
- The store holds no record of an issue that a merge or a person closed. A comment on one is kept, as one small record that only a build of that issue reads.
- An issue closed and later opened again does not give its next build the comments that went. They are still on GitHub.
- An older machine is sent neither record, and is asked for neither call.

## Code

- `crates/foundryd/src/factory/director_comments.rs`: `marker`, `comment`, `named`, `closing`, `Closing`
- `crates/foundryd/src/api/factory/queue/director.rs`: `issue_director_comment`, `issue_director_close`
- `crates/foundryd/src/factory/director_records.rs`: `comments_on`, `Said`
- `crates/foundryd/src/store/factory.rs`: `director_actions_on`, `outlives_its_summary`
- `crates/foundryd/src/factory/director_thread/acts.rs`: `NO_LEASE`, `WAITS`
- `crates/foundryd/src/factory/runs/director_says.rs`: `unsent`, `had_by`, `give_at_launch`, `paragraph`
- `crates/foundryd/src/factory/messages.rs`: `directors_comments_paragraph`
- `crates/foundry-proto/src/messages.rs`: `DIRECTOR_COMMENTS_SINCE`
