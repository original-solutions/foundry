# Working in a terminal

A terminal is where you talk to Claude Code, Codex, Antigravity or Grok, watch what it does, read its changes and answer it. Open one from a card on the Flow board or from the jump palette. See [The Flow board](board.md).

## The header

![The header of a session: workspace, machine, tabs, a Next step, Changes, Steps, Find, split and More](images/sessions-header.png)

One bar runs along the top of the terminal. From left to right:

- The project's two-letter face, the project's name, the workspace name, then the machine it runs on. Point at the name to see its branch and project. On a phone the face gives way to the name.
- In a factory run's workspace, the issue as **#N**, which opens it on GitHub.
- The stage of the terminal's card on the Flow board, such as **Building** or **Gate**, with a coloured dot. It changes as the card moves. Click it to open the card on Flow. When the bar is short of room only the dot shows, and a terminal with no card on the board shows none.
- The branch's pull request, such as **PR #12**, **Draft PR #12**, **PR #12 merged** or **PR #12 closed**, coloured by its checks and review, which opens it on GitHub; point at it for its title, checks and review. With no pull request it reads **No PR**.
- One tab for each terminal in the workspace, sessions first, then shells. Click a tab to switch. The tab you are on shows its state. When a tab in the background changes state, it shows the new state in bold until you open it.
- A **+** that starts another terminal in this workspace. See [Start a session or a shell](#start-a-session-or-a-shell).
- **Changes**, which opens what the workspace changed. Once you have opened it, the button also shows how many lines were added and removed.
- **Steps**, **Find** and a split button. **More**, the three dots, holds the rest.

On a phone the bar also has a **Jump to** button, which opens the jump palette.

A factory run's session on Vims also has **Take over** while the run builds, which takes its keyboard from the factory so you can type in it, and **Hand back** while you hold it, which returns it. While you hold it, the run's card sits in **Need you**.

When the bar is short of room, for example in a split with Steps open, what you need least gives way first, so nothing spills out of the bar. First the next steps and the machine name go, and **Changes** and **Steps** shrink to their icons. At its narrowest, as on a phone, **Changes** and **Steps** move into **More**, and two or more tabs get a row of their own. The workspace name and the tab you are on always stay.

**+** only shows for workspaces on this machine. For a workspace on another machine, the menu offers the entries that start a session or a shell while that machine is online, and Foundry starts them there.

## Sessions and shells

A session is Claude Code, or [Codex](#start-codex), [Antigravity](#start-antigravity) or [Grok](#start-grok) when you pick it or when [the form starts on it](#which-agent-the-form-starts-on). A shell is a plain command line in the same worktree, for running tests, checking git or making an edit yourself. Both show in the tab strip and the jump palette, and both take typing: click in the terminal and type.

Only a session reports what it is doing. A shell shows **Open** while it is open, **Ended** after a clean exit and **Failed · exit N** after any other. In a factory run's workspace, a terminal that has ended says where the run stands instead, and so does an open shell. See [Session states](#session-states).

### Start a session or a shell

Press **+**, then choose:

- **New session…** opens the **New session** dialog. **Workspace** names the project, branch and machine the session starts in. Write an optional **Prompt**, and the agent you pick starts on it the moment it opens; the paperclip in the prompt box attaches files. **Model** reads like **Claude · opus · high**. It can start on [another agent](#which-agent-the-form-starts-on) when the workspace's machine has no Claude account. On Claude it starts on the model and effort **Settings → AI accounts** shows, `opus` and `high` when none is set. On a machine whose Foundry is too old to take a chosen effort or account it reads **auto**, its efforts are greyed out, and Claude Code picks the effort. Click it to pick another model or effort, or Codex, Antigravity or Grok. **Account** says which account the session runs on; on such a machine it is plain text and the machine picks the account. **Start session**, or `Cmd+Enter` (`Ctrl+Enter` elsewhere) from the prompt box, starts it. If the machine refuses the start because the account is at its usage limit, signed out or failed, the dialog says why, with **Try again** for an account at its limit or failed, **Sign in again** for one signed out, and **Pick another account**. See [Try a failed account again](#try-a-failed-account-again), and [AI accounts](settings.md#ai-accounts) for a signed-out Claude account, which **Sign in again** brings back today only if it was Claude Code's default login there.
- **New shell** opens a shell at once and takes you to it.

![The plus menu with New session and New shell](images/sessions-new-menu.png)

![The New session dialog with a workspace, a prompt, the model and effort, and the account](images/sessions-new-dialog.png)

### Which agent the form starts on

**New task** and **New session** start on Claude. When the machine the session runs on has no Claude account and no gateway, they start on another agent. That agent is the first of Codex, Antigravity and Grok that is installed on that machine and can start. Codex and Grok need an account there that is not disabled, signed out or failed. Antigravity needs its own sign-in. Codex and Antigravity also need models Foundry could read. When none of them can start, the form stays on Claude.

On a machine other than the one serving the page, an added Claude account that is disabled, signed out or failed does not count. A Claude login that does not say whose it is does not count there either, so pick **Claude** by hand there.

An agent you pick stays picked, and so does the account it was picked with, while the machine has that account and it is not disabled. When a Codex account you picked with is later signed out or failed, Foundry refuses the start and does not move to another account by itself. In **New session**, pick another one under **Account**. **New task** has no **Account** menu, so what to do there depends on the agent the form started on before you picked:

- When it started on another agent than Claude, click **Codex** again. The form then uses an account there that is not signed out or failed, when there is one.
- When it started on Claude, the form names no Codex account, and the machine uses the first one in the **Codex** list that is not disabled and is on that machine. Clicking **Codex** again changes nothing. Start from **New session** and pick one under **Account**, or move or disable the account that does not work under [Settings → AI accounts](settings.md#ai-accounts).

### What a Claude session does without asking

A Claude session you start or resume on one of your machines does not ask before it edits a file or runs a command. This is Claude Code's bypass permissions mode.

- **What it can reach.** It has no sandbox, so it can read, change and delete every file that the user Foundry runs as can, not only the workspace. That includes the keys and tokens on that machine, and it can use the network. A wrong command, or an instruction hidden in a repo, runs without anyone checking it first. Start one only in a repo you trust.
- **What still holds.** The deny rules in your own Claude Code settings still apply. Claude Code still asks about a few things, such as a removal it cannot check, and Claude can still ask you a question. The session then shows **Needs you**.
- **To change the mode**, press Shift+Tab in the terminal. It moves to the next mode, and the line under Claude's prompt box names the one you are in. The change is for that session only.
- **A scheduled task does not ask either**, and nobody may be there to see what it does. What Claude Code would still ask about is refused, and Claude tries another way. See [Repeat a task on a schedule](getting-started.md#repeat-a-task-on-a-schedule). While that session is still running, this stays so even after you type in it or change its mode with Shift+Tab. To be asked, end the session and resume it. If you resume that session yourself, it is like any other you start: nothing is refused for you, and what Claude Code still asks waits for your answer.
- **A task you start on Vims is different too.** Its session follows the mode set for Claude Code on Vims, not this one. Today that is auto mode, which runs a low-risk call without asking and asks about or blocks the rest, so the task can stop and wait for you.
- **A Codex, an Antigravity or a Grok session** you start or resume does not ask either. See [Start Codex](#start-codex), [Start Antigravity](#start-antigravity) and [Start Grok](#start-grok).

### Start Codex

Codex runs on a machine you name, when you pick it or when [the form starts on it](#which-agent-the-form-starts-on). Codex must be installed there ([What you need](../install.md#what-you-need)), and its account must be signed in or its key added under [Settings → AI accounts](settings.md#ai-accounts).

1. In **New session**, or in **New task** with a machine picked under **on.**, open the model list. When the machine has Codex, the list has **Claude** and **Codex** at its side. When it does not, it says `Codex is not installed on <machine>.` The dialog opens on Claude, except as [Which agent the form starts on](#which-agent-the-form-starts-on) says.
2. Click **Codex**, then pick a model and an effort. When Foundry could not read the machine's Codex models, type the model's name instead. With no effort picked it reads **auto** and Codex uses its own.
3. In **New session**, check **Account**. It names the account and what pays for it: **Subscription**, **API key** or **Endpoint**. With nothing picked, the first account in the **Codex** list that is not disabled and is on that machine is used. When that one cannot start, Foundry refuses the start and never moves on to the next. When the form starts on another agent than Claude, as [Which agent the form starts on](#which-agent-the-form-starts-on) says, it names the first of those accounts that is not signed out or failed. A Codex session never uses the machine's gateway.
4. Press **Start session**, or **Start** in **New task**.

What is different from a Claude session:

- **The repo's own Codex setup loads.** Its `.codex/` settings, hooks, rules and MCP servers, its `AGENTS.md` and its `.agents/skills` load, as `.claude/` does for Claude. The settings can make Codex ask or give it a sandbox again. The hooks run with no review. Start Codex only in a repo you trust.
- **Codex does not ask, and it has no sandbox.** A Codex session you start or resume edits files, runs commands and commits without asking, as a Claude session does. You can turn its approvals on in the terminal.
- **What it can reach.** A command in the session, or a hook, can read, change and delete every file that the user Foundry runs as can, not only the workspace, and it can use the network. That includes every key and token Foundry keeps on that machine, whichever account the session runs on. A Claude session's commands can reach them too. A wrong command, or an instruction hidden in a repo, runs without anyone checking it first. If you mind that, use keys with a spending limit, and keep a key off a machine that runs sessions you do not trust.
- **Skills.** On a machine with a skills hub the dialog says `Codex reads its own skills folder, not this machine's skills hub.`
- **States.** A session you start with no prompt stays **Starting** until you send the first one, because Codex reports nothing before that. A model call that fails, for a usage limit or a refused key, leaves the session **Working** and then **Stuck**, and only the terminal says why. [Session states](#session-states) says when a Codex session shows **Needs you**.

### Start Antigravity

Antigravity is Google's agent, and `agy` is its command. It runs on a machine you name, when you pick it or when [the form starts on it](#which-agent-the-form-starts-on). `agy` 1.6.4 or later must be installed there and signed in to a Google account: [Antigravity](settings.md#antigravity) in AI accounts says how. Each machine has one account for it, and a fleet that several people share [must not run it on one person's plan](settings.md#antigravity).

1. In **New session**, or in **New task** with a machine picked under **on.**, open the model list. When the machine has `agy`, the list has **Antigravity** at its side. When it does not, it says `Antigravity is not installed on <machine>.`
2. Click **Antigravity**, then pick a model. There is no effort to pick: the model's name says it, as in `gemini-4-neon-low`. When Foundry could not read the machine's models, type the model's name instead.
3. The dialog says which account pays: `Google account on <machine>`. When it says `Antigravity is not signed in on <machine>.`, press **Sign in** beside it. When it says that the machine's Antigravity CLI is older than 1.6.4, run `agy update` there.
4. Press **Start session**, or **Start** in **New task**.

What is different from a Claude session:

- **Antigravity does not ask, and it has no sandbox.** A session you start or resume edits files, runs commands and commits without asking, as a Claude session does.
- **What it can reach.** A command in the session can read, change and delete every file that the user Foundry runs as can, not only the workspace, and it can use the network. That includes every key and token Foundry keeps on that machine. The repo's own hooks in `.agents/hooks.json` run with no review. A wrong command, or an instruction hidden in a repo, runs without anyone checking it first. Start Antigravity only in a repo you trust.
- **To turn asking on**, do both steps in the terminal. After only one of them, `agy` can still run a command without asking. Foundry starts and resumes every Antigravity session with asking off, so do both steps again in each one.
  1. Type `/config` and set **Tool Permission** to `request-review`.
  2. Press Shift+Tab until the line at the bottom of the terminal does not say `auto`, `plan` or `accept-edits`.

  With both done, `agy` asked before it ran a command in Foundry's checks. Asking before an edit has not been shown, so `agy` may still edit files without asking.
- **Resume.** [Resume an ended session](#resume-an-ended-session) works for Antigravity too. The session runs on the Google account signed in on that machine then, and it does not ask either.
- **States.** The session shows **Needs you** when Antigravity asks for permission, asks you a question or has a plan for you to review. [Session states](#session-states) names two cases where it shows **Ready** while work goes on.
- **A usage limit or a failed call.** Foundry has no state for either. Antigravity's own message is in the terminal.
- **Skills.** On a machine with a skills hub the dialog says `Antigravity reads its own skills folder, not this machine's skills hub.`
- **What does not run on it.** Council seats, factory builds and scheduled tasks never run on Antigravity. It runs only in a session that you start or resume yourself.

### Start Grok

Grok Build is xAI's agent, and `grok` is its command. It runs on a machine you name, when you pick it or when [the form starts on it](#which-agent-the-form-starts-on). `grok` 1.0.116 or later must be installed there, and the machine needs a Grok account: [Grok](settings.md#grok) in AI accounts says how to add one, which also installs a missing `grok`. A fleet that several people share [must not run it on one person's plan](settings.md#grok).

1. In **New session**, or in **New task** with a machine picked under **on.**, open the model list. When the machine has `grok`, the list has **Grok** at its side. When it does not, it says `Grok is not installed on <machine>.`
2. Click **Grok**. Pick a model from the ones the machine's signed-in Grok accounts offer, or **Grok's own default**. When the machine reports none, type a model's name, or leave it empty for Grok's own default. Pick an effort, or leave it on **auto** and Grok uses its own.
3. Check **Account**. The first account on that machine by label is picked, and you can pick another. When that machine has no Claude account and no gateway, the first one by label that can start is picked instead. When Grok cannot start there, the dialog says why:
   - `No Grok account on <machine>.` Press **Add account** beside it.
   - `<label> is signed out on <machine>.` Press **Sign in again** beside it.
   - The account is **Failed**. Press **Try again**: see [Try a failed account again](#try-a-failed-account-again).
   - The machine's Grok is older than 1.0.116. Run `grok update` there.
4. Press **Start session**, or **Start** in **New task**.

What is different from a Claude session:

- **Grok edits files and runs commands without asking, and there is no sandbox.** Nobody checks a call before it runs.
- **What it can reach.** A command in the session can read, change and delete every file that the user Foundry runs as can, not only the workspace, and it can use the network. That includes every key and token Foundry keeps on that machine, and the Grok account's own sign-in. A wrong command, or an instruction hidden in a repo or a web page, runs without anyone checking it first.
- **The repo's own Grok setup loads.** Its `.grok/` hooks and MCP servers run with no review, and Grok reads its `AGENTS.md`. Grok also loads the MCP servers and allow rules in `~/.claude` on that machine. Start Grok only in a repo you trust.
- **What was not tested.** Do not rely on any of these:
  - that a subagent also runs without asking;
  - that a `deny` rule still applies;
  - that Grok asks after you turn asking on in its terminal. One check speaks against it: with `bypassPermissions` in `~/.claude/settings.json`, Grok edited files on macOS without asking, even when it was started in a mode that asks.
- **Resume.** [Resume an ended session](#resume-an-ended-session) works for Grok too, on the same account and machine. A resume always starts without asking, also when you had turned asking on before the session ended.
- **States.** The session shows **Needs you** when Grok asks you a question, or asks for your approval after you turned asking on. [Session states](#session-states) says when it shows **Ready** while work goes on, and what it misses when a subagent asks for approval.
- **A usage limit or a failed call.** The session shows **Ready**, and Grok's own message is in the terminal. Foundry has no state for a Grok plan's usage limit.
- **Skills.** On a machine with a skills hub the dialog says `Grok reads its own skills folders, not this machine's skills hub.`
- **What does not run on it.** API keys, factory builds and scheduled tasks do not run on Grok. It runs only on a plan, in a session that you start or resume yourself, or in a council seat that you set to Grok under [Council Review Gate](settings.md#council-review-gate). A council seat has a sandbox and can only read.

### Try a failed account again

A Claude key shows **Failed** under **Settings → AI accounts** from the moment you add it until a model turn completes on it on that machine, and again when its vendor refuses it. Any Codex account, a ChatGPT plan included, shows it after a council seat or a factory build on it was refused, found its quota spent or, for a plan, hit the plan's usage limit. It stays until a turn completes on it on that machine. Foundry does not learn that a call of a Codex session you start yourself was refused, so that changes no row, and Codex's own message is in the terminal. A Grok account shows **Failed** after a turn that xAI refused the sign-in for, until a turn completes on it or you sign in to it again. A start on a failed account is refused with `<label> has completed no turn on <machine> since it was added or since the vendor refused it. Try again, or check the account with its vendor.`

The refusal shows in the **New session** dialog, and for Grok in **New task** too. Press **Try again** there to let that one start through. The account stays **Failed** until a model turn completes on it, so send the session a prompt. If the turn fails too, check the key, its credit and its spending limit with the vendor. For a ChatGPT plan, check in ChatGPT that the plan is active and when its usage limit resets, then press **Try again** after the reset. If the sign-in was refused, sign in to the plan again and then press **Try again**: a new sign-in alone does not clear **Failed** for a Codex account. For a Grok account, press **Sign in again** on its row. A key cannot be changed in place: [remove the account and add the new key](settings.md#ai-accounts).

### Rename a session

A session shows its first prompt beside its model until you name it. Double-click the name in the tab strip, or pick **Rename** in the terminal's menu anywhere it is listed. Type the name and press `Enter`, or click away; `Esc` puts the old one back. The name shows everywhere the session is listed, on every machine. Clear the field and press `Enter` to go back to the first prompt. A shell keeps its name. It is **shell**, or **gate** in a factory run's gate workspace, numbered when the workspace has more than one, such as **shell 2**. The terminal that runs a project's setup when its workspace is made is **setup**.

## Go through what needs you

The **Need you** column of the [Flow board](board.md#the-columns) is the queue, and the **Flow** link in the top bar counts it from every other page. Press `Cmd+J` anywhere to open the next terminal that needs you. Answer it, then press `Cmd+J` again for the one after. After the last, `Cmd+J` goes round to the first. When no other terminal needs you, a line at the bottom right says **No terminal needs you**, or **No other terminal needs you** over a terminal that still does. A card with no terminal, such as an alert, is on the Flow board's **Need you** column.

## Session states

The tab, the jump palette and the Flow board all show a session's state the same way. Three states matter most.

| State | What it means | What to do |
| --- | --- | --- |
| **Working** | Claude is in the middle of a turn, or its turn ended while a background agent it started still works. Claude goes on when that agent ends. | Nothing. Watch the terminal or open **Steps**. |
| **Needs you** | Claude asked a question or wants permission. | Open the terminal and answer. On a phone the key bar offers **1**, **2** and **3**. `Cmd+J` goes on to the next one. A factory run's session never waits here: Foundry refuses the permission prompt for it and Claude tries another way. A scheduled task's session does not wait for a permission either, but a question Claude asks in it does wait here. |
| **Ready** | The turn is done, no background agent of Claude's is still at work, and Claude waits for your next prompt. A background shell left running, such as a dev server or a watcher, does not keep a session **Working**. In a factory run, a turn whose last line is its `FACTORY-DONE` or `FACTORY-STOP` result line is **Ready** whatever still runs, and while the run is live it shows the run's step instead, such as **Building**. A turn that Claude Code cuts short with an API error, such as a rate limit, also leaves a session **Ready**: Foundry has no separate state for it, so read the terminal. A factory run's build session whose turn ends that way goes stuck, with the error in the reason. See the factory paragraph below the table. | Type a prompt, or pick a next step. |

A Codex session shows **Needs you** only when Codex asks for permission, which it does only when you or the repo turned approvals on. When Codex asks you any other question, the session stays **Working**, because Codex does not tell Foundry that it is waiting. Open the terminal to see the question and answer it.

An Antigravity session shows **Ready** while work still goes on in two cases, because Antigravity ends its turn then:

- A command that takes more than about 10 seconds moves to the background, and the turn ends. When the command ends, Antigravity goes on by itself and the session shows **Working** again.
- A turn can end while a sub-agent still works.

Look at the terminal before you type a prompt or end such a session.

A Grok session shows **Needs you** when Grok asks you a question, and when it asks for your approval, which is meant to happen only after you turned asking on in its terminal. It is **Working** during a turn. It is **Ready** when a turn is done, failed or was cancelled. `Ctrl+C` in the terminal cancels a turn; `Esc` does not. It also shows **Ready** while work still goes on in two cases:

- A turn can end while a subagent still works. The session shows **Working** again when the subagent wakes it.
- A hook of the repo's own can keep Grok going after its turn ended. The session shows **Ready** until Grok uses its next tool.

When a Grok subagent asks for your approval, Grok does not tell Foundry that it was a subagent. So **Needs you** has three limits:

- After you answer, the session stays **Needs you** until the main agent does its next step.
- When the main agent does a step or ends its turn before you answer, the session stops showing **Needs you**, though the subagent still waits for you.
- When the main agent's turn is already done, the session stays **Ready** and the request does not show. A question that a subagent asks then does not show either.

If you turned asking on, open the terminal to see whether a subagent waits for you.

You may also see **Starting**, before the session has reported anything (for a Codex session with no prompt, until you send the first one), and **Stuck**, after ten minutes with no output. Open a stuck session and see what it is doing. A session in a live factory run reads **Quiet 10+ min** instead, wherever it shows, because the factory watches it. See [The columns](board.md#the-columns). **Failed** and **Ended** mean it stopped. **Unreachable** means its machine cannot be reached right now.

In a factory run's workspace, a session or shell that has ended or failed reads where the run stands instead: **Stuck ·** or **Needs info ·** followed by the reason the factory gave while the run waits on you, else the run's step, such as **Claimed**, **Building**, **Building · gate attempt 2**, **Gate · attempt 2** or **Waiting for merge**. While the run waits on you, a **Ready** session and an open shell read its reason too, since nothing moves until you act. While the run is live, a **Ready** session or an open shell reads the run's step too, such as **Building**, so it does not read as done: the factory still has it, and it archives that workspace itself when the run moves on. A stuck run here is held up on its issue, not ten minutes quiet: read the reason, then act on the issue. A failed one still says it failed: hover its label, or listen with a screen reader, for **Failed** (**Failed · exit N** for a shell) before the run's stage, and type `failed` in **Jump to** to find it. The reason is cut to fit; hover the label to see all of it. The **#N** in the header opens the run's issue.

## Steps

![The Steps column showing one turn with its tool calls](images/sessions-steps.png)

**Steps** shows a session's story in a column on the right, turn by turn. It stays open as you move between terminals and follows whichever one you are on, until you close it with the **x**.

Each turn is a card. It starts with your prompt, then lists every tool call and every question Claude asked, each with how long ago it happened. Earlier turns fold up to their prompt, a count such as "2 edits · 1 read · 1 command" and how long they took. Click a card to open or fold it. The newest turn stays open and grows as Claude works, and the column keeps the newest step in view unless you scroll up.

Each step has a small mark: `$` for a command, `±` for an edit or write, `R` for a read, `S` for a search, `W` for a web look-up, `A` for a sub-agent and `?` for a question. Click an edit to open that file's diff in **Changes**.

A step that failed shows in red, with `Exit 1` beside it, or `Failed` when there is no exit code. Under a failed command is the end of its error; scroll it to read more. A step the agent reports as interrupted reads `Stopped` and does not count as failed. Claude Code does not report a command you stop with `Esc`, so that step has no mark. A turn's count says how many failed, such as "12 commands · 3 edits · 2 failed". Steps tells you this for Claude sessions, and for Grok sessions when Grok reports the failure. Codex and Antigravity do not report failures, so a step without a mark may still have failed. A Claude session that was already running when its machine was updated reports none either.

A turn ends with what the agent said. A long message shows its first 12 lines; click **Show all** for the rest. A turn that ended because a request to the model failed says `The model request failed`. A Codex session you started yourself does not show this.

Steps keeps a session's newest 200 steps. Once it has that many, the top says `Only the newest 200 steps are kept.` Secrets Foundry knows are hidden in every step. If the machine cannot read its secrets, Steps shows that instead of the steps.

Switch from **Turns** to **Files** to see the same steps by what they touched. Every file Claude read or changed is listed once, changed files first, with how many edits and reads. A file with changes shows its lines added and removed, and clicking it opens its diff. Below the files come the commands Claude ran and its other tools, each once, with how many times. Each row has a strip with a tick wherever along the session it was touched, and a gap where a new turn starts, so a file edited early and again at the end, or a test run four times, shows at a glance. Your choice of **Turns** or **Files** is kept in this browser.

![The Files view of Steps, listing each file and command with a strip of when it was touched](images/sessions-steps-files.png)

A shell has no steps. Open a session to follow what it does. On a phone Steps takes the whole screen.

A session's steps are kept by the machine that runs it, and only since its daemon last started. For a session on another machine, Steps asks that machine and shows the steps it answers with. A session that ended, or began before its machine's daemon restarted, has none: Steps says they are gone. If that machine is offline, Steps says "peer is offline". If it runs an older Foundry, which cannot send its steps, Steps says so and stops reading them.

Inside a terminal every key goes to the program, Tab included. On a Mac, `Cmd+K` takes the keyboard out. Opening **Steps** from the keyboard puts it on **Close steps**.

## Find in the scrollback

![The find bar with the match count and marks along the right edge](images/sessions-find.png)

Press `Cmd+F` to search everything the terminal has kept, not only what is on screen. Outside the terminal, `Ctrl+F` does the same. Inside the terminal, `Ctrl+F` stays with your shell, so use the **Find** button there if you are not on a Mac.

Type, and every match lights up, the one you are on brighter than the rest. The bar says "3 of 12" or **No matches**.

- `Enter` goes to the older match. `Shift+Enter` goes to the newer one.
- The marks along the right edge show where matches sit. Click one to jump to it.
- New output updates the matches while the bar is open.
- `Esc` closes it and gives the keyboard back to the terminal.

On a narrow screen there is no Find button in the header. Use **Find in scrollback** in the **More** menu.

## Changes

![The Changes sheet, with the branch's commits and the first file's diff](images/sessions-changes.png)

**Changes** opens a sheet with everything the workspace changed since it left its base branch, committed or not. It reads the changes again every 3 seconds, so you see edits as Claude makes them.

For a workspace on another machine, the sheet asks the machine that holds it and shows the changes that machine answers with. If that machine is offline, the sheet says "Could not read the changes: peer is offline." and tries again every 10 seconds. If it runs an older Foundry, which cannot send its changes, the sheet says it could not read them, with that machine's answer, and stops reading them.

The top shows the branch and its base, the lines added and removed, the file count, how many files are **uncommitted** and how many commits there are. Below it is a list of files and each file's diff. A letter beside each file says whether it was added, modified, deleted or renamed, or is new and not yet in git. Each diff is coloured as code in its file's language. Where a line was changed rather than added, the words that changed are marked on the old line and the new one.

Once the branch has something to say, one line under the title tells where it stands. It reads **Not pushed** with how many commits are only on this machine, **Pushed**, a draft or open **PR #n** with its checks and review, or **PR #n merged**. Checks read **Checks running**, **Checks pass** or **Checks failing**. The review reads **Review required**, **Approved** or **Changes requested**. The pull request's number links to GitHub.

### Review a change

- `j` and `k` move to the next and previous file.
- `v` marks the file **Viewed**, folds it and moves to the next one you have not viewed. You can also tick the box on the file. The sheet counts "2 of 4 viewed".
- If Claude changes a file you have viewed, the file opens again, says it changed since you viewed it and marks the new lines. This browser remembers what you have viewed.
- A file with more than 400 diff lines starts folded.

### Read the branch commit by commit

When the branch has commits, a list of them sits above the diff. Choose one to see only what it changed. `]` goes to the next commit and `[` to the previous one. Going back past the first commit shows all changes again. Commits are only for reading. You cannot mark them viewed or comment on them.

### Comment on a line

![A comment written on a line of the diff, and the bar that sends it to Claude](images/sessions-changes-comment.png)

Click a line number, or tap it on a phone, to write a note for Claude on that line. **Add comment**, or `Cmd+Enter` (`Ctrl+Enter` elsewhere), adds it and `Esc` drops it. Click a saved comment to change it, or its **x** to delete it. Add as many as you like.

The bar at the bottom says how many comments you have and which session takes them. The green button, **Send 1 comment to** and the session's name, types them into that session as one message. Only a session that is **Ready** can take them, so a turn in progress or a question on screen is never answered by accident. If it is not ready, the bar says what it is doing and waits. With more than one session you pick which one from the list.

Comments live only until you reload the page. If Claude has since changed a commented line, the comment says so.

## Next steps for an idle session

When a session on this machine is **Ready**, Foundry looks at its workspace and offers the next move as green chips marked **Next**. Pressing a chip sends Claude a prompt that asks for it. You may see:

- **Commit 3 files**, when there are uncommitted changes.
- **Push and open a PR** or **Open a PR**, when everything is committed, the branch has commits of its own and it has no pull request yet.
- **Fix failing checks**, in red, when the pull request's checks fail.
- **Address the review**, when the review asked for changes.
- **Push 2 commits**, when the pull request lacks commits.

Once the pull request is merged or closed, only **Commit** is offered, when there are uncommitted changes. After you press a chip, all of them stay dimmed until the session starts working, so the same step is never sent twice. If it did not reach the session, **Not sent** appears beside it.

Next steps show in the header only when it has room, with a mouse and outside a split. On a phone they lead the key bar.

## Hand a file to Claude

![Dragging a file over a terminal](images/sessions-drop.png)

Drop a file on a terminal, or paste one. A screenshot on the clipboard works. Foundry keeps the file beside the terminal on its machine and types its path into the terminal without pressing `Enter`, so you can add your words. Claude Code reads the path of an image as the image. On a phone, the paperclip next to the message box picks files.

- This works only for terminals on this machine. For others the overlay says **Files go only to terminals on this machine**, and for an ended terminal, **This terminal is no longer running**.
- Foundry refuses a file over 25 MB with a line under the terminal, and sends nothing.
- A machine keeps at most 1 GB of files in all: the files sent to its terminals and workspaces, and its shares not yet a day old. Each file counts in whole 4 KB blocks, at least one. A file that would take it over is refused with a line under the terminal that says so, and nothing is sent; Foundry never deletes a kept file to make room. To free room, end a terminal that runs or clear one that has ended (see [End, clear and archive](#end-clear-and-archive)), archive a workspace, or wait for a share to pass its day. Room freed this way can take up to 10 seconds to count, so a file sent just after is refused again.
- To start a new task with files, attach them in the New task dialog instead. See [Attach images and files](getting-started.md#attach-images-and-files).

## Links in a terminal

Hold `Cmd` (`Ctrl` elsewhere) and click a web address to open it in a new tab. On a touch screen, tap it. A plain click still selects text.

![Resting the pointer on a file name shows its diff](images/sessions-peek-file.png)

Rest the pointer on a link and a card shows where it goes. On a terminal of this machine, the name of a file the workspace changed is a link too. Its card shows the file's counts and the start of its diff, and `Cmd`-click (`Ctrl`-click) opens it in **Changes**.

![Resting the pointer on a web address](images/sessions-peek-link.png)

## Two terminals side by side

![Two terminals in a split, each with its own bar and tabs](images/sessions-split.png)

On a wide screen, press the split button in the header, or `Cmd+\`, and pick a terminal from the palette. `Ctrl+\` works outside the terminal. `Shift+Enter` in the jump palette also opens the picked terminal beside the open one.

Each side has its own bar and tabs. The side with the keyboard has a blue line under its bar, and the other is dimmed. Click in a side to move the keyboard there.

Close a side with its **Close pane** button, or press `Cmd+\` again. The terminal keeps running. On a narrow screen only the side with the keyboard shows.

## The terminal's menu

![The More menu](images/sessions-more-menu.png)

Press **More** in the header, right-click a terminal anywhere it is listed, long-press it on a touch screen, or press `Tab` on it in the jump palette. The menu lists what you can do:

- **Open** for a terminal you are not on, and **Open beside** on a wide screen.
- **Steps** and **Rename** for a session.
- **Find in scrollback** on a narrow screen.
- **Changes in** the workspace.
- **New session in** and **New shell in** the workspace.
- **End** the terminal, or **Clear** it once it has ended, and **Clear N ended in** the workspace.
- **Archive** the workspace.

A workspace on this machine or on any online machine gets the new entries, and Foundry starts them on the machine that owns it; one on an offline or unknown machine does not. End, clear and archive show for any machine Foundry can reach.

## End, clear and archive

End and clear work for a terminal on any machine Foundry can reach. This machine's daemon passes the request to the machine that runs the terminal. If that machine is offline, a refused End says so in its dialog, and a refused Clear in a line at the foot of the screen. Archive works for a workspace on any machine Foundry can reach, and the request goes to the machine that owns it.

- **End** stops a terminal that still runs. Foundry asks first and says what is lost: a turn in progress stops where it is, or Claude closes without your answer. The workspace, its worktree and its branch stay, until you archive the workspace or Foundry [archives it by itself](#what-foundry-tidies-by-itself): an hour after its pull request is merged, or, for a workspace that has only ever had shells or no terminals, after a quiet day. Ending a session does not make its workspace one of those: an ended session still counts. It is in the terminal's menu.
- **Clear** removes a terminal that has already ended, with its final screen, without asking. **Clear N ended** does it for every ended terminal of a workspace. Both are in the terminal's menu.
- **Archive** stops a workspace's terminals and removes its worktree. It is in the terminal's menu, which a card on the Flow board and the jump palette also open. When nothing in the workspace runs and no live factory run builds in it, it archives at once. Otherwise Foundry asks first. See [Archive a workspace](#archive-a-workspace) for when it still asks.

When the open terminal goes, its neighbouring tab shows, or the Flow board if it was the last. A session is the exception: if its page was open when it ended, the page stays with the last screen, which you can still scroll, select, search and copy. Under it is **Resume** when the session can be resumed, or just **Ended.** when it cannot. The last screen is kept only in that open page: reload it, or come back later, and it is gone. Archiving the workspace from the page of a session that got no prompt closes the page.

### Resume an ended session

A session that has been sent at least one prompt can be resumed for 7 days after it ends, whether you ended it, it stopped by itself or its workspace was archived. **Resume** opens its last conversation in a new terminal, with the same agent and on the account it ran on. An Antigravity session is the exception: it resumes on the Google account that `agy` is signed in to on that machine at that moment, which may not be the one it ran on. A Grok session resumes only on its own account: Foundry refuses it when you removed that account or it is **Signed out**, and allows it when the account is **Failed**. It [starts without asking](#start-grok), whatever you had set before it ended. There are four places to press it:

- The ended session's page, which reads **Ended. You can resume it until** and the date. If the page was open when the session ended, its last screen is above that line.
- Under a session that stopped by itself, before **Clear**, until you clear it.
- The session's row in a card's [peek](board.md#peek-at-a-card) on the Flow board. If the row was open there when the session ended, its last screen stays under it.
- The jump palette, under **Ended sessions**. `Enter` opens the session's page, and `Tab` lists **Resume**.

If its workspace was archived, Foundry makes the worktree again from the branch. Uncommitted files lost with the worktree do not come back. **Resume** is off while the session's machine is unreachable. If Foundry refuses, the page says why. When the workspace cannot be made again, for example because its branch is gone, the page also shows **Forget**, which takes the session off the list. The agent keeps its own transcript, except for a session of Foundry's own review, whose transcript is deleted with it. If Foundry cannot read or delete that transcript, or it changed while Foundry checked it, the page says so and the session stays on the list. A transcript Foundry refuses to touch, such as one that is a link, has another hard link or is also another session's, stays on disk, and the session still leaves the list.

A session of Foundry's own review, one of its reviewers or its checker, differs in three ways:

- It can go before the 7 days are up. Foundry deletes it, with its transcript, when a later review of the same pull request finishes. When its own review was incomplete or stopped, the next review of that pull request deletes it as it starts.
- **Resume** makes its worktree again at the commit that was reviewed, not from a branch.
- It can be resumed only when its review named a pull request. A review you started without `--pull-request` keeps none of its sessions to resume.

A factory run's build session does not resume this way. It resumes through its run: see [Retry or Resume](factory.md#retry-or-resume).

An ended council seat that ran on Claude cannot be resumed. An ended seat that ran on Codex or Grok is listed like your own sessions, and you resume it here. It comes back as a read-only seat.

### Archive a workspace

![The archive dialog after the machine held it up: the commits kept, the uncommitted files lost, the terminals that stop, and Archive anyway](images/sessions-archive-held.png)

**Archive** skips the dialog when nothing in the workspace runs (no terminals, or only ended ones) and no live factory run builds in it. The archive then starts at once, unforced. It still opens the dialog first while the page shows the fleet this browser remembered or the link to the daemon is lost, and, for a project whose factory is on, until the factory's status has arrived, since until then it cannot tell whether a live run builds there.

The dialog names every terminal that stops, and marks one that would stop mid-turn or without your answer. It also lists the commits that stay on the branch, the uncommitted files that go with the worktree and the commits not pushed, reading them through the owning machine for a workspace on another one. When that machine is offline it cannot read those, and says that machine lists any work that would be lost before it archives.

Press **Archive** and the dialog closes at once. The archive runs in the background. Then a line at the foot of the screen says it was archived and names the branch it kept. The line goes after a few seconds, or press **Dismiss**.

The machine that owns the workspace checks again before it removes anything. If archiving would lose work, it holds the archive up and the dialog opens, or comes back, with **Archiving now would lose this work**. That part lists the uncommitted files, the unpushed commits and any submodules, or says the folder is no longer a git worktree, so nothing in it can be checked. **Archive anyway** forces it. If the archive fails, the dialog opens, or comes back, and says why. The branch is always kept.

A workspace a live factory run builds in opens the dialog with a factory part above everything else, before anything is sent. It links the run's issue, says the run's stage, and says the factory ends the session and archives the workspace itself after the run's gate passes, or when the run ends, so you don't need to archive it. **Leave it running** has the keyboard and closes the dialog; no button of that first view archives. If the run is stopped, held up or ends while the dialog is open, the factory part says it is no longer live and **Leave it running** becomes **Close**; archive the workspace again from there. While the factory's status is not known, as while it is sent again or its machine is not heard from, the run stays as the dialog last saw it. A dialog opened before the factory's status arrived gains the factory part once that status shows a live run there. **Stop the run instead** stops the run as the Flow board's **Stop** does, after the same question, and the run's workspace is then kept for you until the issue leaves `stuck`. **Archive anyway…**, a small text button under the factory part, shows what the run does next and a red **End the run and archive**. Archiving ends the factory's session. While the session is still at work, before it has reported its pull request, the factory resumes the run in a new workspace from its open pull request, or from its branch once that is pushed, and otherwise starts it again from the base; once it has used its resumes, it sends the run stuck instead. After the session has reported its pull request, as while the gate or the checks run (the stage reads **Gate**), the run goes stuck and waits for you, since no session is left to send a failure back to; only a gate that has already passed still marks the pull request ready when its checks pass. **End the run and archive** sends the archive unforced, as **Archive** does. A held-up run's workspace (stuck or needs info), and one in a project whose factory status has not arrived yet, get the dialog without the factory part.

The machine still holds the archive up while a factory session runs in the workspace, even when the page shows it as empty: a build session can sit idle there between turns. The dialog comes back with **A factory build is running here. Archiving ends it.** **Archive anyway** ends the build and archives. A factory session that has finished or failed, or whose terminal has exited, holds nothing up.

### What Foundry tidies by itself

Every 10 minutes each machine looks at its own workspaces, apart from the factory's. A workspace is quiet while nothing runs in it but idle sessions. A shell, a working session or one that needs you makes it busy. So does an idle session that may still have work to do: its last turn left a dev server or another job running in the background, set up a check for later or ended on an error, or it has not finished a turn since it started or since Foundry was updated to do this. Each new turn or shell starts the count again.

- **Quiet for an hour with its pull request merged:** the workspace is archived without asking. Its idle sessions are closed and its branch is kept. Uncommitted or unpushed work keeps the workspace, and so does any commit made after the pull request's last one, or another branch checked out in it. A file git ignores, such as a `.env` or a local database, keeps it too. Archive such a workspace yourself when you no longer need the file. What is inside these ignored folders does not keep it, wherever they are in the worktree, and goes with it: `node_modules`, `vendor`, `target`, `dist`, `build`, `.next`, `test-results`, `playwright-report`, and any folder its tool marked as a cache, except a Python virtualenv, which keeps the workspace. Do not keep a `.env` or a database in one of them.
- **Quiet for 24 hours with no session in it and no pull request open:** the workspace is archived without asking, and its branch is kept. This is a workspace with no terminals, or whose terminals are shells that have all ended; a workspace with a session in it, even an ended one, waits for its pull request to merge, or for you. A session still counts after you **Clear** its terminal, until its record expires: a week after it ended, and never if it ended before it was sent a prompt. Only then can the workspace be archived this way. Its branch must be the one checked out, with an upstream on GitHub and no commit that is not there. A workspace that **Resume** made again for a session of Foundry's own review has no branch: it is archived this way while it is still at the commit that was reviewed. Uncommitted work keeps the workspace, and so does a file git ignores, as above. If Foundry cannot tell whether the branch has a pull request, it keeps the workspace.
- **Quiet for 12 hours:** its build caches are deleted, whatever its pull request says. These are the folders at the top of the worktree that git ignores and that the build tool marked as a cache, such as Cargo's `target/`. The next build makes them again and takes longer. Python virtualenvs are kept.

## A Rust compile that waits for memory

On a Linux machine, two big Rust compiles at once can need more memory than there is, and the system then stops one of them. So in every terminal Foundry opens there, a compile starts only when its memory fits beside the compiles that already run.

- **What waits.** A compile of your own crates, tests included, by cargo and `clippy`. The crates cargo downloads, from a registry or from git, never wait. Nothing that runs is ever stopped to make room.
- **The order.** Compiles in terminals you work in go first: every shell you open, and every session you start or resume. Then the ones in a factory gate. Then everything else, such as factory builds and scheduled sessions, with the setup of their workspaces. Among equals, the session or run that started first goes first.
- **How to see it.** The terminal says what it waits for, such as `foundry: foundryd (test) waits for memory: needs 16 GB, 9 GB is free, 1 ahead`. `foundryd capacity`, run on the machine, lists every compile that runs or waits, in order. The machine's card on the [machines view](machines.md#read-a-machines-card) counts those that wait, and a machine where one has waited for a minute [takes less new work](machines.md#limits).
- **Turn it off in one terminal.** Run `unset RUSTC_WRAPPER`. Compiles you start in that terminal after that do not wait. Cargo builds nothing again because of it.

Foundry does this by setting `RUSTC_WRAPPER` to its own program, `foundry-hold`. A wrapper of your own, such as sccache, keeps it out: Foundry sets nothing when `RUSTC_WRAPPER` or `CARGO_BUILD_RUSTC_WRAPPER` is already set where it runs, or when cargo's configuration names a `rustc-wrapper`, in your cargo home or in `.cargo` of the terminal's folder or one above. Compiles in such a terminal do not wait, and take no place in the order.

A Codex session does not have it yet, and neither does a terminal on a Mac. A terminal that was open before the update that brought it gets it when you open a new one.

While a compile of a project's setup or gate command waits and none of them runs, the command's time limit stands still, until the command has had twice its limit. A factory run's own time limit does count the wait.

## On a phone

![The key bar for a session that needs you, with answers 1, 2 and 3](images/sessions-phone-waiting.png)

Where the main pointer is a finger, a bar under the terminal gives you what a phone keyboard lacks: **esc**, **⇧tab**, **tab**, the arrows, **^C** and **⏎**, and a box to write a message in, **Message** and the session's name. Tapping a key does not raise or drop the on-screen keyboard. A message goes in as one paste, and then `Enter`.

While a session **Needs you**, the bar leads with **Answer** and amber **1**, **2** and **3** for Claude Code's numbered answers, so a permission prompt takes one tap. In a shell the box reads **Type a command…**.

![The key bar for a ready session, led by a Next step](images/sessions-phone-ready.png)

A ready session on this machine leads with its next steps. The paperclip attaches files.

The bottom bar has **Flow**, **Machines** and **Settings**, and hides while a terminal is open. Open a terminal from a card on the Flow board, or from **Jump to** in the terminal's header, which lists every terminal.

## Keyboard

![The keyboard sheet](images/sessions-keys.png)

Press `?` outside a text field or the terminal, or **Keyboard shortcuts** in the jump palette, for the list of every key. `Esc` closes it. [Settings → This browser](settings.md#keyboard) lists the keys that work anywhere, and its **All shortcuts →** opens the same list. On a Mac the keys use `Cmd`. Elsewhere they use `Ctrl`, which the terminal keeps for itself while it has focus.

| Where | Keys | What it does |
| --- | --- | --- |
| Anywhere | `Cmd+K` | Jump to a terminal, a view or an action, or give Claude a new task |
| | `Cmd+J` | Go to the next terminal that needs you |
| | `Cmd+F` | Find in the open terminal |
| | `Cmd+\` | Open a terminal beside this one, or close the split |
| | `Cmd+,` | Open [Settings](settings.md), from outside a text field or the terminal |
| | `Esc` | Close what is on top: a dialog, sheet or card |
| | `?` | The keyboard list |
| Find | `Enter` / `Shift+Enter` | The older / the newer match |
| | `Esc` | Close find |
| Changes | `j` / `k` | Next / previous file |
| | `v` | Mark the file viewed and go to the next one |
| | `[` / `]` | Earlier / later commit; before the first, all changes |
| | `Cmd+Enter` | Add the comment on a line |
| | `Esc` | Drop the comment being written |
| A name being edited | `Enter` | Save it; an empty session name clears it |
| | `Esc` | Put the name back |
| A reply box on a toast | `Enter` | Send the reply |
| | `Esc` | Dismiss the toast |

The task box keys, `Cmd+Enter` to start, are in [Getting started](getting-started.md). The keys for the Flow board are in [Using the keyboard](board.md#using-the-keyboard), and the jump palette's in [Jump to anything](board.md#jump-to-anything).
