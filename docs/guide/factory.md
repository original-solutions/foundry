# The factory

The factory builds GitHub issues for you. For each project that has its factory on, Foundry claims the issues labelled `factory:ready`, builds each one in a workspace on a machine of the fleet, and opens a pull request. The Factory view shows what it is doing. You turn a project's factory on, and change the settings for the whole fleet, in [Settings](settings.md).

Open it from **Factory** in the top bar, which shows how many runs are held up. On a phone the bottom bar has a **Factory** tab, and on any screen the jump palette goes there: open it and pick **Factory**. **Board** and **Machines** take you back: they are in the top bar, and on a phone in the bottom bar.

![The Factory view: the line's five stations with the run and gate slots under them, the Slots list, the settings line ending in a Factory settings link, and three projects, each with a Factory settings link: storefront and billing-api off, and docs-site on, with one issue ready, one building on build-box, one in review and one finished](images/factory-overview.png)

Before a project can use the factory, a machine needs a GitHub token and the build skill. A machine with no gateway runs its factory sessions on Claude Code's own login, so that login must be there too. You set those up as [Set up the factory](../install.md#set-up-the-factory) describes. A token can also be added from the machine's page in Settings, as [What a machine keeps](settings.md#what-a-machine-keeps) describes.

## The line

The view opens on the line: five stations an issue moves along, **Ready**, **Building**, **In review**, **Held up** and **Finished**, with how many issues stand at each across every project whose factory is on. A station with nothing at it is grey, and Building's dot pulses while a run builds. Under it, `Run slots 2 of 3 · Gate slots 1 of 2` says how many of the fleet's run and gate slots are taken, out of **Runs at once** and **Gates at once** (see [Settings for the whole fleet](#settings-for-the-whole-fleet)). The run count turns amber once every run slot is taken. Then `across 2 of 3 projects` says how many projects the line counts, and an amber `Claims are paused for every project` shows while the fleet's claims are paused.

With no project on, the line stands empty under `Nothing is on the line yet.`, and says what the factory does and what a project needs before you turn it on.

## Slots

Under the line, the **Slots** section lists every run that holds a run slot or a gate slot, from every project. Each row shows the project, the issue and its title, the step, the machine, the minutes used, the state of the run's newest session, and which slot it holds. With nothing held it reads `No slots held`. A run that is stuck or needs info, or whose record the factory cannot read, can hold a slot without a row, so the counts can read lower than the factory's own while one exists.

A row is marked **dead** when the run holds a run slot and its newest session has failed or finished, or, once the page has the whole fleet's state, no machine has a record of that session. A row is never dead while the factory is starting a newer session for the run (it then reads `relaunching`), when it holds only a gate slot, or, for a missing record, when the run builds on Vims. A session that has just finished shows dead until the factory's next pass moves the run on, so look before you stop it.

Each `building` row has the same **Stop** as [Stop a run](#stop-a-run) describes. When any `building` row is dead, **Stop 2 dead runs** asks `Stop 2 dead runs? Each goes stuck on its holder's next pass.` once. Click **Stop the dead runs** and it sends a stop for each dead `building` row in turn and lists each run's answer, such as `docs-site #12: stop requested: …; the issue goes to factory:stuck on the next pass`, or the reason it was refused. Rows not in `building` have no Stop, since the factory refuses to stop them.

## An issue's labels

An issue's place on the line is its `factory:` label on GitHub, and it holds one at a time. The factory moves most of them. A person moves an issue into `factory:ready`: a new issue, or one at `proposed`, `needs-info` or `stuck`. When the run's pull request is merged or closed, or a person closes the issue, the run ends and the factory leaves the label as it is, so a pull request merged after it passed the gate leaves `factory:pr-open`.

![The factory labels: proposed, ready, triage, building and pr-open along the main line, with needs-info and stuck below it, and a person moving issues back to ready](images/factory-labels.png)

## Turn a project's factory on

You turn a project's factory on in **Settings → Projects**. On the Factory view, a project's **Factory settings** link opens it there. The **Projects** dialog has the same controls, as a shortcut from the task box: click the board's task line, or open the New task dialog, then click **Projects**.

![Settings → Projects with docs-site's factory on with the logins docs-bot and ops-bot, each held on studio, and billing-api turned on with the login shop-bot, waiting in the bar as 2 changes](images/settings-projects.png)

Each project has these settings:

- **Factory**. A switch that reads **Off** or **On** in Settings → Projects, and **Factory off** or **Factory on** in the task box's **Projects** dialog.
- **GitHub logins**. The GitHub accounts the factory acts as for this project, in order, separated by commas or spaces, such as `docs-bot, ops-bot`. The factory claims issues as the first of them the coordinator holds a token for, and a run's session pushes and comments with that login's token, so the machine that runs it needs a token for it. The others stand in when the coordinator holds no token for the earlier ones. Where the coordinator holds the GitHub App of the repo's owner and the App is installed on the repo, the factory's own GitHub calls go through the App instead of a login. Leave the field blank and the factory takes the coordinator's default login when you turn it on. While the factory is on, a line under the field says, for each login, which machines hold a token for it.
- **Pause claims**. Stops the project from claiming new issues. A project that is on keeps its logins when you pause or resume it.
- **Priority**, in Settings → Projects only. **High**, **Normal** or **Low**: the project's share of the fleet beside the others', as [Projects](settings.md#projects) describes.

In **Settings → Projects**, a change waits in the bar at the foot until you save it, as [Save your changes](settings.md#save-your-changes) describes. In the dialog, the switch and the pause are sent at once. Logins typed there need **Save logins**, which shows once you type, and the switch always sends the saved logins, never ones you typed but did not save.

The project's repo must be a `https://github.com/<owner>/<repo>` URL. If it is not, Foundry refuses to turn the factory on and says why beside the field you changed, and in the bar. Other hosts and SSH URLs (`git@github.com:…`) do not work with the factory. Turning it on with no login saved, when the coordinator has no default login, is refused as well. Name a login, or make one the default on the coordinator's page in Settings, or with `foundryd github default <login>`. A login must be letters, digits and `-`, at most 39 characters.

![Settings → Projects refusing to turn storefront's factory on because its repo is not a GitHub https URL, with the reason beside the switch and in the bar](images/factory-refusal.png)

The repo also needs a `.dw/config.yml` on its default branch. [Turn a project's factory on](../install.md#turn-a-projects-factory-on) lists what it must hold. If the file does not load, the project stays idle, and its section on the Factory view says so with the reason (see [What each project shows](#what-each-project-shows)).

With `review_gate: true` in that file, a gate that passes does not mark the pull request ready yet. The factory first runs one review-gate round on the gated commit, in the gate's own workspace, on the machine that ran the gate. A round that saves 5/5 marks the pull request ready, and the results comment links review-gate's comment. A round with open findings goes back to the build session, as a failed gate does. After `limits.review_rounds` rounds (10 by default) with findings still open, the run is stuck. A round whose open finding ids are exactly the ids of the last round sent back to the build session, in any order, also sticks the run as no progress. A round with other, fewer or added ids goes back to the build session.

## Which GitHub credential a project uses

The factory calls GitHub with one credential for each project, and picks it again on each pass, in this order:

1. The GitHub App held for the repo's owner, when the App is installed on the repo.
2. Otherwise the first login in the project's list that the coordinator holds a token for.

Store an App's key as [Set up the factory](../install.md#a-github-app-key) describes. When the App's GitHub limit is spent, the factory does not fall back to a login: its passes wait on the App's pause, as [When GitHub's limit is spent](#when-githubs-limit-is-spent) describes.

Pull requests and comments made with the App show on GitHub as the App's bot, `<slug>[bot]`, such as `original-solutions-foundry[bot]`, not as a person. Where a project uses the App, the factory makes its own comments, label moves and ready-for-review marks with it. A label the App's bot applies counts as the factory's own. Sessions do not use the App and still use the acting login's token: a run's session opens the run's pull request, pushes and comments with it, so that pull request and the session's comments show as the login.

To see which credential a project uses, read the **GitHub credential** line in the Factory view or the project's line in `foundryd status`.

## Settings for the whole fleet

Under the Slots section, one line shows them all, such as `opus · high effort · 2 runs at once · 3 gates at once · looks every 30s · feedback every 300s`, followed by a **Factory settings** link. The link opens **Settings → Factory**, where you change them. They apply to every project.

- **Pause claims**. Stops every project from claiming new issues. Runs already going carry on.
- **When the model pool is spent**. What the factory does while the model pool behind the gateway is spent. **Claim as usual**, the default, claims as it always has. **Hold back issues without priority:high** leaves a ready issue that is not labelled `priority:high` in Ready while the gateway of the machine holding the project's lease reads every account cooling down, or none enabled, and claims it once that reading clears. An issue labelled `priority:high` is still claimed. A gateway that cannot be read, or whose last reading is more than 30 seconds old, never holds a claim back, and neither does a machine with no gateway. Gates, feedback rounds and runs already going are never held back. The pool line in each project's section shows the pool's state under either setting, so you can watch it before you turn this on.
- **Model** and **Effort**. What each build session starts with. Each is one word.
- **Runs at once**. How many issues the factory works on at once, from its claim until its pull request.
- **Gates at once**. How many gates, the checks that test a build, run at once.
- **Poll interval**. How often the factory looks for new issues, from 10 to 60 seconds.
- **Feedback interval**. How often the factory looks for new comments on a pull request that is open.

An edit is not sent at once: it waits in the bar at the foot of the page until you save it, as [Save your changes](settings.md#save-your-changes) describes. Save sends the edits, and the daemon checks them: a refused value comes back beside the field it names, so a poll of 5 comes back with `the poll interval is a whole number of seconds from 10 to 60`.

![Settings → Factory with two edits in the bar at the foot, and a poll interval of 5 refused beside its field](images/factory-settings.png)

## What each project shows

Each project has a section under the settings, with its name, a **Factory settings** link to it in Settings → Projects, and, when its factory is on, its own line beside the name (`2 Ready › 1 Building › 0 In review › 1 Held up › 2 Finished`) and **Claims paused** while its own claims are paused. A project whose factory is off reads `Factory off`. With it on, the next lines say what the factory is doing for that project:

- `Holds the lease at generation 3, on studio`: one machine runs the factory for each project, and this says which. The generation goes up each time that role changes hands.
- `Idle: …`: the factory is not working, and says why, for example that GitHub failed several passes in a row.
- `Idle here: studio holds the lease at generation 3`: the machine you are on is not the one running it.
- `Idle: this coordinator holds no token for site-bot`: the machine that should run it has no token for the project's login. Add the token as [Set up the factory](../install.md#github-tokens-and-the-default-login) describes, or on the machine's page in Settings, as [What a machine keeps](settings.md#what-a-machine-keeps) describes.
- `GitHub credential: app original-solutions-foundry` or `GitHub credential: login docs-bot`: the credential the project's newest pass called GitHub with, as [Which GitHub credential a project uses](#which-github-credential-a-project-uses) describes. It reads `none` before the first pass, when the coordinator holds no usable credential, and when the machine holding the lease runs an older Foundry that does not report it. `foundryd status` prints the same on a line for each project whose factory is on, such as `docs-site  factory: app original-solutions-foundry`.
- A line in amber, such as `The factory of docs-site has had no word for 10 minutes from studio, which holds its lease at generation 3`, then what to do: a **Factory idle** alert stands for the project. It shows the reason the factory is idle, or that the machine holding the lease has gone quiet, and the command to run when there is one.
- `No status yet`: the factory has not reported yet.
- `This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.`: the repo's `.dw/config.yml` names an owner machine. Foundry does not use it.
- `Model pool: spent · capacity expected around 14:00 · issues without priority:high wait`: the state of the model pool behind the gateway, as the machine holding the lease last read it, above the Ready queue. It reads `free`, `spent` with the time capacity is expected back in your browser's time (or `capacity time unknown`), `no enabled accounts`, or `unknown` with why, such as `unknown (the gateway does not answer)`. What follows says what **When the model pool is spent** does about it: `issues without priority:high wait` while the pool is spent or has no enabled accounts, and `claims as usual` while its state is unknown. With the setting at **Claim as usual**, it reads `not held back (Settings → Factory)` in every state. The line is a status, not an alert: a gateway that cannot be read already raises **Gateway unhealthy**. It does not show when the machine holding the lease has no gateway, or runs an older Foundry that does not report it.

![The Factory view with docs-site's factory on but idle: no token for its login docs-bot on studio, the amber line saying what to run, and GitHub credential: none](images/factory-idle.png)

Under those lines, when there is something to show, come the line's five stations side by side, each saying `Nothing building` and so on when it is empty. On a narrow screen they stack.

- **Ready**: issues waiting to be claimed, each with the reason it has not started, such as `no run slot is free`, `claims are paused for this project` or `claims are paused for the fleet`, `blocked by #2`, `no machine can take it now:` and why, or `waiting behind` and the projects the machines are kept for. When the factory's last read of the issues is more than two minutes old, nothing is claimed, and each issue says so until the next read. An issue labelled `postponed` stays here, with `labelled postponed, so it is not claimed`. An issue the model pool holds back stays here too, with `the model pool is spent; capacity expected around 14:00 (defer_bulk holds issues without priority:high)` or `the gateway has no enabled accounts (defer_bulk holds issues without priority:high)`, unless it is blocked, when it says what blocks it. The time in that reason is the coordinator's local time, while the pool line above gives it in your browser's, so the two can differ when the machines are in different time zones. Under them, **Feedback waiting**: pull requests with new feedback whose round has not started yet, each with the reason it waits.
- **Building**: each live run that is not in review, with its issue, the step it is on, the machine, the attempt, the gate retries used, the minutes so far, and a link to its workspace. Click the workspace to open its terminal. A run whose workspace has not reached this page yet says `workspace not here yet`.
- **In review**: each live run at step `pr-open`, whose pull request is open and waits on review. It holds no run or gate slot. It shows the same details as a run under Building.
- **Held up**: runs that are **stuck** or **needs info**, with the reason. A stuck run keeps its workspace until the issue leaves stuck, and any uncommitted work in it is lost then.
- **Finished**: the last 20 finished runs, with the outcome and a **PR** link when there is one.

Issue numbers link to the issue on GitHub.

## Runs on Vims

A project can build on Vims instead of on a machine of the fleet. Turn it on from the project's **Vims** block in [Settings → Projects](settings.md#projects), which shows for every repo on GitHub. A project's factory runs build on Vims once it has a template and Vims is turned on for it; a task you start by hand needs only the template. The fleet's **Factory** switch must be off. Foundry refuses to turn both on, and refuses to turn Vims off, or give the project other templates, while its runs on Vims have not ended or a workspace is left there. If both switches read on, the project is idle until you turn one off. The integration's own settings are in [Settings → Integrations](settings.md#integrations).

A project on Vims counts as on in the Factory view, and its runs show in the Slots section and the stations like any other. A Vims run names `Vims` where a fleet run names its machine. Its workspace is the Vims workspace's name with `vims shell <name>`, the command that opens it, and the run says `waits on …` with what it waits for, such as the quota, and `Vims cannot be reached` when it cannot read the workspace. A run on Vims is never marked dead for a missing session record.

## How the factory reads GitHub

A pass does not ask GitHub for each label's issues. It reads a snapshot of the project's open `factory:*` issues, taken by one search. The first pass after the snapshot is a minute old takes it again, and so does the first pass after the factory changes a label. So at the default poll interval of 30 seconds, every other pass takes it again, and a newly ready issue shows within about a minute. At a poll interval that does not divide a minute, such as 45 seconds, it can take up to two. Only the machine that runs the project's factory keeps it, and it starts again with none after a restart or a change of hands.

An issue is read again only when it changes, or when its timer is due. A change is anything that moves the issue's last update on GitHub: a label, an edit, a comment. The timers cover what that misses: a blocked issue's blockers are read again every five minutes, since a blocker can close without changing the issue it blocks, a building run's approval and comments every 30 minutes, and an open pull request every five minutes. A claim always reads its issue fresh, so the snapshot never starts a run on its own.

Once an hour the log says what each login spent, in one line such as `factory: GitHub use by docs-bot in the last hour: graphql 244 calls, 360 points; rest 1310 calls; remaining 4576 of 5000, resets 2026-11-28T22:00:00Z; most: api repos/acme/docs-site/issues/N/dependencies/blocked_by 610, api repos/acme/docs-site/issues/N 420, api graphql 232, api repos/acme/docs-site/issues/N/comments 40, pr view 12`. It counts calls by login, by GraphQL or REST, and by command. Its points are the ones the snapshot's search reports, the one query that asks GitHub for them. Every other GraphQL call, a `gh issue` or `gh pr` call or another query, is counted as a call and adds no points, so GitHub charges about the points plus those calls. In the line above, 180 of the 244 GraphQL calls are searches, so the hour cost about 360 plus 64 points. It holds no token and no issue text.

## When GitHub's limit is spent

When GitHub says a login's limit is spent, the factory stops calling GitHub on that limit for that login. GitHub has two limits, one for GraphQL and one for REST, and each pauses on its own. A pause starts when GitHub answers a call with a rate-limit error, or when a GraphQL answer says no points are left. A GraphQL pause lasts until the time GitHub resets the limit, when the factory knows it, and five minutes otherwise. A REST pause always lasts five minutes, since the factory never knows when REST resets. So does a pause on GitHub's secondary limit or an HTTP 429, since the reset time the factory knows is the hourly limit's, not theirs. Then one call checks, and the pause starts again if the limit is still spent. While a GraphQL pause holds, including one on the secondary limit or an HTTP 429, the factory also reads GitHub's rate limit (`gh api rate_limit`) at most every 2 minutes. Points left end the pause at once, with the "has reset" line below, and no points left move its end to the reset GitHub reports. That read can report GraphQL points that GraphQL itself does not have. Then the next call is refused and a new pause starts, so the two lines below repeat every 2 minutes until GitHub resets the limit. The log gets one line when it starts, `factory: GitHub's GraphQL limit for docs-bot is spent until 2026-11-28T21:33:00.000Z; no GraphQL calls until then`, and one when it ends, after the first call that works or a read that finds points left, `factory: GitHub's GraphQL limit for docs-bot has reset`. Other logins carry on. The project's passes fail while it lasts, and once three have failed in a row it shows `Idle: … GitHub's GraphQL limit for docs-bot is spent until 2026-11-28T21:33:00.000Z`.

## Stop a run

On a live run, click **Stop**. The row asks `Stop run #12? It goes stuck on the holder's next pass.` Click **Stop the run** to confirm, or **Cancel**. The factory marks the run stuck on its next pass, so it does not stop that second. Once Foundry takes the stop, a **Stop pending** tag replaces the button, with the answer beside it. If Foundry refuses, the reason shows instead, for example when the run is not building any more.

## A run on the board

A workspace the factory builds in has its card and its list line headed by its project, with a violet **#N**, a link to its issue, then **PR #N** once its pull request is open (see [Reading a card](board.md#reading-a-card)), and the machine it runs on. The **Sessions** list shows **#N** as plain text. Hover the mark to see where the run stands, such as "Factory run, Building: open its issue". While the run is live, its card sits in the lane of its step, **Triage**, **Building**, **Gate** or **Waiting for merge**, since the factory tends its sessions; a run whose build was archived once its pull request was ready keeps a card of its own under **Waiting for merge**. A held-up (stuck or needs-info) run's card is on **Needs you** only while one of its terminals waits, is stuck or failed; otherwise it leaves the Lanes lens (Shipping still shows it) and the run is on the Factory view, whose Held up row links to its workspace and, when the workspace is on this fleet, has a **Changes** button. Its ended terminals then read **Stuck ·** or **Needs info ·** and the reason, not **Ended**. [Reading a card](board.md#reading-a-card), [Group the board](board.md#group-the-board) and [Session states](sessions.md#session-states) have the detail.

## When a run needs you

A run that is held up, and a factory that cannot work, show on the Factory view; a run whose gate could not run, and an issue under another claim, show in the board's **Fleet alerts** group (see [When something needs you](board.md#when-something-needs-you)). A held-up run's row on the Factory view shows its issue, whether it is stuck or needs info, and the reason. It links to the run's workspace, or says "workspace not here" when no machine on this fleet holds it, and it has a **Changes** button that opens that workspace's changes when the workspace is here. The row has no button that retries the run and does not say what to do; the points below do. If one of the run's terminals waits for you, is stuck or failed, its card is also under **Needs you** on the board. A Gate could not run item in **Fleet alerts** has an **Issue** link; a Foreign claim item has no link.

- **Run stuck** (Factory view, under Held up). What to do depends on why it stopped. If it passed its time limit, check how far its branch got, then move the issue to `factory:ready` without editing the issue text. The next attempt carries on from that branch. If its build session's model request failed, read the API error in the factory's last comment on the issue. Once its cause has cleared, move the issue to `factory:ready` without editing the issue text. The next attempt continues from the run's branch. If its session stopped to wait for a person, read the factory's last comment on the issue, answer it there or fix the cause, then move the issue out of `factory:stuck`. For any other reason, read the factory's last comment on the issue, fix the cause, then move the issue out of `factory:stuck`.
- **Run needs info** (Factory view, under Held up). The run asked questions on its issue. Answer them in a comment there.
- **Gate could not run** (Fleet alerts). A gate of the run could not run at all. Check that a machine holding the project's GitHub login is online, has free disk and can fetch the repo. The factory tries the gate again after 1, 2, 4 and 8 passes.
- **Foreign claim** (Fleet alerts). An issue in a factory label carries a claim that is not Foundry's. Foundry leaves it alone. Let whatever claimed it finish, or move the issue out of that label.
- **Factory idle** (Factory view). A project's factory that is on but not working says so on the project's head: "Idle: …" with the reason, or "Idle: this coordinator holds no token for" the login. With no token for the login, run `foundryd secret set github:<login>` on the machine. Under those lines an amber line says what happened and what to do, with that command when there is one. "Idle here: X holds the lease" alone is not a fault: another machine runs the factory, as above. When that machine has sent no word for 10 minutes, the amber line says so and what to check.

These clear themselves once the cause is gone.

With `limits.stuck_rounds` set above 0, an issue whose runs have ended stuck that many times within `stuck_window_hours` (default 24) is not claimed. It keeps `factory:ready` and waits in the Factory view's Ready list with a `held:` reason that gives the count and either `eligible from` a UTC time or `does not age out under the present settings`. It becomes eligible for ordinary claiming once enough of them age out. Setting `factory:ready` does not release it.

While an issue is held, the factory comments on it once for its newest stuck attempt. A later hold, after a new stuck ending, gets a comment of its own. The comment lists each ending it counts by attempt and time, and says when the issue can be claimed again or that it does not age out. It also names five ways to act sooner. You can close the issue, take the work over by hand, set `stuck_rounds` to 0, raise it past the count, or shorten `stuck_window_hours`.
