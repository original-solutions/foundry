# J2: a Claude Console account on one Linux VPS, from the CLI

Status: outline, drafted with [onboarding-personas.md](../../specs/onboarding-personas.md) (version 3) on 2026-12-21. Written from [Installing foundryd](../../install.md) and the [user guide](../../guide/README.md) on `main`, and not yet walked with a real credential. The first walk fills in each Record line and the Record block at the end, and corrects any step that did not go as written.

Journey J2: persona PB (an Anthropic Console account), one Linux VPS, gateway off, local builds, review off, Director off, the CLI. Walk it with the `onboarding-friction-loop` skill, before each release that touches install, sign-in, projects or the factory. [The onboarding runbooks](README.md) lists the other journeys and says which steps a CLI journey still does in the web.

## Before you start

1. **A fresh VPS.** A new x86_64 Linux VPS with systemd, made for this walk. Do not reuse one an earlier walk used.
2. **A service user.** Make a user that is not root, with `sudo`, and do every step below as that user. `whoami` prints that user, never `root`. Clean means nothing of Foundry or Claude Code is in its home: no `~/.local/share/foundry`, no `~/.claude` and no `~/rawphp-skills`, and no `/etc/systemd/system/foundryd.service` on the VPS.
3. **The one credential.** PB's credential is an Anthropic Console account. It is signed in during C2, through Claude Code's own `claude auth login`, and nowhere before. No other credential that reaches a model may be present: no Claude subscription login, no `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL` or `ANTHROPIC_AUTH_TOKEN` in the shell, no `FOUNDRY_GATEWAY_URL` and no gateway key. This walk uses no API key account, so do not make a key for it. `env | grep -i -e anthropic -e foundry_gateway` prints nothing.
4. **What installing needs besides it.** As [What you need](../../install.md#what-you-need) says: Tailscale signed in on the VPS, `gh` logged in to a GitHub account as the service user, and Claude Code on the `PATH` of the service user. For C5 it also needs `bwrap`, `socat` and unprivileged user namespaces: without them the VPS takes no factory run. Both check commands under [Factory runs on Linux](../../install.md#factory-runs-on-linux) exit 0. The GitHub login is not an AI credential. It is also the login the factory acts as in C5, so it needs write access to the test repo.
5. **A browser on the same tailnet.** Your own machine, signed in to the same Tailscale network, with a browser. The VPS has no desktop, so the web steps open the UI from there.
6. **A test repo.** A repo at `https://github.com/<owner>/<repo>` that the GitHub login can push to, with a test command that passes on its default branch. The factory gate runs that command in C5.
7. **Names used below.** `<home>` is the data directory, `~/.local/share/foundry` unless `FOUNDRY_HOME` is set. `<login>` is the GitHub login. `<tag>` is the release being walked. `<tailscale address>` is the VPS's Tailscale address, as `tailscale ip -4` prints it.
8. **A clock.** Note the time as you run the first command of C1. The Record block asks for the minutes from then to the first pull request.

Record: date, the release tag, the distribution and its version, Claude Code's version (`claude --version`).

## C1 Install

1. **Get the binary**, as [Get the binary](../../install.md#get-the-binary) says:

   ```sh
   gh release download <tag> --repo original-solutions/foundry --pattern 'foundryd-x86_64-linux.tar.gz'
   tar -xzf foundryd-x86_64-linux.tar.gz
   ```

   The archive holds `foundryd` and `foundry-holder`. Keep them in the same folder.
2. **No gateway.** Leave `FOUNDRY_GATEWAY_URL` unset, as [Before you install](../../install.md#before-you-install) says for a machine with no gateway. The sign-in comes in C2.
3. **Install as the service user**, as [Linux](../../install.md#linux) says. Never as root: Claude Code refuses its permission mode as root, and `install` refuses to run as root.

   ```sh
   ./foundryd install
   ```

   It places the binaries under `<home>/versions/<version>/`, points `<home>/current` at that folder, writes the unit to `<home>/foundryd.service`, and prints the lines that install it. Run them:

   ```sh
   sudo install -m 644 <home>/foundryd.service /etc/systemd/system/foundryd.service
   sudo systemctl daemon-reload
   sudo systemctl enable foundryd
   sudo systemctl restart foundryd
   ```

   The unit runs as the service user. The log is `journalctl -u foundryd`.
4. **Check the daemon runs.** `<home>/current/foundryd status` prints the VPS on one line with its state `online`. A daemon that does not answer says so and exits 1: read the log.

Passes when: the documented commands, run as written on a clean account, leave a running daemon

Record: minutes for C1, and each command that did not run as written.

## C2 Sign-in

1. **Sign in on the VPS**, as [Before you install](../../install.md#before-you-install) says, as the service user:

   ```sh
   claude auth login
   ```

   Choose Claude Code's Console login, and finish it in a browser, in Anthropic's own flow, with the Console account. A login made this way is listed in Settings › AI accounts as the VPS's default login.
2. **Open the UI from your own machine.** `<home>/current/foundryd dashboard` on the VPS exits 1, as [Open the UI](../../install.md#open-the-ui) says for a Linux server with no desktop. Open `http://<tailscale address>:7433/` in your own browser instead.
3. **Check the row.** Open **Settings**, then **AI accounts**. Under **Claude**, the Console account's row shows no plan, and its sign-in line reads `Ready` ([AI accounts](../../guide/settings.md#ai-accounts)). The guide says a Console login has not yet been checked against a real one: a row that reads anything else, or no row, says the next step on screen. Note whether a **Claude Code logged out** item is listed for the VPS, and whether it names the next step ([When something needs you](../../guide/board.md#when-something-needs-you)).

Passes when: the AI account shows Ready, or the screen says the one next step

Record: what the row read, and whether **Claude Code logged out** showed.

## C3 Project

The first-run screen is web only, so this check runs in your own browser at `http://<tailscale address>:7433/`.

1. **Go to the first-run screen.** A fleet with no workspaces opens on the first-run screen ([Getting started](../../guide/getting-started.md#open-the-ui)), and with no projects it shows **Four steps to Claude at work**, as [The first-run screen](../../guide/getting-started.md#the-first-run-screen) says. **Sign in to Claude** has a tick, from C2. If it opens on the Flow board instead, record that as a dead end.
2. **Add the repo.** Under **Sign in to GitHub**, press **Use a repo address instead**. Under **Pick a repo**, paste `https://github.com/<owner>/<repo>`. Foundry names the project from it in the **named** field. Press **Add** or `Enter`.
3. **Check it arrived.** **Pick a repo** gets a tick with the project's face and repo, and **Start your first task** opens with the project picked and its box empty. A refusal shows as a red line that says why.

Passes when: a repo picked from the list on the first-run screen, or given there by its address, is added as an `https://github.com/` project, and the task step opens on it

Record: what Foundry named the project, and any refusal.

## C4 Manual session

1. **Start a task.** In the task box, type a short task that changes nothing, such as `List the files at the repo's root and change nothing.` Leave **with** on the model from Settings → AI accounts. Press **Start**, or `Ctrl+Enter` (`Cmd+Enter` on a Mac).
2. **Watch it start.** The line under the box says `Making … from the default branch…`, then `Starting opus on your task…`, as [After you press Start](../../guide/getting-started.md#after-you-press-start) says. The session's terminal opens. It runs on the VPS, as the service user.
3. **Watch its state.** The tab shows **Working** while Claude works, then **Ready** once the turn is done. The spec's check says Done; the guide's [Session states](../../guide/sessions.md#session-states) calls that state **Ready**. Foundry reads the state from Claude Code's hooks, so do not type into the terminal until it changes.

Passes when: a task started from the first-run screen's task step shows Working, then finishes its prompt and shows Done from its hooks

Record: seconds from **Start** to **Ready**, and any state the tab showed that the guide does not name.

## C5 Factory

Every step here runs on the VPS, as the service user, except filing the issue.

1. **Store the GitHub token**, as [GitHub tokens and the default login](../../install.md#github-tokens-and-the-default-login) says. The command reads one line from stdin and never prints it. Paste the token of the `gh` login, or a classic token with the `repo` and `workflow` scopes, and press Enter:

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

4. **Write the factory block**, as [Check a `.dw/config.yml` before it merges](../../install.md#check-a-dwconfigyml-before-it-merges) says. In a clone of the test repo, from its root:

   ```sh
   mkdir -p .dw
   <home>/current/foundryd factory init --login <login> --gate '<test command>' > .dw/config.yml
   <home>/current/foundryd factory check
   ```

   `factory check` exits 0. The file has no review key, so review is off, as J2 needs. Commit `.dw/config.yml` to the repo's default branch and push it yourself: Foundry never commits it.
5. **Turn the factory on through the daemon's API**, as [Turn a project's factory on](../../install.md#turn-a-projects-factory-on) says. Find the project's id in `projects`:

   ```sh
   curl -s http://127.0.0.1:7433/api/factory
   ```

   Turn it on with no login named, so the project takes the default login from step 2:

   ```sh
   curl -s -X POST http://127.0.0.1:7433/api/projects/<project id>/factory \
     -H 'Content-Type: application/json' -d '{"on": true, "paused": false}'
   ```

   The answer is `{"factory": {...}}` with the login it took. A `422` says why it refused.
6. **Check it took.** After the factory's next pass, `<home>/current/foundryd status` has the project's line, `<project>  factory: login <login>` ([Which GitHub credential a project uses](../../guide/factory.md#which-github-credential-a-project-uses)).
7. **Give it an issue.** File an issue on the test repo that asks for one small change the test command can check, and label it `factory:ready`. From the VPS:

   ```sh
   gh issue create --repo <owner>/<repo> --title '<title>' --body '<body>' --label factory:ready
   ```

   The factory makes the `factory:` labels a repo lacks, as [An issue's labels](../../guide/factory.md#an-issues-labels) says, once it is on and its config loads. If `gh` says the test repo has no `factory:ready` label, wait two minutes and run the command again. If it still says so, record that as a dead end, then make it with `gh label create factory:ready --repo <owner>/<repo>` and run the command again.

8. **Watch the run.** `gh issue view <n> --repo <owner>/<repo> --json labels` shows the label move to `factory:building`, and `gh pr list --repo <owner>/<repo>` shows the pull request once it opens. Once the gate passes the label reads `factory:pr-open`. [The factory](../../guide/factory.md) says what each step means. Note the time the pull request opens.

Passes when: `foundryd factory init --login <login> --gate '<test command>'` output passes `factory check`; a `factory:ready` issue becomes a pull request with a green gate

Record: the issue and pull request numbers, the minutes from labelling to the pull request, and any **Factory idle**, **Run stuck** or **Run needs info** met on the way ([When a run needs you](../../guide/factory.md#when-a-run-needs-you)).

## C6 Schedule

A schedule is saved from the web's New task, so this check runs in your own browser at `http://<tailscale address>:7433/`, and its effort is read on the VPS.

1. **Make a schedule**, as [Repeat a task on a schedule](../../guide/getting-started.md#repeat-a-task-on-a-schedule) says. Click **New task** in the top bar. Write a short task that changes nothing, and pick the project. Beside the model button, set **Effort** to a value other than the default, such as `low`. Set **Repeat** to **Every day** and **Time** to three minutes from now. Press **Schedule**. The dialog says `Scheduled. Next run …`.
2. **Check the row.** Open **Settings**, then **Schedules**. The schedule's row reads the time you set, `next …` with that time, its model, then its effort. It names its zone only when that is not the browser's ([Schedules](../../guide/settings.md#schedules)).
3. **Wait for it.** At the time, a workspace named from the task with the date and time after it, such as `list-the-files-261221-0930`, appears and its session starts. The row then reads `fired today …`.
4. **Check the effort.** While the fired session runs, `ps ax -o args= | grep -e --effort` on the VPS shows its `claude` command with `--effort low`, the effort the schedule was saved with.
5. **Remove it.** Open the row's **⋯** menu and choose **Remove**, then click **Remove schedule**.

Passes when: a schedule fires on time and carries its effort (#1877)

Record: the time set, the time it fired, and the effort the fired session ran at.

## C7 Director

Does not apply: the Director is off in J2. Leave **Run needs info** on **Off** in Settings → Director, and name no Director login in Settings → Projects.

Passes when: when on: a question gets an answer through the project's own GitHub connection, its App or its login, with no second login (OP-Q3). A ruling on a disputed review finding posts the same way unless the project names a Director login; while a named login's token is missing, a ruling that waits for it shows the `director_token_missing` card ([one-director.md](../../specs/one-director.md), M6; built in #1916)

Record: not applicable.

## C8 Pause

A machine's pause is a switch on its Settings page, so it is set in your own browser at `http://<tailscale address>:7433/`. The issue is filed and watched from the VPS.

1. **Pause the VPS**, as [Pause a machine](../../guide/settings.md#pause-a-machine) says. Open **Settings**, then **Machines**, then click the VPS's row. At the top of its page, turn off **Take new work**. It saves at once and reads an amber **Paused**.
2. **Give the factory work.** File a second small issue on the test repo with the label `factory:ready`, with `gh issue create` as in C5.
3. **Check it waits.** In the project's **Up next** ([What each project shows](../../guide/factory.md#what-each-project-shows)), the issue reads `every machine that can take it is paused:` and why. `gh issue view <n> --repo <owner>/<repo> --json labels` still shows `factory:ready`. Nothing goes stuck and no attention item calls it a failure.
4. **Resume.** Turn the switch on. It reads **Taking work**. The issue is claimed and its label moves to `factory:building`.

Passes when: on one machine, a pause makes work wait with "every machine that can take it is paused", not fail (#1875)

Record: the reason Up next showed, word for word, and the minutes from resuming to the claim.

## C9 No dead end

1. **Go back over C1 to C8.** List every refusal, hold or alert the walk met: a command that exited non-zero, a `422` from the API, a red line under a field, an attention item such as **Claude Code logged out**, a card in **Need you**, and each waiting reason.
2. **Check each one.** For each, note whether it named the next step, and whether that step got past it.
3. **Write each that did not** as a dead end in the Record block below.

Passes when: every refusal, hold or alert names the next step

## Record

- Date:
- Release:
- OS: the distribution, its version and the VPS's provider
- Minutes from the first install command to the first pull request:
- Dead ends, one line each: where, what it said, what got past it.
