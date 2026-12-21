# New task

A user starts Claude on a task from the first-run screen, the New task dialog or the jump palette, and adds a session or shell to a workspace that already exists.

Source: web/src/Launchpad.tsx, web/src/slashSkills.ts, web/src/FirstPrompt.tsx, web/src/FirstRepo.tsx, web/src/NewTask.tsx, web/src/NewSession.tsx, web/src/SplitTasks.tsx, web/src/Composer.tsx, web/src/composerPlan.ts, web/src/ScheduleFields.tsx, web/src/composerDraft.tsx, web/src/Attachments.tsx, web/src/launch.ts

## Sub-features

- **First-run screen**: with no workspaces and no live factory runs, `/` opens on heading `What should Claude work on?` with the task box, project, base, model and workspace fields, and the list `What you will see`.
- **First repo step**: with no project at all, the screen asks for a repo before the task box shows.
- **Dialog start**: the top bar's button `New task` opens dialog `New task`.
- **Name and branch**: the task text names the workspace and branch. A name typed into `Workspace name` replaces it.
- **Taken name**: a typed workspace name the project already has is refused.
- **Session did not start**: when the workspace is made but its session does not start, the dialog stays open on `The workspace was made, but its session did not start: <reason>. To archive it or open a shell in it, type <workspace> in Jump to anything.` The workspace has no card on the board; the palette's `Archive <workspace>…` row archives it.
- **Machines page task**: button `New task here on <machine>` opens the dialog.
- **Skill suggestions**: a task box holding only `/` and a name lists the fleet's skills; `Tab` or `Enter` fills in `/foundry:<name> `.
- **Split**: a task written as a list starts one workspace per item.
- **Attach files**: files go with the task, and their paths are added to the first prompt.
- **New session**: another Claude session in an existing workspace.
- **Stored defaults**: New task and New session start on the model set under Settings → AI accounts, and New session on its effort.
- **New shell**: a plain shell in an existing workspace.
- **Jump palette task**: the palette's last row starts a task from what you typed, and `⌘ Enter` / `Ctrl Enter` in the palette does the same from any option. A number that matches nothing, such as `4242` or `#4242`, gets no such row. With nothing typed, option `New task` opens the dialog empty. With two or more projects the row names the project the dialog opens set to and `Tab` lists the others.
- **Repeat**: combobox `Repeat` turns `Start` into `Schedule`.
- **Share**: a phone or browser share opens the dialog filled in.

## How to get to it (user POV)

- First-run screen: open `/` on a fleet with no workspaces and no live factory runs.
- Button `New task` in the top bar (role `banner`), on every page.
- Button `Jump to` in the top bar, or `⌘K` / `Ctrl K`. With nothing typed, click option `New task` (below the session rows, not first) to open the dialog empty. Type words and pick option `New task “<words>”`, or press `⌘ Enter` / `Ctrl Enter` with any option picked (with nothing typed it opens the dialog empty). A number that matches nothing offers no `New task` row and `⌘ Enter` does nothing; add a word (`4242 things`). With two or more projects the option is `New task “<words>” in <project>`: a project name typed as the first word, with or without a colon, picks it and leaves the task (`storefront add a dark mode toggle` → `New task “add a dark mode toggle” in storefront`), else the open terminal's project, else the project `Filter Flow` shows, else the first project. `Tab` on it lists listbox `Actions for New task “<words>” in <project>` with options `New task in <project>`, its own project first; each opens dialog `New task` with that project's radio checked. The wide preview (region `Preview of New task “<words>” in <project>`) reads `In <project>.` and why (`You typed it first.`, `The project of the terminal you have open.`, `Flow shows only its cards.` or `The first project, since nothing typed or open names one.`) and list `Tab lists` (driven on the seed stack, four projects: `storefront add a dark mode toggle`, Enter, radio `storefront` checked; `cart coupon`, `⌘ Enter` on the first option opens the dialog with `cart coupon`).
- `⌘ Enter` / `Ctrl Enter` in the task box presses `Start`.
- New session or shell: button `New in <workspace>` (the `+` at the end of a terminal's tab strip), then menuitem `New session…` or `New shell`. A Flow card's right-click menu has menuitems `New session in <workspace>` and `New shell in <workspace>`.
- Machines page: button `New task here on <machine>` opens the dialog.
- Share: `/?share=<id>`.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with no workspaces and no live factory runs, so `/` shows the first-run screen.
- No workspace named `fm-newtask-*`.
- No shared model or effort stored, or the ones Cleanup leaves: Settings → `AI accounts` shows buttons `Model opus` and `Effort high`.
- For Skill suggestions, skills `weekly-deps`, `deps-audit` and `release-notes` uploaded: `curl -X POST -H 'content-type: application/x-tar' --data-binary @<name>.tar http://127.0.0.1:$API_PORT/api/skills`, where each tar holds one `SKILL.md` whose frontmatter has `name` and a one-line `description` (a second description line is refused: `no name of 1 to 64 lowercase letters`).

- **First-run screen.** Open the UI. Heading `What should Claude work on?` shows, radio `demo` is checked in radiogroup `Project`, combobox `Model` holds `opus`, and the text `on this machine` shows. Textbox `Workspace name` shows the placeholder `named from the task`. Fill textbox `What should Claude work on?` with `fm-newtask-first` and click button `Start`. The URL becomes `/terminals/<id>` and the terminal shows `PROMPT="fm-newtask-first"`.
- **Dialog start.** Click button `New task` in the top bar. In dialog `New task`, fill textbox `What should Claude work on?` with `fm-newtask-dialog`, check radio `demo`, click button `Start`. The terminal shows `PROMPT="fm-newtask-dialog"`.
- **Name and branch.** Open dialog `New task` and fill the task with `fm-newtask-name`. Textbox `Workspace name` shows the placeholder `fm-newtask-name`, and the branch under it reads `fm-newtask-name`. Fill `Workspace name` with `fm-newtask-custom`; the branch reads `fm-newtask-custom`. Click `Start`. The terminal's tablist is `Terminals in fm-newtask-custom` and the terminal shows `PROMPT="fm-newtask-name"`.
- **Taken name.** Open dialog `New task`, fill the task with `fm-newtask-taken` and `Workspace name` with `fm-newtask-custom`. The text `demo already has a workspace on fm-newtask-custom. Pick another name.` shows and button `Start` is disabled. Press `Escape`.
- **Skill suggestions.** Click button `New task` in the top bar. In dialog `New task`, click textbox `What should Claude work on?` and type `/`. Listbox `Skills` lists option `/foundry:deps-audit` first, each with its description's first line. Type `dep`: only `/foundry:deps-audit` and `/foundry:weekly-deps` remain. Press `ArrowDown`, then `Tab`. The box holds `/foundry:weekly-deps ` and keeps focus, and the list is gone. Type `bump everything` and click `Start`. The dialog closes and the terminal shows `PROMPT="/foundry:weekly-deps bump everything"`. Open dialog `New task` again, type `/rel` and press `Escape`: the list hides and the dialog stays. A second `Escape` closes it.
- **Split.** Open dialog `New task` and fill the task with three lines: `- fm-newtask-one`, `- fm-newtask-two`, `- fm-newtask-three`. Click button `Split into 3 tasks`. List `Workspaces to make` shows and the button reads `Start 3`. Click it. The page stays where it was (the Flow board, when you started there), which gains `fm-newtask-one`, `fm-newtask-two` and `fm-newtask-three`.
- **Attach files.** Open dialog `New task`, click the `Attach files` paperclip and choose a small file. List `Attached files` shows its name with button `Remove <name>`. Fill the task with `fm-newtask-attach` and click `Start`. The terminal shows `PROMPT="fm-newtask-attach` followed by the file's path under the daemon's `files/` folder.
- **New session.** On that terminal, click button `New in fm-newtask-attach`, then menuitem `New session…`. Dialog `New session` reads `Workspace` `demo · fm-newtask-attach · fm-machine` and has textbox `Prompt`, button `Claude · opus · high` under `Model`, and `Account` `Gateway`. Click button `Attach files`, the paperclip in the prompt box, and choose a small file: list `Attached files` shows its name. Fill `Prompt` with `fm-newtask-session` and click `Start session`. A new terminal shows `PROMPT="fm-newtask-session` followed by the file's path under the daemon's `files/` folder, and the tabs read `opus 1` and `opus 2`.
- **New shell.** Click button `New in fm-newtask-attach`, then menuitem `New shell`. A new terminal shows a `$` prompt and tablist `Terminals in fm-newtask-attach` gains tab `shell`.
- **Jump palette task.** Click button `Jump to` and type `4242`. The listbox has no option and reads `No issue or pull request #4242 is on the Flow board.` Press `Enter`: nothing happens and the palette stays open. Type `#4242` instead: the same. Type `4242 things`: option `New task “4242 things”` shows, with `Nothing matches “4242 things”. ↵ makes it a task for Claude.` Replace the text with `fm-newtask-jump` and press `Enter` (the new-task option is then first) on option `New task “fm-newtask-jump”`. Dialog `New task` opens with that text. Click `Start`. The terminal shows `PROMPT="fm-newtask-jump"`.
- **Machines page task.** Click link `Machines` in navigation `Foundry`, then button `New task here on fm-machine`. Dialog `New task` opens with the text `on this machine`. Press `Escape`. Back on the Flow board, right-click a card's heading: the menu lists menuitems `New session in <workspace>` and `New shell in <workspace>`. Press `Escape`.
- **Persistence.** Reload. The terminal still shows its `PROMPT=` line. Click button `Jump to` in the top bar: listbox `Sessions, shells, views and actions` lists every `fm-newtask-…` session as an option reading `<workspace> / opus … Ready`. Sessions are named for their workspace, so the task `fm-newtask-name` shows as `fm-newtask-custom`, and a workspace with two sessions numbers them (`fm-newtask-attach / opus 1`, `fm-newtask-attach / opus 2`). Press `Escape`. Each workspace also has its card on the Flow board.
- **Stored defaults.** Click link `Settings` in the top bar, then `AI accounts`. Click button `Model opus` and menuitemradio `sonnet`, then button `Effort high` and menuitemradio `max`. Open a terminal of `fm-newtask-attach`, click button `New in fm-newtask-attach`, then menuitem `New session…`: the `Model` button reads `Claude · sonnet · max`. Press `Escape`. Click button `New task` in the top bar: combobox `Model` holds `sonnet`. Press `Escape`. Back in Settings → `AI accounts`, click button `Model sonnet` and menuitemradio `opus`, then button `Effort max` and menuitemradio `high` (exact name; `xhigh` also matches `high`). After a reload the buttons read `Model opus` and `Effort high`, New session reads `Claude · opus · high` and combobox `Model` in New task holds `opus`.
- **Session did not start.** Refuse `POST /api/workspaces/*/sessions` in the browser (Playwright `page.route`, answering `503` with `{"error":"the machine is busy"}`). Open dialog `New task`, fill the task with `fm-shell-nosession` and click `Start`. The dialog stays open and reads `The workspace was made, but its session did not start: the machine is busy. To archive it or open a shell in it, type fm-shell-nosession in Jump to anything.` Press `Escape` and remove the route. Press `Ctrl K` and type `fm-shell-nosession`: the options are `New shell in fm-shell-nosession`, `Archive fm-shell-nosession…` and `New task “fm-shell-nosession”`. Click `Archive fm-shell-nosession…`, then button `Archive` in dialog `Archive fm-shell-nosession?`. Typed again, the name offers only `New task “fm-shell-nosession”`.
- **Cleanup.** On the Flow board, for each `fm-newtask-*` workspace, right-click its card's heading, choose menuitem `Archive <workspace>…`, then click button `Archive` in dialog `Archive <workspace>?`. None remain, and `/` shows the first-run screen again.

## Gotchas

- The first-run screen shows whenever the fleet has no workspaces and no live factory runs, including after every workspace is archived. A live factory run, such as one waiting for its pull request to merge, keeps `/` on the Flow columns; a held-up run does not.
- The first repo step (heading `Two steps to Claude at work`, textbox `Repo URL`, textbox `Project name`, button `Add`) needs a fleet with no project. `demo` must stay, so it is not driven here. Likewise the `Projects` dialog's `Add a project` only shows with no projects.
- The `Machine` combobox replaces `on this machine` only with a second machine or Vims. Paste or drop and the Share messages were not driven. Attaching 12 files keeps 10 and alerts `At most 10 files. Left out many-11.txt, many-12.txt.`; removing a chip clears that alert and moves the keyboard to the next chip's `Remove` button, or to `Attach files` after the last.
- A task text matching an existing workspace is not refused. The name is numbered instead (`fm-newtask-custom-2`). Only a name typed into `Workspace name` is refused.
- With a fleet alert or an idle session, link `Flow` in navigation `Foundry` is named `Flow, <n> needs you` / `Flow, <n> need you`. Match it as `role=link[name=/^Flow/]`; the exact name `Flow` finds nothing.
- `Settings` is also a link inside a fleet alert. Scope it to role `banner` too.
- The `Attach files` button is a hidden file input. Click the `Attach files` label (the paperclip); the inner button is covered and the click times out.
- `Start` is disabled with no task text, even with files attached.
- `Start 3` keeps you on the Flow board. Every other start moves to the new terminal.
- A skill task's workspace is named from the whole command, `foundry:weekly-deps bump everything`, on branch `foundry-weekly-deps-bump-everything`.
- The jump palette's option uses curly quotes: `New task “<words>”`.
- A palette query that is only a number, with or without `#`, and that matches nothing reads `No issue or pull request #<n> is on the Flow board.`, lists no option and `Enter` does nothing. A number that matches a row keeps the New task row: with workspace `fm-newtask-4242`, `4242` lists `fm-newtask-4242 / opus fm-newtask-4242 Ready`, `New shell in fm-newtask-4242` and `New task “4242”`, and `Enter` opens the session's terminal. Clicking `New task “4242”` opens dialog `New task` with `4242`. `#4242` matches nothing there and shows the message. Add a word for a task that starts with a number: `4242 things` still offers `New task “4242 things”`.
- The dialog never keeps a draft.
- `Repeat` (Schedule), the machine menu (needs a second machine) and Share (needs a stored share) are not driven here.
- A plain launch, without `FOUNDRY_E2E_FRESH=1`, shows no fleet alert: `GET /api/attention` answers `{"items":[]}`, since its gateway has a URL and no `gateway-management` key. The fresh app's attention differs (see the README's `Fresh app`).
