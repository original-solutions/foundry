# The Director acts

Product: Foundry. A change to [director-thread.md](director-thread.md) S1 and T6. A message to the Director can ask for work, and the Director does it: it retries, resumes, answers, labels, comments, closes and messages sessions, over every project. Before this it could only reply with text.

Status: approved by Tom on 2026-12-31, version 2, built: Cut 1, what the Director sees (#2791), Cut 2, acting on runs (#2783), Cut 3, issues (#2792), Cut 4, messaging a session (#2793), Cut 5, the merge queue (#2794), and Cut 6, the council on a question (#2789). The council on the Director's drafts and rulings ("The Director's other work") is issue 7 of [council-decisions.md](council-decisions.md)'s Cut and is not built. Version 2: an unsure Director asks the council first (DA5, DA18 to DA21). Drafted by Claude on 2026-12-30 from Tom's brief in chat, against `main` at `43670263f`. Not read by the council. Tom decided on 2027-01-02 (#3032) that the council answers with the members that are available (DA18, DA19, DA21). [ADR 0220](../adr/0220-the-council-runs-with-the-members-that-are-available.md) says why. See [docs/specs/README.md](README.md) for build status.

## The brief

Tom, 2026-12-30, after the Director answered "unblock all stuck issues" with "I can't unblock anything from here":

- It has total visibility over all the projects that run in Foundry.
- It sends questions and instructions to all current sessions.
- It comments on issues being worked on to alter the work, and changes labels to get stuck issues running.
- It closes issues for a good reason: redundant, replaced or no longer needed.
- It never merges and never changes Foundry's settings. The merge queue merges. The Director can message the merge queue and get a reply.
- It uses the council for a decision it is not confident about.
- Agents act under Tom's identity, and that counts as Tom. A comment by anyone else never drives an agent, and every agent that reads comments on a public repo follows that.

## Why it could not act before

A rule, not a missing part. S1 said a message can only ask, and the prompt said "you cannot act". Retry, Resume with a message, Answer and Stop were built and run from the cards, and the coordinator already posted comments and moved labels for the project. Cut 2 (#2783) changed the rule and the prompt: a message can now ask for the first five actions below. Cut 3 (#2792) added `comment` and `close`. Cut 4 (#2793) added `message`.

Four things were missing, and the later cuts add them:

| Missing | Before |
|---|---|
| Full reasons | A held-up reason is cut at 300 characters (`REASON_MAX_CHARS`) |
| Sight of issues and sessions | It is given the factory's status, its drafts and its rulings. It gets no issue text and no list of sessions a person started |
| A comment that counts | A build ignores a comment with a factory marker (`is_factory_comment`) and any comment not by an instructor |
| A way to message a session | A send reached a live factory session, and only while it was idle (`SendRefused`). A person's send still does |

## Goal

Tom types "unblock all stuck issues". The runs that need only a retry are retried, each action shows in the thread with its result, and each run that needs a decision gets one question.

Exit criterion, over two weeks on Tom's fleet:

- every action the thread shows as done can be found on GitHub, on the run or in the session it names;
- no action was taken that a message in the thread did not ask for;
- no text by a login outside `factory.instructors` reached a Director, build, council, ruling or Release Manager session as a comment;
- the number of actions refused is reported, by reason;
- the questions the council was asked are reported: how many it decided, how many went to Tom, and how many of its decisions Tom changed.

## Decisions

| # | Question | Decision |
|---|---|---|
| DA1 | Who acts | Code. The conversation session stays as it is: `--tools Read,Grep,Glob`, no GitHub token. Its reply may end with a list of actions. The acting coordinator checks each one and does it. The Release Manager works the same way: it answers, and code does every write |
| DA2 | What authorises an action | A message in the Director thread, which arrives through Foundry's own page or API. Foundry holds no person's identity, so an agent that sends one on Tom's behalf counts as Tom. Nothing the Director reads authorises anything: not an issue, a comment, a session's output or a record. An action names the message it serves, and one message's actions end with its reply, except what a council it asked for decides (DA18). The Director does nothing by itself, beyond the drafts, retries and rulings its modes already allow |
| DA3 | The actions | The table below, and nothing else. An action not in it is refused |
| DA4 | What it never does | Merge, add to the merge queue or waive a hold. Change a setting. Settle a review finding. Edit an issue's title, body or acceptance criteria. Write code. Archive a workspace. Type a command into a shell |
| DA5 | When it is not sure | Below 80% confidence it does not guess and does not act. It asks the council (DA18), and Tom only in DA19's cases, with one question for each run. It does the rest of the list first |
| DA6 | The limit | 20 actions for one message. Past that it does the first 20 and says what is left |
| DA7 | Pause | While **Run the Director** is off, every action is refused with `The Director is paused.` It still answers |
| DA8 | The same rules as a person's press | An action goes through the code the card's button uses, with its checks. The Director gets no way past a refusal: it reports it |
| DA9 | A result that is lost | Each action is a record, written before it is tried, with one of `asked`, `done`, `refused` or `unknown`. A coordinator that takes over looks for the effect first: a comment by its marker, a label, a run's next attempt, a session's prompt count. It never repeats an action it cannot check. That one is `unknown` and the thread says so |
| DA10 | Results reach the Director | The next turn's files hold each action and its result. When every action of a reply has a result and one was refused or unknown, the Director gets one more turn, so it can report or ask. That turn can take no action, also when the results are those of a council's decision. Only the separate turn that comes first after a decision can act (DA18) |

### The actions

| Action | On | What code checks |
|---|---|---|
| `retry` | a stuck run the factory marks retryable | As **Retry**, `stuck_rounds` included |
| `resume` | a stuck run with a conversation, with a message | As **Resume** |
| `answer` | a `needs-info` run, or an open Director's question | As **Send answer** or the question's screen |
| `stop` | a live run | As **Stop** |
| `label` | an issue: `factory:ready` or `factory:proposed` | The issue is open and no run of it is live. For `factory:ready`, its text is as an instructor approved it: the label starts a build, so the Director never approves text no instructor has. The other `factory:*` labels state what the factory did, so only the factory sets them |
| `comment` | an issue in a project | DA11 |
| `close` | an issue | DA12 |
| `message` | a live agent session | DA13 |
| `queue_note` | a project with its merge queue on | DA14 |
| `council` | one question, about named issues or runs | DA18 |

| # | Question | Decision |
|---|---|---|
| DA11 | A comment that alters the work | The coordinator posts it through the project's own GitHub connection, with a marker, and it says that the Director wrote it for a person's message. Its authority is the action record and never the login or the marker, as with [director.md](director.md) D9a. A live build gets the record's text by the path an instructor's comment takes, and a later attempt gets it in its launch message. Where it conflicts with the issue body or an instructor's comment, those win and the build stops `needs-info`. On an issue whose pull request is open, the comment starts one feedback round when the factory next reads feedback, as an instructor's does, and the pull request is out of the queue until that round passes. Until it is read it holds nothing, and under a merge queue on `auto` the pull request can merge first with no press ([ADR 0181](../adr/0181-a-merge-queue-on-automatic-asks-nobody.md)). A person who wants to look first sets the project's queue to `press`, or puts `queue:out` on the pull request |
| DA12 | Closing an issue | With one of three reasons: `duplicate` and `replaced`, which each name the other issue or pull request, and `not needed`, which says why. The coordinator checks that the one named exists, and comments with the reason before it closes. It is refused while a run of the issue is live or its pull request is open: stop the run first, and a person closes the pull request. GitHub's reason is `not planned`, so nothing reads it as built. The reply lists open issues that were blocked by it, because closing releases them |
| DA13 | Messaging a session | Any live agent session, a factory's or a person's own, on any machine. A setup terminal, a plain shell, a review, council, ruling or Release Manager session is refused. The text arrives marked `From the Director, for a person's message`. A session that is working gets it when it is next idle. One a person has typed into since its last turn ended waits until that turn is sent, so half-written text is never joined to it. Lines still queued in the session are taken first, and how long it waits for them is in ADR 0211. One that was sent a slash command waits until it takes a prompt entered after that command, or until `/clear` or `/resume` starts a new conversation where the agent reports that. Antigravity does not report it. After an update from a Foundry that did not track typing, or whenever Foundry cannot tell if a line is half typed, a session gets a message only once a line typed in it after that has been taken as a prompt. After 30 minutes it is dropped and shown as refused. `message` can ask for the answer: the session's next turn comes back as the action's result, fenced as unverified. When another prompt reaches the session before that turn ends, the action is `unknown`. A session is asked for by its id, and the text is at most 4,000 characters. The Director's own sessions are refused too. A session that ends first, or gives no answer in 24 hours, makes the action `unknown`. A waiting message holds back no other action and no other message ([ADR 0211](../adr/0211-the-director-s-message-is-typed-once-by-the-session-s-own-machine.md)) |
| DA14 | Talking to the merge queue | Two halves. **Reading:** the Director's files hold each queue's order, what is being tested, what is held and why. So "why is this not merging?" is answered at once. **Asking:** `queue_note` puts a note of up to 500 characters in the Release Manager's next request, which starts one if none is due. It answers with a line for the note, `NOTE: <reply>`, and may change its order. The reply is the action's result. The Release Manager keeps every limit it has: a note adds, removes and waives nothing. With `release_manager` off, or the factory, the project or the queue's machine paused, the note is refused with that reason. A note that no request could take within 8 minutes is refused too |

## When it is not sure

The council reviews pull requests ([council.md](council.md)) and answers the Director's questions. Its members answer, not its review seats ([council-decisions.md](council-decisions.md), CD1), in the same read-only sessions with the same limits on what they read (CN2).

| # | Question | Decision |
|---|---|---|
| DA18 | Asking the council | `council` carries a question, two to four choices, the Director's own leaning and why, and the issues or runs it is about. Foundry writes the brief: the question and choices, those issues under DA15 and DA16, the project's learnings, and the runs' last messages fenced as unverified. The leaning is not in the brief, so it steers no member. It is shown beside the result. Each member has a detached worktree of the project and no token. The members available on the chosen machine run ([council-decisions.md](council-decisions.md), CD10). When some did not, the thread shows `<n> of <m> members ran.`, followed by each missing agent and its reason. Turn 1: each answers alone. Turn 2 always runs: each sees the others' answers and answers again. A member ends with `CHOICE: <n>` or `CHOICE: person`, and `WHY: <reason>`. The council has decided when the last choice of every member that ran is the same numbered one, and those members are on at least two different models. The Director then gets a turn that may take the actions that carry out that choice, on the issues and runs the question named and no others |
| DA19 | What still goes to Tom | A council that is split, that chose `person`, or that could not run, with each member's choice and reason. A question that ran with members on fewer than two different models: its answers are shown, and the reason is `Only <n> of <m> members ran, and a decision needs two different models.` A fact only Tom has, or a step only a person can take, such as a paid contract run. A change to an acceptance criterion. Anything in DA4: the council gives the Director no power it does not have |
| DA20 | Tom can see it and undo it | The thread shows the question, each member's model, choice and reason, and what was done. A decision that alters a build is also a comment on its issue, which says the council decided it and that an instructor's comment changes it. Under a merge queue on `auto` that comment holds nothing, so the pull request can merge before Tom has seen the decision ([ADR 0181](../adr/0181-a-merge-queue-on-automatic-asks-nobody.md)). To see each one first, Tom sets the project's queue to `press`, or puts `queue:out` on the pull request |
| DA21 | Limits | The members in Settings must be on at least two different models. If not, the question goes to Tom with that reason and is not asked. When fewer than two models are available, the question is asked, but it decides nothing and goes to Tom with the answers (DA19), because one model agreeing with itself is no second opinion. Only when no member is available on any machine is it not asked, and it then goes to Tom with the reason for each agent. Three questions for one message, and related ones go in one question. Each question is asked once. One council runs at a time, and it gives way to pull request reviews. A member's turn ends after 20 minutes (CN6). A question names at most ten issues and runs. It waits at most 60 minutes from its turn for a machine or an account, and its members have 50 minutes (CD10). The Director answers other messages while it waits |

**The Director's other work.** The same council serves its drafts and rulings. A `needs_info` draft that would end `person` because the issue does not rank the options (D6) is asked of the council, and its choice becomes the draft, which a person still sends. A ruling of `unsure` on a disputed finding is asked too, and an agreed choice is the ruling. The other reasons in D6 still go to a person.

## What the Director sees

This replaces T6's "records only" for issues and sessions. Source code is still not given.

- Every held-up run with its whole reason, and the last message of its session.
- For each open issue with a `factory:*` label: title, labels, blockers, body and comments, under DA15.
- Every live session: project, machine, task, state and its last message. Not its terminal.
- Each merge queue (DA14).

These are files the session searches. The body names them and holds only counts and what is held up, so `Compact at` still holds. A file past its size limit says what was left out. A session on a machine older than `DIRECTOR_SIGHT_SINCE` gets none of these files, and the body says so.

## Whose words count

| # | Question | Decision |
|---|---|---|
| DA15 | Comments by others | Dropped where the text is read, and never given to a session, fenced or not. A comment is kept when its author is in `factory.instructors`, or when it is the factory's own by [ADR 0101](../adr/0101-one-factory-identity-decides-who-is-the-factory.md)'s identity. A marker in the text proves nothing, because anyone can type one. This holds for every project, public or not, and for every session Foundry starts |
| DA16 | An issue by someone else | Its body is given to a session only while an instructor's approval of that text holds, by P2's rule. Otherwise the Director sees its number, its author and `not approved`, and Tom reads it on GitHub |
| DA17 | An agent under Tom's login | Counts as Tom. It follows that an agent which reads a stranger's comment and repeats it under Tom's login gives it Tom's authority. So the filter belongs at every reader, and the skills that read comments carry it too |

DA15 for the sessions that exist today is a fix of its own and does not wait for this spec: #2567.

## The screen

`/director` stays one thread. Under a reply, each action is a line: what it did, a link to the issue, run or session, and its state (`Doing`, `Done`, `Refused: {reason}`, `Not known: {reason}`). The line under the message box, "The Director answers here. To act, use the card.", becomes "The Director answers and acts here. It never merges or changes settings."

## Protocol

`DIRECTOR_ACTS_SINCE` gates the action record and the calls that carry an action to another machine. An older coordinator keeps today's prompt and takes no action. A machine too old for a call gives a refused action that names it. `DIRECTOR_COMMENTS_SINCE` gates a `comment` or `close` record and the calls that carry the two to the machine that holds the project's lease, in the same way. `DIRECTOR_MESSAGE_SINCE` gates a `message` record and the call that carries it to the machine its session runs on. `QUEUE_NOTE_SINCE` gates `queue_note`: a note towards an older coordinator is refused with that machine's name, and a request that carries a note starts only on a machine that speaks it.

## Risks

- **Text steers it.** It reads issue text and session output, and it can now act. DA15 and DA16 keep strangers' text out, DA2 gives what it reads no authority, DA3 and DA4 bound what a wrong turn can do, and DA6 bounds how much. A build session's output is still read, so a wrong claim in it can lead to a wrong retry or message.
- **A restarted run merges with no person.** With the queue on `auto` that is the queue's rule and not the Director's. A comment by the Director holds it only once the factory has read it (DA11). A queue on `press`, or `queue:out` on the pull request, does.
- **The council is wrong together.** Members can share a blind spot. DA21 asks for different models, DA20 shows the decision but does not hold the merge under `auto`, and DA4 bounds what follows.
- **A wrong close.** It can be reopened. What it released may have started building by then, so the reply names it.
- **It interrupts a person's own session.** DA13 waits for idle and for unsent text.

## Changes to other documents

With the build: Out and CN2 in [council.md](council.md), D6 in [director.md](director.md), the `unsure` ruling in [arbiter.md](arbiter.md), S1 and T6 in [director-thread.md](director-thread.md), D4 and Out ("closing an issue") in [director.md](director.md), "What it is given" and "What it answers" in [merge-queue.md](merge-queue.md), the instructor's comment rule in [P2-factory.md](P2-factory.md), the Director's prompt, and `docs/guide/factory.md`.

## Cut

1. **Sight.** The whole reasons, issues, sessions and queues as files (What the Director sees, DA16). Useful alone.
2. **Acting on runs.** The action record, the reply's action list, the screen, and `retry`, `resume`, `answer`, `stop` and `label` (DA1 to DA10). After this, "unblock all stuck issues" works.
3. **Issues.** `comment` and `close` (DA11, DA12). After 2.
4. **Sessions.** `message` (DA13). After 2.
5. **The queue.** `queue_note` (DA14). After 2.
6. **The council on a question.** `council`, its brief, its two turns and its place in the thread (DA18 to DA21). [council-decisions.md](council-decisions.md) says who answers: members, not the review seats. It is built as issue 6 of that spec's Cut (#2789).
7. **The council on rulings.** After 6. The council on `needs_info` drafts is issue 7 of the Cut of [council-decisions.md](council-decisions.md).

A person's step before 6 is used: in Settings → Council, add at least two members on different models.
