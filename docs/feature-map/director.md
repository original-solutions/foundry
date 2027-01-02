# Director

A user reads what the Director drafted, ruled and summed up, in order, writes to it and reads its replies, and saves the learnings it proposes, at `/director`.

Source: web/src/DirectorPage.tsx, web/src/DirectorProposals.tsx, crates/foundryd/src/api/director_thread.rs, crates/foundryd/src/api/director_save.rs, crates/foundryd/src/factory/director_thread/sight.rs

## Sub-features

- **Thread**: heading `Director` over a list of entries, oldest first, each an article with a title and a time. It loads `GET /api/director/thread`, which answers `entries` and `paused`, and `conversation`, `replying` and `held` when there is one, and shows `Reading the thread…` until it answers. While a message waits for its reply, an action is `Doing`, the turn that reads the actions' results is still to come, or a council's decision has not been acted on yet, the page reads the thread every 3 seconds. A council's question under a `Ruling saved` event counts as an action, but its decision has no turn of the Director's to wait for.
- **Empty thread**: `Nothing here yet. The Director's drafts and rulings show here as they happen.`
- **Message box**: textbox `Message to the Director` under the thread, with `The Director answers and acts here. It never merges or changes settings.` A reply can retry, resume, answer or stop a run, and set an open issue to `factory:ready` or `factory:proposed`; `factory:ready` is refused unless the issue's text is as an instructor approved it. A reply can also comment on an issue, and close one as a duplicate, as replaced or as not needed. It can also send a message to any live agent session, on any machine, and bring back the answer. To answer a run that needs info it sends the open draft on that run's card, or the Director's own text in its place.
- **Message limit**: a message is at most 8,000 characters (`DIRECTOR_MESSAGE_LIMIT`). Over that, `Send` is disabled and a status reads `A message is at most 8,000 characters. This one has 8,001.` with the count typed.
- **Send**: button `Send`, or Ctrl+Enter or Cmd+Enter in the box, sends `POST /api/director/messages` with `{"text": "<message>"}`, which answers `{"id": "<id>"}`. `Send` is disabled while the box is blank or over the limit, and while a send is on its way. A send that lands clears the box. A refused one keeps the text and shows the reason in an alert, such as `The Director cannot be reached. Your message was not sent`.
- **Waiting for a reply**: a message with no reply yet has a status that reads `Waiting for a reply`, `Waiting for a reply: <reason>` when something holds the reply back, or `The Director is replying`.
- **Reply**: entry `The Director's reply` quotes the message it answers, then shows the answer. The Director answers from files Foundry writes for each message: every held-up run with its whole reason, the open `factory:*` issues, the live sessions and the merge queues. An issue whose text no instructor's approval covers is given as its number, its author and `not approved`. When the Director's session runs on a machine with an older Foundry, it is not given these files, and updating Foundry on that machine gives them. A failed one reads `The reply failed: <reason>` with button `Send again`, which sends the same text as a new message.
- **Council's votes**: under a `council` action's line, the question, the Director's own leaning, and each member's model, choice and reason. The turn that carries out a decision is its own entry, titled `What the Director did with the council's decision on: <question>`. Under a `Ruling saved` event the line shows `The Director was unsure: <reason>` in place of a leaning, and there is no such entry, because the run acts on the decision itself.
- **Actions**: list `Actions` under the reply's answer, one line for each action: what it did, a link to the run's card, the issue on GitHub or the messaged session's terminal, and `Doing`, `Done`, `Refused: <reason>` or `Not known: <reason>`. A message to a session stays `Doing` while the session is working or a person has text typed and not sent in it. It also waits when the last line sent in the session was a slash command, until the session takes a prompt entered after it, or until `/clear` or `/resume` where the agent reports it. While lines sent to the session may still be queued, it waits until they are taken or the session has been idle for 10 seconds. When the agent takes several of them as one prompt and a slash command was queued behind them, the message can wait for one or more further prompts. A queued line with a `/` in it, such as a file path, or one recalled from history, is not dropped after those 10 seconds: when the agent takes several lines as one prompt, the message waits for at least one more prompt for each such line left over. After an update from a Foundry that did not track typing, or whenever Foundry cannot tell if a line is half typed, a session gets a message only once a line typed in it after that has been taken as a prompt. It is refused after 30 minutes. When the answer was asked for, it shows under the line. A `Note to the merge queue` line shows the note and, once answered, `Release Manager: <reply>`. A close that released other issues names them under its line. Past 20 actions a line reads `The Director does the first 20 actions of a message. 5 actions are left.` with the count left. When one was refused or is not known, a second entry `What the Director's actions did` follows, and it takes no action.
- **Events**: entries such as `Draft made`, `Draft sent`, `Ruling asked`, `Ruling saved` and `Conversation rebuilt: <reason>`, with the project, issue and run each is about. A `Ruling saved` with a finding the Director was unsure about also carries the council's question and votes on it.
- **Work**: button `Show work` on an event or a reply that has a session behind it opens region `Work`, with what the session said and the tools it called, and turns into `Hide work`. Only one entry's work is open at a time.
- **Proposals**: the newest `Summary` entry holds region `Proposed learnings`, left out when the summary proposes none. Each row shows the project, the learning and the list `Rests on`, the events behind it. Its button `Save` (`Save the learning: <text>`) sends `POST /api/director/summaries/<seq>/<by>/learnings/<index>/save`, which adds the text to that project's learnings and answers `{"saved":true}`, and the button becomes status `Saved`. Saving one twice adds it once. A refusal shows in an alert in the row.
- **Conversation link**: link `Open the conversation's terminal` beside the heading, once the Director's conversation has a terminal.
- **Paused**: while `Run the Director` is off, `The Director is paused. It still answers here. The hand-off waits until Run the Director is on.` shows above the thread, and a message can still be sent.

## How to get to it (user POV)

- Link `Director` in the top bar.
- Button `Jump to`, then `Director`.
- URL `/director`.

## Driving it

**Empty thread**, **Message box**, **Message limit**, **Send**, **Paused** and the plain `Waiting for a reply` have a browser drive. The other sub-features come from the code and its tests. A browser drive is owed for each: a refused send, `Waiting for a reply: <reason>`, `The Director is replying`, **Reply**, **Actions** with a message to a session and its answer, **Council's votes**, those under a `Ruling saved` event included, the line under **Message box**, **Events**, **Work**, **Proposals** and **Conversation link**. `web/e2e/flow-director-daemon.spec.ts` covers **Reply** with a fake agent: a run stops stuck, a person asks why, and the reply shows on the page. No reply came in the 8 seconds the drive waited, and a fresh launch has no draft, ruling or summary.

The page was driven in headless Chromium on the build of the branch for #2700, after doctor showed the served path was that checkout, with the Director settings at their defaults.

1. From `/`, click link `Director` in the top bar. It opens `/director` with heading `Director`, the empty thread's line, textbox `Message to the Director` and `Send` disabled.
2. Type three spaces. `Send` stays disabled.
3. Fill the box with 8,001 characters. `Send` is disabled and the status reads `A message is at most 8,000 characters. This one has 8,001.` With 8,000 the status goes and `Send` is enabled.
4. Fill it with `fm-director-send` and click `Send`. It posts `{"text":"fm-director-send"}` to `/api/director/messages` and answers 200 with an `id`. The box is empty, the empty thread's line is gone, and article `Message to the Director` shows the text and `Waiting for a reply`. A reload shows the same.
5. From `/`, press `Jump to` and type `Director`. The first option is `Director`, and `Settings: Director` follows it.

The paused page was driven the same way, on another fresh launch.

1. Open `/settings/director` and click switch `Run the Director`, so it reads `Paused`.
2. Open `/director`. The paused line shows above the empty thread's line.
3. Fill the box with `fm-director-key` and press Ctrl+Enter. It posts to `/api/director/messages` and answers 200, and the message shows with `Waiting for a reply`.

## Gotchas

- `/director` is the Director's thread. Its switches, limits and learnings are at `/settings/director` ([settings-director](settings-director.md)), and both are called `Director`: scope the link to role `banner` for this page.
- A sent message has the same name as the box, `Message to the Director`. Tell them apart by role: `article` and `textbox`.
