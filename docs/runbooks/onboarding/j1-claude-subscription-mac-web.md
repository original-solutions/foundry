# J1: a Claude subscription on one Mac, from the web

Status: outline, drafted with [onboarding-personas.md](../../specs/onboarding-personas.md) (version 3) on 2026-12-21. Written from [Installing foundryd](../../install.md) and the [user guide](../../guide/README.md) on `main`, and not yet walked with a real credential. The first walk fills in each Record line and the Record block at the end, and corrects any step that did not go as written.

Journey J1: persona PA (a Claude Pro or Max subscription), one Mac, gateway off, local builds, review off, Director off, the web UI. Walk it with the `onboarding-friction-loop` skill, before each release that touches install, sign-in, projects or the factory. [The onboarding runbooks](README.md) lists the other journeys.

## Before you start

1. **A clean account.** Make a new macOS user account for this walk, on a Mac with Apple silicon, and log in to it. Clean means nothing of Foundry or Claude Code is in it: no `~/.local/share/foundry`, no `~/Library/LaunchAgents/io.github.original-solutions.foundryd.plist`, no `~/.claude` and no `~/rawphp-skills`. Do not reuse an account an earlier walk used.
2. **The one credential.** PA's credential is a Claude Pro or Max subscription. It is signed in during C2, through Claude Code's own `claude auth login`, and nowhere before. Being signed in to claude.ai in the browser is fine. No other credential that reaches a model may be present: no other Claude login, no `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL` or `ANTHROPIC_AUTH_TOKEN` in the shell, no `FOUNDRY_GATEWAY_URL` and no gateway key. `env | grep -i -e anthropic -e foundry_gateway` prints nothing.
3. **What installing needs besides it.** As [What you need](../../install.md#what-you-need) says: Tailscale signed in, `gh` logged in to a GitHub account, and Claude Code on the `PATH` of this user. The GitHub login is not an AI credential. It is also the login the factory acts as in C5, so it needs write access to the test repo.
4. **A test repo.** A repo at `https://github.com/<owner>/<repo>` that the GitHub login can push to, with a test command that passes on its default branch. The factory gate runs that command in C5. That branch must have no `.dw/config.yml` with a `factory` block, or C4 opens with an empty task box. A repo from an earlier walk has one: remove the file from the default branch first.
5. **Names used below.** `<home>` is the data directory, `~/.local/share/foundry` unless `FOUNDRY_HOME` is set. `<login>` is the GitHub login. `<tag>` is the release being walked.
6. **A clock.** Note the time as you run the first command of C1. The Record block asks for the minutes from then to the first pull request.

Record: date, the release tag, the macOS version, Claude Code's version (`claude --version`).

## C1 Install

1. **Get the binary**, as [Get the binary](../../install.md#get-the-binary) says:

   ```sh
   gh release download <tag> --repo original-solutions/foundry --pattern 'foundryd-aarch64-macos.tar.gz'
   tar -xzf foundryd-aarch64-macos.tar.gz
   ```

   The archive holds `foundryd` and `foundry-holder`. Keep them in the same folder.
2. **No gateway.** Leave `FOUNDRY_GATEWAY_URL` unset, as [Before you install](../../install.md#before-you-install) says for a machine with no gateway. The sign-in comes in C2.
3. **Install**, as [macOS](../../install.md#macos) says:

   ```sh
   ./foundryd install
   ```

   It copies both binaries to `<home>/versions/<version>/`, points `<home>/current` at that folder, and loads the launchd agent. The log is `~/Library/Logs/foundry/foundryd.log`.
4. **Check the daemon runs.** `<home>/current/foundryd status` prints this Mac on one line with its state `online`. A daemon that does not answer says so and exits 1: read the log.

Passes when: the documented commands, run as written on a clean account, leave a running daemon

Record: minutes for C1, and each command that did not run as written.

## C2 Sign-in

C2 to C4 are one timed walk of the first-run screen, **Four steps to Claude at work** ([The first-run screen](../../guide/getting-started.md#the-first-run-screen)). Its goal is 30 seconds or less from the first page load to **Working** ([first-session.md](../../specs/first-session.md#goal)). Read C2 to C4 before you start, and sign in to claude.ai and GitHub in the browser first, so the walk times Foundry and not the passwords. Record the screen and read the times from the recording afterwards.

1. **Open the UI**, as [Open the UI](../../install.md#open-the-ui) says:

   ```sh
   <home>/current/foundryd dashboard
   ```

   It prints `http://127.0.0.1:7433/` and opens it in the browser. The clock starts at this first page load. The first-run screen shows **Sign in to Claude**, **Sign in to GitHub**, **Pick a repo** and **Start your first task**, in that order, with the first open. If it opens on the Flow board instead, record that as a dead end.
2. **Sign in to Claude.** Press **Sign in to Claude**, leave this Mac picked and press **Open terminal**. A terminal opens running `claude auth login`. Choose the Claude subscription login and finish it in the browser, in Anthropic's own flow, with the Pro or Max account. The dialog closes by itself, the step gets a tick with the account, and **Sign in to GitHub** opens.
3. **Sign in to GitHub.** Press **Sign in with GitHub** and finish GitHub's own sign-in in the browser, as the login from Before you start. The dialog closes by itself, the step gets a tick with the login, and **Pick a repo** opens.
4. **Check the row, after C4 has stopped the clock.** Open **Settings**, then **AI accounts**. Under **Claude**, the account has a row with its plan, and its sign-in line reads `Ready` ([AI accounts](../../guide/settings.md#ai-accounts)). A row that reads anything else, or a sign-in that adds no row, says the next step on screen.

Passes when: the AI account shows Ready, or the screen says the one next step

Record: what the row read, whether each dialog closed by itself, and any sign-in that failed, with the reason its dialog gave.

## C3 Project

1. **Pick the repo.** Under **Pick a repo**, the list is already open with the cursor in **Search by owner or name**. Type part of the test repo's name and press `Enter` on it. If it is not in the list, note what the line under the list says, then press **Use a repo address instead** and paste `https://github.com/<owner>/<repo>`.
2. **Check it arrived.** The step gets a tick with the project's face and repo, and **Start your first task** opens without waiting for the download. The step reads `Downloading <repo>…` until the download is done. A refusal or a failed download says why, and a failed download offers **Try again**.

Passes when: a repo picked from the list on the first-run screen, or given there by its address, is added as an `https://github.com/` project, and the task step opens on it

Record: whether the repo was in the list, what Foundry named the project, and any refusal.

## C4 Manual session

1. **Start the task.** The test repo has no `.dw/config.yml`, so the box already holds the task that writes one and opens a pull request with it. Leave it as it is, and leave **with** on the model from Settings → AI accounts. Press **Start**, or `Cmd+Enter`. For a repo added by its address the box is empty: type `List the files at the repo's root and change nothing.` instead.
2. **Watch it start.** The line under the box says `Making … from the default branch…`, then `Starting opus on your task…`, as [After you press Start](../../guide/getting-started.md#after-you-press-start) says. The session's terminal opens. The clock stops when its tab shows **Working**.
3. **Watch its state.** The tab shows **Working** while Claude works, then **Ready** once the turn is done. The spec's check says Done; the guide's [Session states](../../guide/sessions.md#session-states) calls that state **Ready**. Foundry reads the state from Claude Code's hooks, so do not type into the terminal until it changes, unless the tab shows **Needs you**: the task asks you for a test command when it finds none.

Passes when: a task started from the first-run screen's task step shows Working, then finishes its prompt and shows Done from its hooks

Record: seconds from the first page load to **Working**, and where most of them went; seconds from **Start** to **Ready**; the pull request the task opened; and any state the tab showed that the guide does not name.

## C5 Factory

1. **Store the GitHub token.** The GitHub sign-in of C2 already stored it, so go to step 2. Only if you skipped that sign-in, store it as [GitHub tokens and the default login](../../install.md#github-tokens-and-the-default-login) says. The command reads one line from stdin and never prints it. Paste the token of the `gh` login, or a classic token with the `repo` and `workflow` scopes, and press Enter:

   ```sh
   <home>/current/foundryd secret set github:<login>
   ```

   Write the login in the case GitHub shows it.
2. **Name the default login:**

   ```sh
   <home>/current/foundryd github default <login>
   ```

3. **Install the `factory-build` skill**, as [The `factory-build` skill](../../install.md#the-factory-build-skill) says:

   ```sh
   git clone https://github.com/rawphp/skills ~/rawphp-skills
   cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh
   ```

4. **Write the factory block.** If C4 opened a pull request that adds `.dw/config.yml`, check it out, run `<home>/current/foundryd factory check`, which exits 0, and merge it. Otherwise write the block as [Check a `.dw/config.yml` before it merges](../../install.md#check-a-dwconfigyml-before-it-merges) says. In a clone of the test repo, from its root:

   ```sh
   mkdir -p .dw
   <home>/current/foundryd factory init --login <login> --gate '<test command>' > .dw/config.yml
   <home>/current/foundryd factory check
   ```

   `factory check` exits 0. The file has no review key, so review is off, as J1 needs. Commit `.dw/config.yml` to the repo's default branch and push it yourself: Foundry never commits it.
5. **Turn the factory on**, as [Turn a project's factory on](../../install.md#turn-a-projects-factory-on) says. Click **Projects** in the task box, then the project's **Factory off** switch, which then reads **Factory on**. Leave the logins blank: the project takes the default login from step 2.
6. **Give it an issue.** On GitHub, file an issue on the test repo that asks for one small change the test command can check, and label it `factory:ready`.

   The factory makes the `factory:` labels a repo lacks, as [An issue's labels](../../guide/factory.md#an-issues-labels) says, once it is on and its config loads. If the test repo still has no `factory:ready` label after two minutes, record that as a dead end, then make it with `gh label create factory:ready --repo <owner>/<repo>`.
7. **Watch the run.** On the Flow board the run's card moves through the columns. On GitHub the issue's label moves to `factory:building`, a pull request opens from the factory's branch, and once the gate passes the label reads `factory:pr-open`. [The factory](../../guide/factory.md) says what each step means. Note the time the pull request opens.

Passes when: `foundryd factory init --login <login> --gate '<test command>'` output passes `factory check`; a `factory:ready` issue becomes a pull request with a green gate

Record: the issue and pull request numbers, the minutes from labelling to the pull request, and any **Factory idle**, **Run stuck** or **Run needs info** met on the way ([When a run needs you](../../guide/factory.md#when-a-run-needs-you)).

## C6 Schedule

1. **Make a schedule**, as [Repeat a task on a schedule](../../guide/getting-started.md#repeat-a-task-on-a-schedule) says. Click **New task** in the top bar. Write a short task that changes nothing, and pick the project. Beside the model button, set **Effort** to a value other than the default, such as `low`. Set **Repeat** to **Every day** and **Time** to three minutes from now. Press **Schedule**. The dialog says `Scheduled. Next run …`.
2. **Check the row.** Open **Settings**, then **Schedules**. The schedule's row reads the time you set, `next …` with that time, its model, then its effort. It names its zone only when that is not the browser's ([Schedules](../../guide/settings.md#schedules)).
3. **Wait for it.** At the time, a workspace named from the task with the date and time after it, such as `list-the-files-261221-0930`, appears and its session starts. The row then reads `fired today …`.
4. **Check the effort.** While the fired session runs, `ps ax -o args= | grep -e --effort` in Terminal shows its `claude` command with `--effort low`, the effort the schedule was saved with.
5. **Remove it.** Open the row's **⋯** menu and choose **Remove**, then click **Remove schedule**.

Passes when: a schedule fires on time and carries its effort (#1877)

Record: the time set, the time it fired, and the effort the fired session ran at.

## C7 Director

Does not apply: the Director is off in J1. Leave **Run needs info** on **Off** in Settings → Director, and name no Director login in Settings → Projects.

Passes when: when on: a question gets an answer through the project's own GitHub connection, its App or its login, with no second login (OP-Q3). A ruling on a disputed review finding posts the same way unless the project names a Director login; while a named login's token is missing, a ruling that waits for it shows the `director_token_missing` card ([one-director.md](../../specs/one-director.md), M6; built in #1916)

Record: not applicable.

## C8 Pause

1. **Pause the Mac**, as [Pause a machine](../../guide/settings.md#pause-a-machine) says. Open **Settings**, then **Machines**, then click this Mac's row. At the top of its page, turn off **Take new work**. It saves at once and reads an amber **Paused**.
2. **Give the factory work.** File a second small issue on the test repo and label it `factory:ready`.
3. **Check it waits.** In the project's **Up next** ([What each project shows](../../guide/factory.md#what-each-project-shows)), the issue reads `every machine that can take it is paused:` and why. On GitHub it keeps `factory:ready`. Nothing goes stuck and no attention item calls it a failure.
4. **Resume.** Turn the switch on. It reads **Taking work**. The issue is claimed and moves to `factory:building`.

Passes when: on one machine, a pause makes work wait with "every machine that can take it is paused", not fail (#1875)

Record: the reason Up next showed, word for word, and the minutes from resuming to the claim.

## C9 No dead end

1. **Go back over C1 to C8.** List every refusal, hold or alert the walk met: a command that exited non-zero, a red line under a field, an attention item such as **Claude Code logged out**, a card in **Need you**, and each waiting reason.
2. **Check each one.** For each, note whether it named the next step, and whether that step got past it.
3. **Write each that did not** as a dead end in the Record block below.

Passes when: every refusal, hold or alert names the next step

## Record

- Date:
- Release:
- OS: the macOS version and the Mac's chip
- Seconds from the first page load to **Working** (C2 to C4; the goal is 30 or less):
- Minutes from the first install command to the first pull request:
- Dead ends, one line each: where, what it said, what got past it.
