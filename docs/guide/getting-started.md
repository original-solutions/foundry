# Getting started

Foundry runs Claude Code, or Codex, Antigravity or Grok where you pick it or are signed in to it and not to Claude, on tasks for you, each in a workspace of its own, and shows them all in one page. This page covers opening that page, starting your first task, and starting every task after it.

## Open the UI

Open Foundry's address in a browser. [Open the UI](../install.md#open-the-ui) in the install guide gives the address, and says how to reach it from another device.

A fleet with no workspaces opens on the first-run screen, unless a project's factory has a run, an issue held up (stuck, or waiting for information) or an issue ready to build. Once any of those exists, the page opens on [the Flow board](board.md) instead.

## The first-run screen

The first-run screen takes you to your first session in four steps, under **Four steps to Claude at work**. A step that is done has a tick, with its account, GitHub login or repo beside it, and the first step that is not done is open. Leave the page part way through and it opens again on that step.

![The first-run screen on a new install: step 1, Sign in to Claude, is open with its button, and the three steps after it wait](images/getting-started-first-run.png)

1. **Sign in to Claude.** Press **Sign in to Claude**, then **Open terminal**, and finish the sign-in in your browser. The dialog closes by itself once you are signed in. A machine with a [model gateway](settings.md#ai-accounts) counts as signed in, so this step is already ticked there.
2. **Sign in to GitHub.** Press **Sign in with GitHub**. GitHub's own sign-in runs in a terminal on the machine, and there is no token to make. This dialog closes by itself too. To do without it, press **Use a repo address instead**.
3. **Pick a repo.** See [With no project yet](#with-no-project-yet).
4. **Start your first task.** The task box described in [The task box](#the-task-box).

If a sign-in fails, its dialog stays open and says why.

![Step 2, Sign in to GitHub, open under a ticked step 1, with Sign in with GitHub and the link Use a repo address instead](images/getting-started-github.png)

Once the fleet has a project, step 3 is ticked and the task box opens whether or not you have signed in to GitHub. You can do that later in [Settings](settings.md#what-a-machine-keeps). Claude is different: while this machine has no Claude account and no gateway, step 1 stays open, unless Codex, Antigravity or Grok can start here. Then the task box opens on that agent, and step 1 says you can sign in later. Until Foundry has read this machine's Claude sign-in, the task box is open and step 1 reads `Checking the Claude sign-in on this machine…`. If the sign-in could not be checked and this machine holds no Claude account that can start a session, step 1 stays unticked and says why. To start a task on another machine meanwhile, press **New task** in the top bar.

### With no project yet

**Pick a repo** lists the repos your GitHub logins on this machine can push to, the last pushed first. Type in **Search by owner or name** to narrow it, and pick one with the mouse, or with the arrow keys and `Enter`. `Escape` closes the list. With two or more logins, each row names the login it came from. A repo that is missing may belong to an organisation that has not approved GitHub CLI.

![Step 3, Pick a repo, with the list open: a search field over three repos, the first marked Private, and the link Use a repo address instead under it](images/getting-started-repo.png)

Picking a repo adds it as a project that uses that login, and opens the task step. Foundry downloads the repo while you write the task: step 3 reads **Downloading shop…** until it is done. If the download fails, step 3 says why and offers **Try again**, and the project stays. A repo with no commits is not added: push one, then pick it again. If the list cannot be read, its reason shows with **Try again**.

When the repo has no [`.dw/config.yml`](../install.md#check-a-dwconfigyml-before-it-merges) with a `factory` block, the task box already holds a task that asks Claude to write one and open a pull request with it. Edit it, or replace it with a task of your own. Nothing starts until you press **Start**.

**Use a repo address instead** shows an address field. It needs no GitHub sign-in. Paste the repo's address, such as `https://github.com/you/shop`. For a repo on GitHub, `you/shop` or the address of any page inside the repo works too: Foundry saves it as `https://github.com/you/shop`. The factory takes only `https://github.com/<owner>/<repo>` URLs, as [Turn a project's factory on](factory.md#turn-a-projects-factory-on) says, so use that form for a repo the factory will build from. Foundry names the project from it (`shop`) and shows the name in the **named** field; type over it to choose another. Press **Add** or `Enter`. Foundry first checks that this machine can read the repo, the way a task will: with the token this machine stores for the repo's host when it has one (see [Projects](#projects)), with the default GitHub login's token alone for a GitHub repo while the **Factory** default is **Enabled**, or else with git's own login. If it cannot, a red line says so and the button reads **Add anyway**: fix the address, or press it to add the repo as it is, such as a private one that only another machine can read. If the daemon refuses, a red line says why and what you typed stays. For a private repo read with git's own login, git on the machine needs one that can read it, such as the one `gh auth login` makes for the user `foundryd` runs as. Once the project arrives, the task step opens with the task box empty. **Choose from my repos**, or **Sign in to GitHub instead** when you are not signed in, goes back.

To add more projects later, use **Projects** in the task box.

### The task box

Step 4 asks **What should Claude work on?**

![Step 4, Start your first task: the three steps above it ticked, and the task box filled with the task that sets the repo up, with its project, base branch, model and effort under it](images/getting-started-task.png)

Type the task in the box. Write it the way you would tell a colleague. As you type, Foundry names the workspace and its branch from your words, and shows the branch under the box. "Fix the login redirect" becomes the workspace `fix the login redirect` on the branch `fix-the-login-redirect`. A link to a GitHub pull request or issue becomes `pr` or `issue` and its number, other links are left out, and a slash command loses its slash: "/review-loop https://github.com/o/people-hub/pull/1181" becomes `review-loop pr 1181`, numbered `review-loop pr 1181 2` when the repo already has the branch `review-loop-pr-1181`.

Under the box, from left to right:

- **Project.** One button per project, with its face: the two letters and colour its workspaces carry everywhere. The first one is picked. Pick the repo the task belongs to. **Projects** next to them opens the project list, described below.
- **from.** The base branch the new branch starts from. Left empty, it reads **default branch**, and the new branch starts from the repo's default branch, whatever the repo calls it. Type a branch to start from that one.
- **with.** The model the task's agent runs on. That agent is Claude Code when the machine under **on.** has a Claude account or a gateway. When it has neither, it is the first of Codex, Antigravity and Grok that is installed on that machine and signed in there. Codex and Antigravity count only when Foundry could read their models. When none of them can start either, it stays Claude Code. On a machine other than the one serving the page, an added Claude account that is disabled, signed out or failed does not count. A Claude login that does not say whose it is does not count there either, so pick **Claude** by hand there. **Let Foundry choose** starts on Claude Code. An agent you pick stays picked. Claude starts on the model set under **Settings → AI accounts**, `opus` when none is set. Pick another from the list, or type one under **Custom model…**. The list has the aliases `opus`, `sonnet`, `haiku` and `fable`, then the two newest versions of each by full id, such as `claude-opus-5-5`. An alias follows the newest version; an id stays on that version. When the machine under **on.** is one you named, or this machine, and it has Codex installed, the list also offers **Codex** with its own models and efforts. See [Start Codex](sessions.md#start-codex). It offers **Antigravity** in the same way, with its own models and no effort. See [Start Antigravity](sessions.md#start-antigravity). It offers **Grok** in the same way: you type the model's name or leave it empty, and pick an effort and the account. See [Start Grok](sessions.md#start-grok). **let Foundry choose**, **Vims** and a repeated task run Claude.
- **Effort.** The menu beside the model: `low`, `medium`, `high`, `xhigh` or `max`. For Claude it starts on the effort set under **Settings → AI accounts**, `high` when none is set. For Codex and Grok it starts on **auto**, which leaves the effort to the agent, and you can pick one the model takes. Antigravity has no effort menu. The menu reads **auto** and cannot be changed on **Vims**, or on a machine whose Foundry is too old to take one, and the agent then uses its own.
- **on.** Only appears when the fleet has other machines or when Vims is offered. Choose **this machine**, **let Foundry choose**, a machine by name, or **Vims**. **let Foundry choose** is listed only when there are other machines. An offline machine is listed but cannot be picked. With no other machine and no Vims, the line just says "on this machine".
- **Start.** Makes the workspace and starts the agent you picked. `Cmd+Enter` (`Ctrl+Enter` on Windows and Linux) does the same from the box.

When this machine has no Claude account, or only Claude Code's default login and that is logged out, and the task is on Claude Code, because no other agent can start there or because you picked it, the line `No Claude account is signed in on <machine>.` shows under the box. **Sign in** beside it opens the same sign-in as [AI accounts](settings.md#ai-accounts), and the line goes once an account is signed in there.

**Vims** is offered when this machine holds the Vims token (see [What a machine keeps](settings.md#what-a-machine-keeps)), the project has a Vims template under [Settings → Projects](settings.md#projects), and the project's repo is on GitHub. Choose it and Foundry makes the workspace on Vims with the model and the task, and starts no session from the browser. The session shows as a card on the Flow board. Files can't be sent with a task on Vims, so with files attached **Start** stays off until you pick a machine.

The **Workspace** field under the box holds the name. Leave it empty to use the one made from the task, or type your own. Foundry numbers a name made from a task when the project already has its branch, so a second "fix the login redirect" becomes `fix the login redirect 2`. It never changes a name you typed. If the project already has a workspace on that name's branch, the branch turns amber, a line asks for another name, and **Start** stays off.

The task is optional. With a name and no task, Foundry makes the workspace and starts the agent with nothing to do yet.

Below the box, the screen explains the three states every session shows: **Working**, **Needs you** and **Ready**. The Flow board, the jump palette, the tab icon and every notification use them. [Session states](sessions.md#session-states) says what each one means and what to do.

## After you press Start

While Foundry works, a line under the box says what it is doing: "Making fix-the-login-redirect from the default branch…", then "Starting opus on your task…".

When it finishes, you have:

- A workspace with its own git branch and its own folder, made from the base branch you chose.
- Claude Code, or Codex, Antigravity or Grok if the task started on it, already running in that folder, with your task as its first prompt.
- The session's terminal open on screen, where you can watch the agent work or type to it. See [Working in a terminal](sessions.md).

If the workspace was made but its session did not start, the box stays on screen and says why. The workspace exists, so a second try would only find its name taken. To archive it or open a shell in it, type its name in **Jump to anything** (`Cmd+K` on a Mac, `Ctrl+K` elsewhere); it has no card on the board. **Go to the board** under the message takes you on. If the daemon only has a warning about the workspace's setup, you still land in the session, and an amber card at the top right keeps the message until you press **Dismiss**.

If you chose **let Foundry choose** and no machine can take the task yet, nothing opens. The task waits in a **waiting for a machine** card, and starts as soon as a machine qualifies. [Let Foundry choose a machine](machines.md#let-foundry-choose-a-machine) explains the card.

## Start any later task

Once the first workspace exists, there are two ways to start a task. Both use the same box, with the same project, base, model, effort and name fields.

- **New task** in the top bar, on every page, opens the New task dialog.
- The jump palette. Type a few words and pick the last row, **New task "your words"**, or press `⌘Enter` from any row. It opens the dialog with those words as the task, set to the project the row names, such as **in storefront** when you typed `storefront` first or have a storefront terminal open. See [Jump to anything](board.md#jump-to-anything).

![The New task dialog filled in: the task, the storefront project, the base branch, the model and the branch it will use](images/getting-started-new-task.png)

The dialog opens over whatever you were looking at. **Start** closes it and takes you to the new session. If the daemon has something to say about the workspace's setup, the dialog stays open with the message and a **Close** button. `Esc` closes it without starting anything.

### Start a task on an issue or a pull request

**New Claude session for #N** in a Flow card's menu, or in the jump palette's `Tab` list on a card or a GitHub row, opens the dialog set to the card's project, with the links to the issue and its pull request as the task and the name `issue-N`, or `pr-N` when there is a pull request. With a pull request, the box reads **On PR #N's branch** in place of **from**: the workspace opens on the pull request's own branch, not a new one. **Remove PR #N** goes back to a new branch. Such a task starts on this machine or a machine you name: **let Foundry choose**, **Vims** and **Repeat** are not offered. Foundry refuses a pull request that is merged, closed or comes from a fork, and one whose branch has commits on this machine that are not pushed.

### Start a task with a skill

Type `/` as the first character of the task box to list the skills installed in the skills hub of each machine in the fleet, the `~/.claude/skills` folder of the user `foundryd` runs as, each with its command and the first line of its description. Keep typing to narrow the list to names that hold what you typed, those that start with it first. `↑` and `↓` move the highlight. `Tab` or `Enter` fills in the highlighted command, such as `/weekly-deps `, and you can click one instead. Write the skill's instructions after the command and press **Start**. The session runs that skill on them. `Esc` hides the list and keeps your text.

The list shows only while the task is a lone command, so a space after it closes the list. With no skill in any machine's hub, no list shows.

### Attach images and files

The New task dialog takes files with the task, such as a screenshot of a bug or a photo of a sketch. There are three ways to add one:

- Press the paperclip, **Attach files**, beside the task box. On a phone it offers your photo library, the camera and your files.
- Paste into the task box. A screenshot on the clipboard is added as a file, and no text goes in.
- Drop files anywhere on the dialog.

Each file shows as a chip under the task box with its name and size, and an image shows a small picture. Press **×** on a chip to remove it.

![The New task dialog with a screenshot attached: a chip under the task box with a small picture, the file's name and size, and a ×](images/getting-started-attach.png)

When you press **Start**, Foundry makes the workspace, sends each file to the machine the workspace is on and keeps it there, outside the workspace's folder, so `git status` shows nothing new. The agent you picked then starts on your task with the files' paths after it. Claude Code reads the path of an image as the image. The workspace's name comes from the task alone. Archiving the workspace deletes its files.

- A file can be up to 25 MB, and you can attach up to 10. A larger file, or an eleventh, is not added, and the dialog says why.
- The machine the workspace is on keeps at most 1 GB of files in all, counting the files sent to its terminals and workspaces and its shares, as [Hand a file to Claude](sessions.md#hand-a-file-to-claude) says. A file that would take it over is refused: the workspace is made, but the agent does not start, and the dialog says why.
- A file sent to a workspace on another machine can be up to 4 MB, which is what the link between machines carries. With a larger one attached and another machine picked, **Start** stays off and the dialog names the file. Pick this machine, or remove the file.
- Say what the agent should do with the files: **Start** stays off until the task has some words.
- Pick a machine. With **let Foundry choose**, **Start** stays off, because a task that waits for a machine carries only its words.
- Files go with a single task: a list does not offer **Split into 3 tasks** while files are attached. Choosing a **Repeat** hides the paperclip and removes the files.
- If a file cannot be sent, the workspace is still made, but the agent does not start. The dialog says which file failed and why.

Files are not kept in the box's draft. Closing the dialog drops them.

The New session dialog, which adds a session to a workspace that already exists, takes files the same way by the paperclip and by paste. Drop is New task's only. Each file is sent to the workspace's machine before the session starts, and the agent you picked starts on your first prompt with the files' paths after it. With no first prompt written, it starts on the paths alone. A file can be up to 25 MB and you can attach up to 10, as above. The 1 GB and 4 MB limits are checked only when the file is sent. If a file cannot be sent, or you cancel while files are being sent, no session starts. After a failed send, the dialog keeps your prompt and files and says which file failed and why, and the next **Start** sends every file again.

## Repeat a task on a schedule

The **Repeat** menu in the New task dialog, beside the effort, turns a task into a schedule. It reads **Don't repeat**, **Every day**, **Weekdays** or **Every week**. **Every week** adds a day menu, and each repeat adds a **Time** field. The time is in your browser's time zone, which the line names beside it. Where the dialog named a machine it now says "Runs on any machine with room", and **Start** becomes **Schedule**.

![The New task dialog set to repeat on weekdays at 09:00, with the branch it will use ending in YYMMDD-HHMM and the Schedule button](images/getting-started-repeat.png)

Nobody may be watching when a scheduled run works, so each run has a time limit:

- **Stop after** is how long a run may take, from 1 to 1440 minutes. It starts at 120. **Schedule** stays off while it is out of range.
- **Then** is what happens at the limit. **End it** ends the session. **Only tell me** leaves it running. Both put a **Scheduled session over its limit** alert in [Need you](board.md#when-something-needs-you).

A session the limit ended keeps its conversation, and **Resume** carries it on, for 7 days. See [Resume an ended session](sessions.md#resume-an-ended-session). The limit does not touch a session that has finished its turn and sits idle, and once a person has sent a prompt to a scheduled session, the limit no longer applies to it.

A scheduled task does not ask before it edits a file or runs a command, whatever the machine's own Claude Code settings say. The few things Claude Code would still ask about are refused: Claude does the step another way, or says in its last message what it could not do. If Claude asks you a question, the session shows **Needs you** and waits for your answer. The dialog reminds you of this while a repeat is chosen.

The session has no sandbox, and no person sees a call before it runs. An instruction hidden in a repo can reach every file, key and token that the user Foundry runs as can. The time limit is the only bound, so schedule a task only in a repo you trust, and pick **End it** unless you have a reason not to.

Write the task, pick the project, base, model and effort as for any task, and press **Schedule**. The dialog says "Scheduled. Next run Mon 7 Dec, 09:00." with a **Close** button. The schedule is shared by every machine.

When the time comes, Foundry makes a workspace and starts Claude on the task, on any machine with room. If none has room yet, the run waits in a **waiting for a machine** card, as [Let Foundry choose a machine](machines.md#let-foundry-choose-a-machine) describes. The workspace's name is the one you gave, made safe for a branch, with the date and time of the run after it, such as `update-the-dependencies-and-run-261207-0900`. The box shows the branch it will use with `YYMMDD-HHMM` in place of the date. A time that passed while no machine could start it gives one run when one can, up to ten days late, not one run for each missed time.

A schedule is a task of words only: **Schedule** stays off until the task has some, and a list is not split. Choosing a **Repeat** hides the paperclip and removes any attached files. Pause, resume and remove schedules in [Settings → Schedules](settings.md#schedules).

## Start a task from a phone's share sheet

On a phone, share a screenshot, a photo, a file, a link or some text to Foundry, and the New task dialog opens with it already in it. Shared text becomes the task: the title, the text and the link, one per line, with the link left out when the text already holds it. Shared files are attached, as in [Attach images and files](#attach-images-and-files). Add what the agent should do and press **Start**.

The share is kept on the machine the phone reached for a day. Open it later than that and New task opens empty, saying "That share is gone. Shares are kept for a day." If the machine cannot read a share it still keeps, New task says "That share could not be read. Reload to try again." and the share stays in the address, so reloading the page tries again. A share can hold up to 10 files of up to 25 MB each. A larger file, or an eleventh, is refused and nothing is kept. A share that would take the machine's kept files over 1 GB is refused too, and nothing is kept: see [Hand a file to Claude](sessions.md#hand-a-file-to-claude).

### Android

Foundry must be open over HTTPS. A browser installs a web app, and so puts it in the share sheet, only over HTTPS, and Foundry's own address is plain `http`. Putting a machine behind HTTPS is a setup step of its own, which this guide does not cover yet. The usual way, `tailscale serve`, does not work with Foundry today: it serves the machine at its `<machine>.<tailnet>.ts.net` name, and Foundry answers only to the computer's own host name, its addresses and `localhost`, so it refuses every request there.

Once Foundry is open over HTTPS:

1. In Chrome's menu, press **Add to Home screen**, then **Install**.
2. Share from any app. Foundry is in the share sheet.

### iPhone

Safari cannot add a web app to the share sheet, so a Shortcut posts the share to Foundry and opens the address it answers. In the **Shortcuts** app, make a new shortcut with these four actions:

1. **Receive** Images, Files, Text and URLs from the **Share Sheet**. Turn on **Show in Share Sheet** in the shortcut's details.
2. **Get Contents of URL**, to `http://<address>:7433/share`: the machine's Tailscale address, such as `100.101.102.103`, and your `FOUNDRY_PORT` if you gave one. The computer's own short host name works too where the phone can look it up, but its `.ts.net` name does not, nor does a Tailscale machine name other than that host name: Foundry refuses those. Under **Show More**, set **Method** to **POST** and **Request Body** to **Form**, and add a field `files`, of type **File**, set to **Shortcut Input**. To share text in place of files, name the field `text` and make it **Text**. Add a header `Accept` with the value `application/json`.
3. **Get Dictionary Value** for the key `url` from **Contents of URL**.
4. **Open URLs**, with the **Dictionary Value**.

Share from any app and pick the shortcut. Safari opens Foundry with New task filled in. The phone must be on your tailnet, as for opening Foundry at all.

## Start several tasks at once

Write the tasks as a list of two or more items, one per line, each starting with `-`, `*`, `•` or a number such as `1.`. Indent a line to keep it with the item above it. The box then shows **Split into 3 tasks** (with your count) under it.

![The New task dialog with a list of three tasks, split: Split into 3 tasks pressed, Start 3, and the branch each item makes](images/getting-started-split.png)

- Press it and the box lists the workspace and branch each item makes. **Start 3** makes them one after another, each with the agent you picked at work on its item, in the project, base, model, effort and machine you picked.
- You stay where you are. The new workspaces show up on the Flow board and in the jump palette as they start.
- An item's name is numbered as a single task's is, so a branch the repo already has does not stop it.
- If one cannot be made, the others start all the same. The box keeps that item and says why.
- If you close the box or leave the page before the last one starts and one of them did not start cleanly, the amber card at the top right says which and why, until you press **Dismiss**. When all of them started, no card shows.
- Press **Split into 3 tasks** again to make one workspace with the whole list as its task.

## Projects

A project is a repo and a name, shared by every machine in the fleet. A machine clones the repo the first time it hosts a workspace for that project, or when `POST /api/projects/{id}/download` asks it to, whichever is first.

Which credential a machine uses to clone and fetch the repo depends on the project:

- While the project's factory is on, one of its factory logins.
- Otherwise, when the repo is on another host at an `https://` address with no port and no password in it, and the machine stores a token for that host, that token. Store one on the machines you choose in [Settings → Credentials](settings.md#tokens-for-other-services), or on one machine with `foundryd secret set gitlab:<login>` for gitlab.com, `foundryd secret set bitbucket:<account>` for bitbucket.org, or `foundryd secret set service:<hostname>` for any other host, such as `service:git.example.com`. The next fetch uses it with no restart. With several GitLab or Bitbucket accounts stored, a user name in the repo URL, as in `https://alice@gitlab.com/acme/private`, picks that account, and the first in name order is used otherwise. If the host refuses the token, Foundry does not try the machine's own credentials: the error ends `Foundry used the stored token <name>.`, and `foundryd secret clear <name>` removes the token. A fetch with a stored token reads neither your git config nor the system's. When the host needs a private certificate authority or a proxy, set `GIT_SSL_CAINFO` or `HTTPS_PROXY` in the environment of the `foundryd` service. `foundryd install` does not copy them from your shell. On Linux, set them in a systemd drop-in, which a later install keeps: `sudo systemctl edit foundryd`, then restart the service. On macOS, add them under `EnvironmentVariables` in `~/Library/LaunchAgents/io.github.original-solutions.foundryd.plist`, then load the file again. Run `launchctl bootout gui/$(id -u)/io.github.original-solutions.foundryd`. The service can take some seconds to stop, so wait until `launchctl print gui/$(id -u)/io.github.original-solutions.foundryd` fails. Then run `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/io.github.original-solutions.foundryd.plist`. If it reports an error, such as `Bootstrap failed: 5: Input/output error`, the service is not loaded: run it again after a few seconds. `launchctl kickstart -k` is not enough: it restarts the service with the variables it already had. `foundryd install` writes that file again, so do this after each install. Only Foundry's own clones and fetches use it, so `git push` in a terminal still uses the machine's own credentials.
- Otherwise, when the project names a GitHub login and the machine holds that login's token, that login. A Claude Code session you start in the project can then run `git push` and `gh pr create` as that login too. Your own git settings still apply, and your commits carry your own `user.name` and `user.email` when you have set them. In that session git does not ask your credential helper about github.com. A setting of yours that signs in to github.com without asking for a password still makes `git push` go out as your own account. Examples are a git config that rewrites `https://github.com/` to ssh, a `.netrc` entry for github.com, and an `http.extraHeader` that carries your own token. `gh` uses the project's login even then. If GitHub refuses the token, the error says `GitHub refused the login <login> on <machine>. Sign in with GitHub again.`
- Otherwise, the git credentials the machine already has. A project added from the Projects dialog works this way unless the machine stores a token for its host.

[Settings → Projects](settings.md#projects) is the main place to manage projects. **Projects** in the task box opens the same list as a dialog, a shortcut that keeps you at the task box.

![The Projects dialog listing two projects with their repos, and the Name and Repo URL fields to add one](images/getting-started-projects.png)

- **Add a project.** Fill in **Name** and **Repo URL** and press **Add**. Foundry checks the repo first, as on the first-run screen, and offers **Add anyway** when this machine cannot read it. The new project shows up in the task box and is picked for you. If the daemon refuses, a red line under the form says why, and what you typed stays.
- **Remove a project.** Press **Remove** beside it, then **Remove from every machine** to confirm. **Cancel** backs out. Foundry refuses while a live workspace made from the project exists, and says so beside the project.
- **Close** leaves the dialog and clears anything half typed.

With no projects at all, the first-run screen asks for a repo before the task (see [With no project yet](#with-no-project-yet)), and the New task dialog says "No projects yet" and offers **Add a project**.

Each project row also has the factory controls: a switch and the GitHub logins it acts as. They are covered in [Turn a project's factory on](factory.md#turn-a-projects-factory-on).

## Where next

- [The Flow board](board.md): every workspace and factory run at a glance, notifications and the jump palette.
- [Working in a terminal](sessions.md): working inside one session or shell.
