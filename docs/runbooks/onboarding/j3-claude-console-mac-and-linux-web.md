# J3: a Claude Console account on a Mac and a Linux VPS, from the web

Status: outline, drafted with [onboarding-personas.md](../../specs/onboarding-personas.md) (version 3) on 2026-12-21. Written from [Installing foundryd](../../install.md) and the [user guide](../../guide/README.md) on `main`, and not yet walked with a real credential. The first walk fills in each Record line and the Record block at the end, and corrects any step that did not go as written.

Journey J3: persona PB (an Anthropic Console account), a Mac and a Linux VPS in one fleet, gateway off, local builds, the Director on, the web UI. Walk it with the `onboarding-friction-loop` skill, before each release that touches install, sign-in, projects or the factory. [The onboarding runbooks](README.md) lists the other journeys.

**Review is off for now.** The spec's Journeys table gives J3 the `council` review. J3 runs with review off, and the council review is added to it once [council.md](../../specs/council.md#proof-before-removal)'s CN11 exit criteria are met (OP-Q1).

The spec's Linux checks gain the session permissions SP6's sandbox needs once it lands ([Order and dependencies](../../specs/onboarding-personas.md#order-and-dependencies)). Until then this runbook has none.

## Before you start

1. **A clean Mac account.** Make a new macOS user account for this walk, on a Mac with Apple silicon, and log in to it. Clean means nothing of Foundry or Claude Code is in it: no `~/.local/share/foundry`, no `~/Library/LaunchAgents/io.github.original-solutions.foundryd.plist`, no `~/.claude` and no `~/rawphp-skills`.
2. **A fresh VPS and its service user.** A new x86_64 Linux VPS with systemd, and on it a user that is not root, with `sudo`. Every Linux step below runs as that user: `whoami` prints it, never `root`. Its home holds no `~/.local/share/foundry`, `~/.claude` or `~/rawphp-skills`, and the VPS has no `/etc/systemd/system/foundryd.service`. Do not reuse a Mac account or a VPS an earlier walk used.
3. **The one credential.** PB's credential is an Anthropic Console account. It is signed in on each machine during C2, through Claude Code's own `claude auth login`, and nowhere before. No other credential that reaches a model may be present on either machine: no Claude subscription login, no `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL` or `ANTHROPIC_AUTH_TOKEN` in the shell, no `FOUNDRY_GATEWAY_URL` and no gateway key. Foundry never holds an API key, so do not make one for this walk. On each machine, `env | grep -i -e anthropic -e foundry_gateway` prints nothing.
4. **What installing needs besides it.** As [What you need](../../install.md#what-you-need) says, on each machine: Tailscale signed in to the same tailnet, `gh` logged in to a GitHub account, and Claude Code on the `PATH` of the user that runs the service.
5. **Two GitHub logins.** Neither is an AI credential.
   - The factory's login, `<login>`, the one `gh` is logged in to. It needs write access to the test repo.
   - The Director login, `<director>`: a dedicated second GitHub account that is no person's, with write access to the test repo, and a token for it with the `repo` scope (OP-Q3). It is not `<login>` and not an instructor of the repo.
6. **A test repo.** A repo at `https://github.com/<owner>/<repo>` that both logins can push to, with a test command that passes on its default branch. The factory gate runs that command in C5.
7. **Names used below.** `<home>` is the data directory on each machine, `~/.local/share/foundry` unless `FOUNDRY_HOME` is set. `<tag>` is the release being walked. `<mac>` and `<linux>` are the two machines' Tailscale names.
8. **A clock.** Note the time as you run the first command of C1. The Record block asks for the minutes from then to the first pull request.

Record: date, the release tag, the macOS version, the Linux distribution and its version, Claude Code's version on each machine (`claude --version`).

## C1 Install

1. **Install on the Mac**, as [Get the binary](../../install.md#get-the-binary) and [macOS](../../install.md#macos) say. Leave `FOUNDRY_GATEWAY_URL` unset, as [Before you install](../../install.md#before-you-install) says for a machine with no gateway.

   ```sh
   gh release download <tag> --repo original-solutions/foundry --pattern 'foundryd-aarch64-macos.tar.gz'
   tar -xzf foundryd-aarch64-macos.tar.gz
   ./foundryd install
   ```

   `<home>/current/foundryd status` prints the Mac with its state `online`. The log is `~/Library/Logs/foundry/foundryd.log`.
2. **Install on the VPS, as the service user**, as [Linux](../../install.md#linux) says. Never as root: Claude Code refuses its permission mode as root, and `install` refuses to run as root.

   ```sh
   gh release download <tag> --repo original-solutions/foundry --pattern 'foundryd-x86_64-linux.tar.gz'
   tar -xzf foundryd-x86_64-linux.tar.gz
   ./foundryd install
   ```

   Then run the lines it prints:

   ```sh
   sudo install -m 644 <home>/foundryd.service /etc/systemd/system/foundryd.service
   sudo systemctl daemon-reload
   sudo systemctl enable foundryd
   sudo systemctl restart foundryd
   ```

   `<home>/current/foundryd status` prints the VPS with its state `online`. The log is `journalctl -u foundryd`.
3. **Open the UI on the Mac**, as [Open the UI](../../install.md#open-the-ui) says: `<home>/current/foundryd dashboard` prints `http://127.0.0.1:7433/` and opens it.
4. **Add the VPS to the Mac's fleet**, as [Add a machine](../../install.md#add-a-machine) and [Add a machine](../../guide/settings.md#add-a-machine) in the guide say. Open **Settings**, then **Machines**, and click **Add machine**. Type `<linux>` and click **Add**. The dialog shows one command, such as `foundryd join 100.101.102.103 K7QX3M9PRT`. The code works once, within 10 minutes.
5. **Join on the VPS.** As the service user, run the dialog's command as `<home>/current/foundryd join <address> <code>`, then restart the service:

   ```sh
   sudo systemctl restart foundryd
   ```

   The dialog says `Waiting for <linux> to join…`, then `<linux> joined`. The VPS then shows in **Coordinator order** and as a card in the machines view, under its own Tailscale name.

Passes when: the documented commands, run as written on a clean account, leave a running daemon

Record: minutes for C1, minutes for the join, and each command that did not run as written.

## C2 Sign-in

1. **Sign in on the Mac**, as [AI accounts](../../guide/settings.md#ai-accounts) says. Open **Settings**, then **AI accounts**, and click **Add Claude account**. Pick `<mac>` and click **Open sign-in terminal**. A terminal opens running `claude auth login`. Choose Claude Code's Console login and finish it in the browser, in Anthropic's own flow, with the Console account.
2. **Sign in on the VPS** the same way: click **Add Claude account** again, pick `<linux>`, and click **Open sign-in terminal**. The terminal runs on the VPS, as the service user. Choose the Console login and finish it in the browser on the Mac.
3. **Check the rows.** Under **Claude**, the Console account has a row on each machine. Each row shows no plan, and its sign-in line reads `Ready`. The guide says a Console login has not yet been checked against a real one: if Claude Code reports no email or organisation for it, the dialog says `The sign-in could not be checked, so no account was added.` and no row appears. Record that as a dead end if it happens.
4. **The default login item.** A machine whose accounts were all signed in from Settings › AI accounts can still list a **Claude Code logged out** item for its default login, and sessions still start ([Before you install](../../install.md#before-you-install)). Note whether each such item names the next step ([When something needs you](../../guide/board.md#when-something-needs-you)).

Passes when: the AI account shows Ready, or the screen says the one next step

Record: what each row read, and which machines listed **Claude Code logged out**.

## C3 Project

1. **Go to the first-run screen.** Open `http://127.0.0.1:7433/` on the Mac. A fleet with no workspaces opens on the first-run screen ([Getting started](../../guide/getting-started.md#open-the-ui)), and with no projects it shows **Two steps to Claude at work**, as [With no project yet](../../guide/getting-started.md#with-no-project-yet) says. If it opens on the Flow board instead, record that as a dead end.
2. **Add the repo.** Under **Which repo should Claude work in?**, paste `https://github.com/<owner>/<repo>`. Foundry names the project from it in the **named** field. Press **Add** or `Enter`.
3. **Check it arrived.** Step 1 gets a tick with the project's face and repo, and the task box of **What should Claude work on?** opens with the project picked. A refusal shows as a red line that says why.

Passes when: an `https://github.com/` project is added from the first-run screen

Record: what Foundry named the project, and any refusal.

## C4 Manual session

Run this check once on each machine.

1. **Start a task on the Mac.** In the task box, type a short task that changes nothing, such as `List the files at the repo's root and change nothing.` With two machines in the fleet, the box has **on** ([The first-run screen](../../guide/getting-started.md#the-first-run-screen)): choose **this machine**. Leave **with** on the model from Settings → AI accounts. Press **Start**, or `Cmd+Enter`.
2. **Watch it start.** The line under the box says `Making … from the default branch…`, then `Starting opus on your task…`, as [After you press Start](../../guide/getting-started.md#after-you-press-start) says. The session's terminal opens.
3. **Watch its state.** The tab shows **Working** while Claude works, then **Ready** once the turn is done. The spec's check says Done; the guide's [Session states](../../guide/sessions.md#session-states) calls that state **Ready**. Foundry reads the state from Claude Code's hooks, so do not type into the terminal until it changes.
4. **Again on the VPS.** Click **New task** in the top bar ([Start any later task](../../guide/getting-started.md#start-any-later-task)), type the same kind of task, set **on** to `<linux>`, and press **Start**. Watch it go **Working**, then **Ready**, the same way.

Passes when: a session finishes a prompt and shows Done from its hooks

Record: seconds from **Start** to **Ready** on each machine, and any state the tab showed that the guide does not name.

## C5 Factory

1. **Store the factory's token on both machines**, as [Store a token on every machine](../../guide/settings.md#store-a-token-on-every-machine) says. In **Settings**, then **Machines**, under **Token on every machine**, type `<login>` as the **Login** and its token as the **Token**: the token of the `gh` login, or a classic token with the `repo` and `workflow` scopes. Both machines start ticked. Click **Add token on 2 machines**. Each machine reads `Token stored.`
2. **Name the default login on each machine**, as [GitHub tokens and the default login](../../install.md#github-tokens-and-the-default-login) says. On the Mac, and on the VPS as the service user:

   ```sh
   <home>/current/foundryd github default <login>
   ```

   Any machine can become the coordinator, so both name it.
3. **Install the `factory-build` skill on each machine**, as [The `factory-build` skill](../../install.md#the-factory-build-skill) says. On the Mac, and on the VPS as the service user:

   ```sh
   git clone https://github.com/rawphp/skills ~/rawphp-skills
   cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh
   ```

   A machine with no `factory-build` skill takes no factory run.
4. **Write the factory block**, as [Check a `.dw/config.yml` before it merges](../../install.md#check-a-dwconfigyml-before-it-merges) says. On the Mac, in a clone of the test repo, from its root:

   ```sh
   mkdir -p .dw
   <home>/current/foundryd factory init --login <login> --gate '<test command>' > .dw/config.yml
   <home>/current/foundryd factory check
   ```

   `factory check` exits 0. The file has no review key, so review is off, as J3 runs for now. Commit `.dw/config.yml` to the repo's default branch and push it yourself: Foundry never commits it.
5. **Turn the factory on**, as [Turn a project's factory on](../../install.md#turn-a-projects-factory-on) says. Click **Projects** in the task box, then the project's **Factory off** switch, which then reads **Factory on**. Leave the logins blank: the project takes the acting coordinator's default login from step 2.
6. **Give it an issue.** On GitHub, file an issue on the test repo that asks for one small change the test command can check, and label it `factory:ready`.

   The guide does not say who makes the `factory:` labels on a repo that has none. If the test repo has no `factory:ready` label, record that as a dead end, then make it with `gh label create factory:ready --repo <owner>/<repo>`.
7. **Watch the run.** On the Flow board the run's card moves through the columns and names the machine it runs on. On GitHub the issue's label moves to `factory:building`, a pull request opens from the factory's branch, and once the gate passes the label reads `factory:pr-open`. [The factory](../../guide/factory.md) says what each step means. Note the time the pull request opens.

Passes when: `foundryd factory init --login <login> --gate '<test command>'` output passes `factory check`; a `factory:ready` issue becomes a pull request with a green gate

Record: the issue and pull request numbers, the machine the run went to, the minutes from labelling to the pull request, and any **Factory idle**, **Run stuck** or **Run needs info** met on the way ([When a run needs you](../../guide/factory.md#when-a-run-needs-you)).

## C6 Schedule

1. **Make a schedule**, as [Repeat a task on a schedule](../../guide/getting-started.md#repeat-a-task-on-a-schedule) says. Click **New task** in the top bar. Write a short task that changes nothing, and pick the project. Beside the model button, set **Effort** to a value other than the default, such as `low`. Set **Repeat** to **Every day** and **Time** to three minutes from now. Press **Schedule**. The dialog says `Scheduled. Next run …`. A schedule runs on any machine with room.
2. **Check the row.** Open **Settings**, then **Schedules**. The schedule's row reads when it runs in its zone, its model, then its effort, and `Next run …` at the time you set ([Schedules](../../guide/settings.md#schedules)).
3. **Wait for it.** At the time, a workspace named from the task with the date and time after it, such as `list-the-files-261221-0930`, appears and its session starts. The row then reads `Last fired …`.
4. **Check the effort.** While the fired session runs, `ps ax -o args= | grep -e --effort` on the machine it started on shows its `claude` command with `--effort low`, the effort the schedule was saved with.
5. **Remove it.** On the row, click **Remove**, then **Remove schedule**.

The effort picker in New task is newer than the guide: [AI accounts](../../guide/settings.md#ai-accounts) still says a schedule has no effort. Record it as a dead end if the screen agrees with the guide and not with this step.

Passes when: a schedule fires on time and carries its effort (#1877)

Record: the time set, the time it fired, the machine it fired on, and the effort the fired session ran at.

## C7 Director

The Director is on in J3, as [The Director](../../guide/factory.md#the-director) sets it up. Its login is `<director>`, the dedicated second GitHub login from Before you start, and in the end its token is on every machine that can coordinate, which in this fleet is both (OP-Q3). The missing-token step comes first, while one machine still lacks the token. Foundry has no command that removes a stored GitHub token, so this order is the only way to see the card on a fresh fleet.

1. **Keep the Mac the coordinator.** In **Settings**, then **Machines**, **Coordinator order** lists `<mac>` first, marked **Coordinator**. If it does not, move it up with its ↑ ([Change the coordinator order](../../guide/settings.md#change-the-coordinator-order)).
2. **Store the Director's token on the VPS only.** Open `<linux>`'s page under **Machines**. Under **Kept on this machine**, type `<director>` as the **Login** and its token as the **Token**, then click **Add token** ([What a machine keeps](../../guide/settings.md#what-a-machine-keeps)). The page says `Token stored for <director>.` Store nothing for `<director>` on the Mac yet.
3. **Name the Director login.** Open **Settings**, then **Projects**. In the project's row, type `<director>` under **Director**, and click **Save 1 change** in the bar ([Projects](../../guide/settings.md#projects), [Save your changes](../../guide/settings.md#save-your-changes)). A login that is one of the project's GitHub logins, the coordinator's default login, or an instructor is refused beside the field.
4. **Turn the Director on.** Open **Settings**, then **Director**. Under **What it may answer**, set **Run needs info** to **Draft**, and click **Save 1 change** ([Director](../../guide/settings.md#director)). Leave **Pause Director** off.
5. **Make a run stop with questions.** File an issue on the test repo that leaves a choice open that its text does not settle, such as `Add a greeting to the README in the language the maintainers prefer.`, and label it `factory:ready`. The run stops, its issue moves to `factory:needs-info`, and its card in **Need you** reads **Run needs info** ([When a run needs you](../../guide/factory.md#when-a-run-needs-you)).
6. **Expect the missing-token card.** The acting coordinator, `<mac>`, holds no token for `<director>`. **Need you** shows the `director_token_missing` card, **Director's token is missing**, reading `Waiting: the Director's token is not set on <mac>`, with **Open Settings**, which opens Settings → Machines ([When something needs you](../../guide/board.md#when-something-needs-you)). The run is not marked stuck and no draft is made.

   The guide raises this card for a factory run whose ruling has waited 30 minutes or more for the token. J3 runs with review off, so it asks no ruling, and for a needs-info stop [director.md](../../specs/director.md#decisions) (D13) says the run's card says why no draft is made. Wait 30 minutes from the stop. If the named card does not show, record a dead end with what the run's card said instead, and go on.
7. **Store the token on every machine.** Click **Open Settings**, or open **Settings**, then **Machines**. Under **Token on every machine** ([Store a token on every machine](../../guide/settings.md#store-a-token-on-every-machine)), type `<director>` as the **Login** and its token as the **Token**. `<linux>` reads `already holds a token`, and `<mac>` is ticked. Click **Add token on 1 machine**. `<mac>` reads `Token stored.` The card goes, and a later pass carries on.
8. **Send the draft.** The run's card in **Need you** shows the Director's answer, headed `DIRECTOR · DRAFT ANSWER`, with `not sent` ([When something needs you](../../guide/board.md#when-something-needs-you)). Read it, then click **Send answer**. The line under the buttons reads "Answer sent. The Director comments on the issue and sets factory:ready."
9. **Check the answer's login.** `gh issue view <n> --repo <owner>/<repo> --comments` shows the answer posted by `<director>`, and the issue's label is `factory:ready` again. The issue's card in **Up next** reads `Director answered` until the next run claims it.

Passes when: when on: a question gets an answer under the Director login, a dedicated second GitHub login whose token is on every machine that can coordinate (OP-Q3); a missing token shows the `director_token_missing` card ([one-director.md](../../specs/one-director.md), M6; built in #1916)

Record: the card the missing token showed and how long after the stop, the minutes from the token stored on every machine to the draft, and the login the answer posted under.

## C8 Pause

1. **Pause the VPS**, as [Pause a machine](../../guide/settings.md#pause-a-machine) says. Open **Settings**, then `<linux>` under **Machines**. At the top of its page, turn on **Pause this machine**. It saves at once and reads an amber **Paused**.
2. **Check the other machine takes the work.** File a small issue on the test repo and label it `factory:ready`. The run is claimed and goes to `<mac>`. Nothing waits on `<linux>`, and nothing fails.
3. **Pause the Mac too.** Turn on **Pause this machine** on `<mac>`'s page. Both machines read **Paused**.
4. **Check it waits.** File a second small issue and label it `factory:ready`. In the project's **Up next** ([What each project shows](../../guide/factory.md#what-each-project-shows)), the issue reads `every machine that can take it is paused:` and why. On GitHub it keeps `factory:ready`. Nothing goes stuck and no attention item calls it a failure.
5. **Resume.** Turn both switches off. Each reads **Taking work**. The waiting issue is claimed and moves to `factory:building`.

Passes when: on one machine, a pause makes work wait with "every machine that can take it is paused", not fail (#1875)

Record: the machine the first issue went to, the reason Up next showed, word for word, and the minutes from resuming to the claim.

## C9 No dead end

1. **Go back over C1 to C8.** List every refusal, hold or alert the walk met: a command that exited non-zero, a join that did not finish, a red line under a field, an attention item such as **Claude Code logged out** or **Director's token is missing**, a card in **Need you**, and each waiting reason.
2. **Check each one.** For each, note whether it named the next step, and whether that step got past it.
3. **Write each that did not** as a dead end in the Record block below.

Passes when: every refusal, hold or alert names the next step

## Record

- Date:
- Release:
- OS: the macOS version and the Mac's chip, and the Linux distribution, its version and the VPS's provider
- Minutes from the first install command to the first pull request:
- Dead ends, one line each: where, what it said, what got past it.
