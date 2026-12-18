# Terminal

A user works in one terminal of a workspace at `/terminals/<id>`: types into a session or shell, reads its changes and steps, nudges an idle session, finds text, splits the view, and ends, clears, archives or resumes.

Source: web/src/TerminalPane.tsx, web/src/TerminalHeader.tsx, web/src/TabStrip.tsx, web/src/TerminalMenu.tsx, web/src/ChangesPanel.tsx, web/src/StepsPanel.tsx, web/src/NextSteps.tsx, web/src/FindBar.tsx, web/src/KeySheet.tsx, web/src/KeyBar.tsx, web/src/Archive.tsx, web/src/Handoff.tsx, web/src/SessionName.tsx, web/src/StepsFiles.tsx

## Sub-features

- **Place**: the header reads the project, `/`, the workspace and, when wide, the machine; then link `Issue #<n>` for a factory run's issue, and the pull request's state, as a link to it, or `No PR`.
- **Type**: a session takes prompts and a shell takes commands.
- **Tabs**: tablist `Terminals in <workspace>` holds the workspace's sessions, then its shells. The terminal that runs the project's `provision` commands when the workspace is made is tab `setup`; other shells are `shell`, numbered among themselves. The open tab is the strip's one Tab stop; `ArrowLeft`, `ArrowRight`, `Home` and `End` move along the tabs and `Enter` opens the focused one.
- **New shell**: button `New in <workspace>`, then menuitem `New shell`.
- **Changes**: dialog `Changes in <workspace>` lists every file changed since the base branch, with a diff and a `Viewed` checkbox per file.
- **Next steps**: group `Next for <session>` holds buttons such as `Commit 1 file` for a `Ready` session whose workspace has something to ship.
- **Steps**: complementary `Steps` lists the session's turns, by `Turns` or by `Files`. Opened from the keyboard (`Enter` or `Space` on button `Steps`), the keyboard lands on button `Close steps`; a click leaves it on `Steps`.
- **Find**: searchbox `Find in <terminal>` over the terminal, with a match count and buttons `Older match`, `Newer match` and `Close find`.
- **Keyboard sheet**: dialog `Keyboard` lists every shortcut. Its group `A terminal`, after `Anywhere`, says `Tab` goes to the program, as every key does in a terminal: on a Mac all but the `⌘` ones, with `⌘K` taking the keyboard out; elsewhere Ctrl ones included.
- **Split**: button `Open beside` puts a second terminal beside this one. Its dialog and its combobox are both named `Open beside <workspace> / <session>`.
- **End**: stops a running terminal after a question. An ended session's page stays open.
- **Clear**: removes an ended or failed terminal, without a question. A terminal that ended by itself shows `Ended` under it with a button `Clear`; the menu has `Clear`, and `Clear N ended in <workspace>` when others have ended too.
- **Archive**: stops the workspace's terminals and removes its folder, keeping the branch.
- **Resume**: an ended session's page reads `Ended. You can resume it until <date>.` with a button `Resume`, for 7 days after it ended. The jump palette lists it under `Ended sessions` (with how many) as its name, `<workspace> · <model>` below (only `<model>` when not renamed, `· workspace archived` after an archive) and its age at the right; its preview says until when it can be resumed.
- **Key bar**: a touch-only bar of keys under the terminal.
- **Rename**: menuitem `Rename` on a session, or double-click the session's tab; textbox `Session name`.
- **Links**: ⌘-click (Ctrl-click elsewhere) a URL in the terminal opens a new tab, and a changed file's path opens its diff. Not driven: the fake agent prints no URL.
- **Hand a file to Claude**: drop or paste a file on the terminal to type its path.

## How to get to it (user POV)

- Starting a task (see [new-task](new-task.md)), link `Open` or `Enter` on the workspace's card on the [Flow](flow.md) board, a terminal row in the card's peek, or the terminal's option in the jump palette. The URL is `/terminals/<id>`. An ended session's page is its option under `Ended sessions` in the jump palette.
- Header buttons: `Changes`, `Steps`, `Find`, `Open beside`, `More`.
- Button `More`, or right-click a tab, for `Changes in …`, `New session in …`, `New shell in …`, `End …` (a running terminal), `Clear` (an ended one), `Clear N ended in …` (when others have ended) and `Archive …`. `Steps` and `Rename` show for a session only. Right-clicking a tab other than the open one also lists `Open` and `Open beside`.
- `⌘F` finds and `⌘\` splits. With nothing focused, `⌘,` opens `/settings` and `?` opens the keyboard sheet; neither works while the terminal has focus.

## Driving it

Preconditions:

- The app from the README's `Run the app`, with no `fm-terminal-*` workspace.
- One session started from dialog `New task` with task `fm-terminal-start` and project `demo` (see [new-task](new-task.md)). The browser lands on its terminal, which shows `fake agent ready` and `PROMPT="fm-terminal-start"`.

- **Place.** The terminal's header (`Open terminal`) reads `demo`, `/`, `fm-terminal-start`, `fm-machine`, then `No PR`, and has no link `Issue #<n>`. `demo` has title `demo`, the `/` is `aria-hidden`, and `No PR` has title `Branch fm-terminal-start · not pushed`.
- **New shell.** Click button `New in fm-terminal-start`, then menuitem `New shell`. The URL changes to a new `/terminals/<id>` and tablist `Terminals in fm-terminal-start` gains tab `shell` (named `shell Open` while selected).
- **Type.** Click in the shell's terminal, type `echo fm-terminal-$((6*7))` and press `Enter`. The terminal shows `fm-terminal-42`.
- **Changes.** In the shell, run `echo hi > fm-terminal-file.txt`. Click button `Changes`. Dialog `Changes in fm-terminal-start` reads `1 uncommitted` and lists `fm-terminal-file.txt`, marked `New` and `Uncommitted`, `+1 −0`, with checkbox `Viewed`. Click button `Close changes`.
- **Next steps.** Click the session's tab (`opus fm-terminal-start Ready`). Group `Next for opus` has button `Commit 1 file`. Click it. The session's terminal shows the typed prompt `Commit the uncommitted changes, with a message that says what they do.` the button turns disabled, and `Sent` shows beside it once the prompt reached the session.
- **Steps.** Click button `Steps`. Complementary `Steps` has heading `Steps`, group `Show steps by` with `Turns` pressed, and a turn `“fm-terminal-start” no tools`. Click `Files`; it reads `No files or commands yet.` Click `Turns`. Click the `shell` tab (match `/^shell/`); the column says `A shell has no hooks`. Click button `Close steps`; the keyboard is back in the terminal. Blur the terminal, press `Tab` until button `Steps` has focus (after `New in …` and `Changes`) and press `Enter`: the column opens with the focus ring on button `Close steps`. Press `Enter`: the column closes and the keyboard is in the terminal. Click button `Steps`: the keyboard stays on `Steps`. Click `Close steps`.
- **Find.** On the shell, click button `Find`. Searchbox `Find in shell` takes focus. Type `fm-terminal-4`. The status reads `1 of 1`. Press `Escape`.
- **Keyboard sheet.** With no field or terminal focused, press `?`. Dialog `Keyboard` opens. Its heading `A terminal` follows `Anywhere`, with one row `Tab` reading `Goes to the program, as every key does in a terminal, Ctrl ones included` (with the platform set to `MacIntel`: `Goes to the program, as every key does in a terminal but the ⌘ ones above; ⌘K takes the keyboard out`). Press `Escape`.
- **Split.** Click button `Open beside`. Dialog `Open beside fm-terminal-start / shell` lists option `fm-terminal-start / opus fm-terminal-start Ready` and option `New shell in fm-terminal-start`. Press `Enter`. Two panes show, each with button `Close pane`. Click one `Close pane`; one pane remains, and the keyboard is in its terminal.
- **Persistence.** Reload. The tabs are still there, and the shell's terminal still shows `fm-terminal-42`.
- **Rename.** Double-click the session's tab. Textbox `Session name` takes `fm-terminal-renamed` and `Enter` renames the tab to `opus fm-terminal-renamed Ready`. The `More` menu's `Rename` opens the same textbox.
- **End.** On the shell, click button `More`, then menuitem `End shell…`. Dialog `End shell?` asks, with no word of resuming. Click button `End`. The shell's tab goes at once and the session's tab is selected. The session keeps running for the next step.
- **Clear.** Start another shell from `New in fm-terminal-start`, type `exit` and press `Enter`. Its tab reads `shell Ended` while selected, and under the terminal `Ended` shows with a button `Clear` and no `Resume`. `More` lists menuitem `Clear`. Start and `exit` a second shell the same way; with two shells the tabs read `shell 1` and `shell 2`. Click the session's tab, click `More`, then menuitem `Clear 2 ended in fm-terminal-start`: both shell tabs go, with no question, and the session's tab remains.
- **End the session.** On the session, `More` then `End fm-terminal-renamed…` asks `End fm-terminal-renamed?` and reads `You can resume it for 7 days.` Click `End`. The tab strip goes, but the browser stays on the session's URL: the page shows `fm-terminal-renamed`, `fm-terminal-start` and button `Resume`, and once the ended state arrives, `Ended. You can resume it until <date>.` with `Resume` enabled and focused. A reload keeps the page.
- **Resume.** Open `/` and click button `Jump to` in the banner. With an empty query, section `Ended sessions 1` lists option `fm-terminal-renamed fm-terminal-start · opus 1s ago` before `Do`, and its preview `Preview of fm-terminal-renamed` reads `Ended 1s ago`, `An opus session. You can resume it until <date>.` and `Opens its page. Resume picks up its last conversation in a new terminal.`, then list `Tab lists` with `Resume`, `Open its page` and `fm-terminal-start`'s menu items. Type `renamed`: the option stays, above `New task “renamed”`. Press `Enter`: the browser opens the same ended page, which does not resume. Click button `Resume`. `POST /api/sessions/<id>/unsettle` answers `200` with `{"terminal":"<new id>"}`, and the browser pushes `/terminals/<new id>`, whose terminal shows `fake agent ready` and takes the keyboard, and whose tab reads `opus Ready`. The jump palette then lists `fm-terminal-start / opus` under `Idle` and no ended session. Resuming from the palette: on an ended option press `Tab`; listbox `Actions for <workspace> / <name>` lists `Resume`, `Open its page`, then `Changes in <workspace>` to `Archive <workspace>…` while the workspace is live (no `Resume` when its machine is unreachable), and at 390 px wide region `Preview of <name>` sits above it, reading `Ended <age>` and `An <model> session. You can resume it until <date>.` `Enter` on `Resume` sends the same `POST /api/sessions/<id>/unsettle` and puts the palette back on its list, the ended option reading `Resuming…` and status `Resuming <name>…` at its foot, until the answer pushes `/terminals/<new id>` and the palette closes; a refusal closes the palette and shows alert `Could not resume <name>: <reason>.` While the call runs, the option reads `Resuming…` in a palette opened again and its `Tab` list starts at `Open its page` (driven on the seed stack: `wip`, `Alt+3`, `Tab`, `Enter`, landing in about 0.2 s; `review`, with the unsettle call held in the browser, then `Escape`, `⌘K`, `review`, `Tab`). Picking option `New shell in <workspace>` reads `Starting…` on it and status `Starting a shell in <workspace>…` until the shell opens.
- **Cleanup.** Open `/`. Right-click heading `fm-terminal-start` on its Flow card and choose menuitem `Archive fm-terminal-start…`. Dialog `Archive fm-terminal-start?` lists `fm-terminal-file.txt` (`new`) under `Lost with the worktree`, `opus` under `Stops`, and reads `Its sessions can be resumed for 7 days. Uncommitted files are still lost.` Click button `Archive`. The dialog adds `Archiving now would lose this work` with `Uncommitted files` `fm-terminal-file.txt`, drops `Lost with the worktree` so the file is named once, and the button becomes `Archive anyway`. Click it. The browser stays on `/` and the card is gone. Button `Jump to` now lists `fm-terminal-start opus · workspace archived 1s ago` under `Ended sessions`, and its preview reads `Its workspace was archived. Its branch stays.`
- **Setup terminal.** In `<run-dir>/home/remote/src`, the clone of `demo`'s repo that launch.sh made, commit a `.dw/config.yml` holding `factory:` with `provision:` `- echo fm-terminal-setup`, and `git push origin main` with `GIT_ALLOW_PROTOCOL` unset. Start a task `fm-terminal-setup` from dialog `New task`. Tablist `Terminals in fm-terminal-setup` reads tab `opus fm-terminal-setup Ready`, then tab `setup`. Click tab `setup`: it reads `setup Ended`, and the terminal shows `$ echo fm-terminal-setup`, `fm-terminal-setup` and `setup passed`. A reload keeps both tabs. Archive `fm-terminal-setup` from its Flow card's heading: dialog `Archive fm-terminal-setup?` lists `setup` `Ended` under `Stops`. Click `Archive`, then remove `.dw/config.yml` in the clone again, commit and push, so later workspaces of `demo` have no setup terminal.

## Gotchas

- The terminal is a canvas unless WebGL is off. Read its text from `.xterm-rows` only in a browser started with `--disable-webgl` (see the README's Conventions).
- The terminal takes keys only after a click in it. `?` goes to the terminal while it has focus (it types a `?`); `⌘K` and `⌘F` still work from the terminal. After `Escape` closes Find, focus is back in the terminal, so blur it before `?` opens the keyboard sheet.
- The next-steps group is named for the session (`Next for opus`), not the workspace.
- The fake agent never commits, so after `Commit 1 file` the change stays and the button stays disabled until the session works again.
- Ending a terminal with `End` removes its tab at once, session or shell. A shell's page goes with it; a session's page stays, as its ended page with `Resume`. An ended or failed shell stays, with its tab's words (`Ended`, or `Failed · exit 1`) and `Clear` beside them, only when it exits by itself, as with `exit`.
- The header's `Next for <session>` group is hidden in a split; on touch the same buttons lead the key bar.
- A tab shows its status (`Ready`, `Ended`) only for the selected tab, and a session's tab name is the task text until renamed.
- A plain `exit` in the fake app's shell now reads `Ended`.
- `Resuming…` shows only while the unsettle call runs; against the fake agent it answers too fast to see.
- A resumed session starts under its workspace's name: the rename is not carried, so its tab reads `opus` again.
- Clicking the button `Clear` on the last terminal of a workspace returns the browser to `/`.
- The Archive dialog reads `N commits not pushed.` under `Kept on <branch>` (in place of `Every change is committed.`) and offers a red `Archive` when the branch has commits it has not pushed. When that read fails it reads `Could not check what is not pushed: <reason>.` and `Archive` is red too.
- Archive from a card with uncommitted files and no running terminal shows only `Archive anyway`; the two-step `Archive` then `Archive anyway` was not seen from `More`.
- The key bar shows only on a touch screen, so it is not driven here.
- The header's issue link needs a factory run and its pull request link needs GitHub, so neither is driven here; only `No PR` is.
- Steps, Changes and files for another machine need a second machine. `Push`, `Open a PR` and review next steps need GitHub.
- A Vims relay session's terminal (`located.relay`) shows no tab strip, `Changes`, `Steps` or next steps, and gains a keyboard button for a held session. It needs Vims, so it is not driven here.
