# The factory

The factory builds GitHub issues for you. For each project that has its factory on, Foundry claims the issues labelled `factory:ready`, builds each one in a workspace on a machine of the fleet, and opens a pull request. Its runs are cards on [the Flow board](board.md), from **Up next** to **Ready for merge**. You turn a project's factory on, change the settings for the whole fleet and read each project's status in [Settings](settings.md): open **Settings → Factory**, or pick **Settings: Factory** in the jump palette.

Before a project can use the factory, a machine needs a GitHub token and the build skill. A Linux machine also needs the packages that [Factory runs on Linux](../install.md#factory-runs-on-linux) names: where the sandbox cannot start, the machine takes no build and no gate session. A machine with no gateway runs its factory sessions on an account from **Settings → AI accounts**, so one must be signed in and ready on that machine too: a run whose account is not ready pauses with the reason. You set those up as [Set up the factory](../install.md#set-up-the-factory) describes. A token can also be added from the machine's page in Settings, as [What a machine keeps](settings.md#what-a-machine-keeps) describes.

## The line

An issue moves across the Flow board from left to right. A ready issue waits in **Up next**. Once the factory claims it, its run is in **Building**, then in **Gate** while the factory gates its pull request, and in **Ready for merge** once the gate and the required checks pass. A run that is stuck or needs info is in **Need you**. [The columns](board.md#the-columns) has the detail.

With no workspace, no run and no issue ready anywhere, the board shows the first-run page instead, as [Getting started](getting-started.md) describes.

## Slots

The slots strip across the top of the Flow board, such as `SLOTS 2/3`, says how many runs hold a run slot out of **Runs at once** (see [Settings for the whole fleet](#settings-for-the-whole-fleet)), and turns amber once every run slot is taken. After it, it says how many ready issues start as slots free, are held back, or wait on other issues, and whether claims are paused. Each machine has a bar for each run it holds. The **Gate** column's header reads `gates 1 of 2`: the gates running out of **Gates at once**. [The slots strip](board.md#the-slots-strip) has the detail.

A run's card reads **dead** when the run holds a run slot and its newest session has failed or finished, or, once the page has the whole fleet's state, no machine has a record of that session. A run is never dead while the factory is starting a newer session for it. A run on Vims is never marked dead for a missing session record. A session that has just finished shows dead until the factory's next pass moves the run on, so look before you stop it, as [Stop a run](#stop-a-run) describes.

## An issue's labels

An issue's place on the line is its `factory:` label on GitHub, and it holds one at a time. You do not make the labels: once a project's factory is on and its `.dw/config.yml` loads, the factory creates the ones the repo lacks, `factory:ready` among them, before it claims anything. The factory moves most of them. A person moves an issue into `factory:ready`: a new issue, or one at `proposed`, `needs-info` or `stuck`. When the run's pull request is merged or closed, or a person closes the issue, the run ends and the factory leaves the label as it is, so a pull request merged after it passed the gate leaves `factory:pr-open`.

![The factory labels: proposed, ready, triage, building and pr-open along the main line, with needs-info and stuck below it, and a person moving issues back to ready](images/factory-labels.png)

### An issue whose pull request has merged

A pull request that says `Refs #N` instead of `Closes #N` leaves its issue open when it merges, usually because something is still owed by a person. The factory does not build such an issue again just because it is set to `factory:ready`. It moves the issue to `factory:proposed` and comments once, naming the merged pull request.

To have the factory build what is left, an instructor edits the issue's body to what is still owed, then sets `factory:ready`. Only an instructor's edit of the body made after the merge counts: a comment, a label or a new title does not. If that work merges and leaves the issue open too, the issue is held again until the next edit. If nothing is owed, close the issue.

**Resume** and a comment on a stuck issue are held the same way. The Director does not retry an issue whose pull request has merged, even after such an edit, and a retry it sent just before the merge is held. An answer from the Director is held too, whether it was sent before or after the merge. When the factory cannot read the merge or the edits from GitHub, the issue keeps its label and waits with that reason. The factory reads them again on a later pass, for an issue set to `factory:ready`, for a comment and for a resume already under way, whose card says why it waits. It does not try **Resume** again for you: the card refuses it with the reason, and you press it again.

Because an instructor has written on the issue, the factory never merges its next pull request by itself under `autonomy: merge` (see [Let the factory merge](#let-the-factory-merge)): you merge it. A [merge queue](#merge-through-a-queue) does not hold it for that.

## Turn a project's factory on

You turn a project's factory on in **Settings → Projects**. The **Projects** dialog has the same controls, as a shortcut from the task box: open the New task dialog, then click **Projects**.

![Settings → Projects: the default GitHub login, the All projects row with Factory, Priority, Model and Effort, and a row per project with a ring for each default it uses and a chip for each override](images/settings-projects.png)

Each project has these settings. The login, Factory, Priority, Model and Effort start from the defaults for all projects, and a project can [override any of them](settings.md#override-a-default-for-one-project):

- **Factory**. **Enabled** or **Disabled** in Settings → Projects, and a switch that reads **Factory off** or **Factory on** in the task box's **Projects** dialog. Turning it off stops the project from claiming new issues, and runs already going carry on. A project keeps its logins when you turn it off and on again.
- **GitHub login**. The GitHub accounts the factory acts as for this project, in order. Settings → Projects offers one login from those your machines hold. The dialog's **GitHub logins** field takes several, separated by commas or spaces, such as `docs-bot, ops-bot`. The factory claims issues as the first of them the coordinator holds a token for, and a run's session pushes and comments with that login's token, so the machine that runs it needs a token for it. The build's commits are authored as that login too, whatever git identity the machine has. The others stand in when the coordinator holds no token for the earlier ones. Where the coordinator holds the GitHub App of the repo's owner and the App is installed on the repo, the factory's own GitHub calls go through the App instead of a login. Leave the field blank and the factory takes **Default GitHub login** when you turn it on, or the coordinator's default login when that is blank or the project does not follow it. While the factory is on, a line under the field says, for each login, which machines hold a token for it.
- **Priority**, in Settings → Projects only. **High**, **Normal** or **Low**: the project's share of the fleet beside the others', as [Projects](settings.md#projects) describes.
- **Model** and **Effort**, in Settings → Projects only. What the project's runs start with.
- **Build workflow**, in the open project in Settings → Projects only. The skill a build session runs: `factory-build`, or one of yours. A build goes only to a machine whose skills hub holds it. [Build workflows](build-workflows.md) says what the skill has to do.
- **Allowed machines**, in the open project in Settings → Projects only. The machines that may build the project and run its gate. With none ticked, any machine may. [Projects](settings.md#projects) says what waits when none of them can take an issue.
- **Merge queue**, in the same place. How the project's pull requests merge, as [Merge through a queue](#merge-through-a-queue) describes.
- When a build session disputes a review finding, the Director rules on it. Rulings have no field of their own: a ruling posts under the project's **Director** login, in Settings → Projects, or through the project's own GitHub connection when that is blank, and settles the findings it finds wrong. The ruling's comment on the pull request still carries the hidden marker `foundry-arbiter`, which is how the factory finds that comment again. The marker kept the name it had before the Director made rulings, and nothing you read on the pull request shows it. Setting **Disputed finding** to **Rule** in Settings → Director, with **Run the Director** on, turns rulings on; the `factory.arbiter` key in the repo's `.dw/config.yml` does not. The same account posts the ruling, the answer you give to its question on the Flow board, and the findings it kept as decided once you have answered (see [Answer the Director's question](#answer-the-directors-question)). With the **Director** login blank, that is the project's own connection: its App where the App is installed on the repo, else the first of its logins with a usable token. The factory then also hands each settle to the next review itself, so a ruling is asked only while a machine that can review the project's pull requests runs a Foundry that takes them (`REVIEW_SETTLES_SINCE`). When that connection posts as one of the project's logins, the machine that runs the Director must also be on a Foundry that takes such a ruling (`RULING_UNNAMED_SINCE`). When the only machines that would do have just gone offline, the ruling waits up to five minutes for one to come back. While there is none, or no connection can post, a disputed finding leaves the run stuck with the reason. With a **Director** login named, the factory reads only that login's token, `github:<login>`, and never falls back to the project's connection, so that login needs write access to the repo. While the named login is refused, no ruling is asked and a disputed finding leaves the run stuck with the reason. While the acting coordinator holds no token for a named login, the ruling waits instead of failing: the card reads `Waiting: the Director's token is not set on <machine>`, the wait is not counted in the run's time limit, and once you set the token on that machine with `foundryd secret set github:<login>`, or move the coordinator role to a machine that holds it, a later pass asks for the ruling with no need to ready the issue again. Once a ruling has waited 30 minutes for the token, the factory posts that line on the issue once, and a **Director's token is missing** card shows in **Need you**. When the Director is unsure, the council's [voting members](settings.md#council) vote on the finding first: it stands, or it is wrong. While they vote the card reads `The council is voting on a disputed finding`, and the wait is not counted in the run's time limit. When every member's last answer is the same one, it is the ruling: the run goes on as after any ruling, and the comment on the pull request says the council decided it and that an instructor's comment changes it. Otherwise you get one question: see [Answer the Director's question](#answer-the-directors-question). Pausing the Director, or setting **Disputed finding** to **Off**, while a ruling waits for its first ask sticks the run with the reason. Doing either while a ruling is already running stops it: the factory asks the machine running it to stop before it posts. A ruling that was already posting, or had finished, is saved and the run carries on from it. Otherwise the factory looks on the pull request for the ruling's comment, in case it landed, and uses it if found; if none is found the run is stuck with `the Director was paused` or `Disputed finding was turned off` and a link to the pull request, so check it for a settle before you ready the issue again. Pausing a machine in Settings does not stop a ruling already running on it. The `factory.arbiter` key is ignored whatever its value and is never a config error, so you can remove it. While it is set, Settings → Projects shows "`factory.arbiter` is ignored. Turn rulings on in Settings → Director." in the project's **In effect** block, as [Projects](settings.md#projects) describes.

In **Settings → Projects**, a change waits in the bar at the foot until you save it, as [Save your changes](settings.md#save-your-changes) describes. In the dialog, the switch is sent at once. Logins typed there need **Save logins**, which shows once you type, and the switch always sends the saved logins, never ones you typed but did not save.

The project's repo must be a `https://github.com/<owner>/<repo>` URL. If it is not, Foundry refuses to turn the factory on and says why beside the field you changed, and in the bar. Other hosts and SSH URLs (`git@github.com:…`) do not work with the factory. Turning it on with no login saved is refused as well when neither **Default GitHub login** nor the coordinator has one. Name a login, or make one the default on the coordinator's page in Settings, or with `foundryd github default <login>`. A login must be letters, digits, `-` and `_`, at most 39 characters.

![Settings → Projects refusing to turn storefront's factory on because its repo is not a GitHub https URL, with the reason in the Factory row and in the bar](images/factory-refusal.png)

The repo also needs a `.dw/config.yml` on its default branch. [Turn a project's factory on](../install.md#turn-a-projects-factory-on) lists what it must hold. When the branch has no such file, or the file has no `factory` key, the project's card under **Status** in Settings → Factory has the button **Create the config**. It checks the repo, then opens **New task** with the project picked and a task that writes the file. Nothing starts until you press **Start**. If the file does not load, the project stays idle, and its section under **Status** in Settings → Factory says so with the reason (see [What each project shows](#what-each-project-shows)), as does a **Factory idle** card on the Flow board.

With `review: review-gate` in that file, or `review_gate: true` and no `review` key while the council's gate is off, a gate that passes does not mark the pull request ready yet. `review` wins over `review_gate`, so `review: off` turns the round off beside `review_gate: true`. The factory first runs one review-gate round on the gated commit, in the gate's own workspace, on the machine that ran the gate. A round that saves 5/5 marks the pull request ready, and the results comment links review-gate's comment. A round with open findings goes back to the build session, as a failed gate does. After `limits.review_rounds` rounds (10 by default) with findings still open, the run is stuck. A round whose open finding ids are exactly the ids of the last round sent back to the build session, in any order, goes back once more, with a message that says the last push did not close them. The next round in a row with those same ids sticks the run as no progress. A round with other, fewer or added ids goes back to the build session. `review: council` and `review: shadow` are in [Review with the council](#review-with-the-council).

### The built-in review

Foundry can run that round itself, with its own reviewers, called personas, in place of the review-gate checkout. It is off for every fleet until someone turns it on, with the **Built-in review** switch in [Settings → Review Gate](settings.md#review-gate). It cannot be turned on while a machine in the list runs a build that does not know it, or is one Foundry has not heard from, and the page names that machine.

With it on, a round needs no checkout and no Python. The gate's workspace goes to any machine that can run a Claude session, has a free gate slot and is inside its limits. Each persona is a read-only session in that workspace, and a checker session then goes through what they found. All of them together hold the one gate slot and count toward no session limit. One you resume after the round is your session, and counts. What happens after the round is the same: the score, the comment on the pull request, the findings that go back to the build session, and the stops. A pull request that was reviewed by review-gate before keeps its findings and their ids.

When a persona or the checker gives no answer that can be read, the round posts nothing and counts as a review that could not run. Turning the built-in review on or off, or changing a prompt, counts from the next review. A review that is tried again keeps the reviewers and prompts it started with.

## Review with the council

The `review` key in the `factory` block of the default branch's `.dw/config.yml` picks what reviews a pull request after its gate passes:

- `off`: nothing. A gate that passes marks the pull request ready.
- `review-gate`: a review-gate round, as described above.
- `council`: the council reviews in review-gate's place.
- `shadow`: review-gate reviews, and the council runs beside it and decides nothing.

`review` wins over `review_gate`, and `review_gate: true` alone follows the council's gate: `review-gate` while it is off, `shadow` when the council advises, and `council` when it decides. The gate is off until someone turns it on, in **Settings → Council Review Gate** (see [Council Review Gate](settings.md#council-review-gate)), which offers off and advising. After a change of the gate, a pull request stays with the reviewer it had while that reviewer is at work on it, has passed its latest commit, or has a finding open. Until every machine runs a build with the council review, keep `review_gate: true` beside `review`, so an older coordinator still reviews.

### How the council reviews

The council is a list of read-only sessions, called seats. Each has one lens: correctness, shipping risk, intent, or one you added. There are three seats, one per lens, until you change the list. Add and remove seats, and set each one's lens, agent, model and effort, in **Settings → Council Review Gate** (see [Council Review Gate](settings.md#council-review-gate)). A seat with none set uses the ones in **Settings → Factory**.

The council needs no Python and no review-gate checkout. The seats run in the run's gate workspace on one of your machines, never on Vims, also when the build ran there. That workspace is placed for the gate session, on a machine that can also run the council. Once the gate session has passed the acceptance criteria, the review stays on that machine.

The run waits while the machines that could take the workspace are busy or paused, and a review waits while its machine is paused. When a pause is the cause, the card says `every machine that can take it is paused`. When no machine can take the workspace for another reason, such as being offline or running a build without the council review, the factory tries again after longer and longer waits, and then the run is stuck with `gate-could-not-run`.

What happens when the machine is lost later depends on how far the gate session got:

- The machine goes offline before the gate session has passed the acceptance criteria: the factory places a new gate session after the same waits. If that keeps failing, the run is stuck with `gate-could-not-run`.
- The machine goes offline after that, or runs too old a build when the review is due: the factory tries the review again on the same machine after the same waits. If that keeps failing, the run is stuck with `review-could-not-run`.

Each seat first reviews on its own. That is turn 1. If every seat says yes with no finding, the review ends there. If not, each seat reads what the others found and answers again, which is turn 2. The council passes only when every seat says yes with no finding. A review keeps the seats it started with, so a change in Settings counts from the next review. The exception is a review that waits to start, such as one with a seat whose account is at its limit. It starts again with the seats Settings names then, so changing or removing the seat it waits for frees it, and a seat you add joins it. When no machine has every agent and account the seats need, the review does not wait: it could not run, the reason names what is missing, and it is tried again after longer and longer waits. A pass marks the pull request ready. One council review spends one of `limits.review_rounds`, whether it took one turn or two.

The coordinator posts one comment on the pull request for each council review, with each seat's verdict and the findings. It is a record for you to read. Nothing decides from it.

### When the council finds something

Open findings go back to the build session, as review-gate's do. A finding's id looks like `c1` or `c2`. Ids belong to the pull request, so a later run on the same pull request keeps them.

A finding that needs no fix can be settled instead, which closes it for good: see [Settle a council finding](#settle-a-council-finding).

These stops make the run stuck:

- `review-rounds-spent`: findings are still open after `limits.review_rounds` reviews.
- `review-no-progress`: a review left open exactly the findings that each of the last two sent back.
- `review-no-change`: a new run came back to a commit the council had already reviewed, and a finding from that review is still open.
- `gate-no-change`: after findings went back, the build session reported the same commit again.
- `gate-could-not-run`: the gate kept failing to run, for example because no machine could take the workspace the gate session and the council share, or its machine went offline during the gate session.
- `review-could-not-run`: the council kept failing to run, for example because a seat gave no verdict, or the machine went offline after the gate session had passed.

A build session that disputes a finding stops too. The dispute goes to a person: the Director does not rule under `council`. Settle the finding, then click **Retry**, or set the issue ready again. Or answer the build session: in the message of **Resume**, or in an instructor's comment on the issue, which [resumes it](#retry-or-resume). If the next run will make no new commit, settle every open finding first, or it stops with `review-no-change`.

### Settle a council finding

Under `review: council`, a run that stops with council findings still open lists them in its peek, under **Council findings**, each with its id, where it is and what it says. To close the ones that need no fix, tick them, type one reason in **Reason**, and click **Settle**. You need no GitHub login for this, and nothing is posted on the pull request. The next council review is told that a person settled those findings, and does not raise them again. A reason keeps its first 500 characters, and any secret Foundry knows is hidden in it.

Once you settle the last open one, the peek says `All findings are settled. Retry reviews this commit again.` Click **Retry**, and the council reviews the same commit once more. If the run stopped for another reason, such as a rejected acceptance receipt, a failed gate or its time limit, the peek adds `The new attempt must first get past what stopped this run.` A run that stopped on its issue text or its approval has no **Retry**, and the peek adds `This run has no Retry. Mark the issue ready again instead.` When you open the peek and every finding is already settled, the line shows only if **Retry** is offered and the council's findings are what stopped the run: the reviews ran out or stopped making progress with them open, or the session disputed one of them. A finding you settled on an earlier attempt does not count, unless a council review of this attempt left it open. If Foundry refuses a settle, the reason shows and what you typed stays. Every machine in the fleet must run a Foundry that knows these settles: until then a settle is refused, and the refusal names the machine to update. If the acting coordinator runs an older Foundry, the peek shows the findings and names the machine to update in place of the button.

After you settle a finding from Foundry, do not put any machine back on a Foundry that does not know these settles. Such a machine cannot read the settle, or the next council review saved after it, so if it takes over the project it treats the finding as open again.

An instructor can also settle a finding with a comment on the pull request, on a line of its own: `settle c<n>: <reason>`, such as `settle c3: the reason`. The factory reads the comment when it next works on the pull request, so the peek lists that finding as open until the next council review is saved. You can click **Retry** without waiting for that. If you also settle the finding from the peek before that review is saved, the record keeps your reason and `person@foundry`, not the instructor's reason and login.

Under [`autonomy: merge`](#let-the-factory-merge), a pull request with a finding settled by a person, either way, is never merged by the factory: you merge it. A [merge queue](#merge-through-a-queue) does not hold it, however the finding was settled.

### Try it in shadow first

With `review: shadow`, review-gate stays the review. A council review also runs on every head review-gate reviews, in a workspace of its own. It decides nothing, and changes no label and no step of the run. It posts a comment headed `Shadow council: decides nothing`, with the diff's line count and whether the pull request would have merged.

Use those comments to decide when to go further:

- Before you replace review-gate with `review: council`: 20 pull requests at `factory:pr-open` with shadow reviews.
- Before you turn on `autonomy: merge`: at least 10 pull requests the council would have merged, and you would have merged every one as it was. One that you would not have merged means not yet. [Let the factory merge](#let-the-factory-merge) says how to turn it on.

## Let the factory merge

By default a person merges every pull request. A project can let the factory squash-merge the ones [the council](#review-with-the-council) passed cleanly, as this section says, or [merge through a queue](#merge-through-a-queue).

To turn it on, set both keys under `factory` in the `.dw/config.yml` on the repo's default branch:

```yaml
review: council
autonomy: merge
```

The factory reads them from the default branch, never from a pull request, and reads them again right before a merge. `autonomy: merge` without `review: council`, or beside a bad `merge` block, loads as `autonomy: pr`. A bad block is, for example, one with a `merge.protected` prefix that is empty, starts with `/`, or has an empty, `.` or `..` segment. **Settings → Projects** and `foundryd factory check` then show `<field>: <reason>; the factory will not merge.` This is never a config error, and the project keeps building.

The factory merges a run at **Ready for merge** only when all of these hold:

1. The council passed the commit cleanly, on its first turn.
2. Every seat gave `WIN: high` and `RISK: low`, and each of the three lenses had at least one seat. Without one the pull request waits with `No council seat had the intent lens.`, or whichever lens is missing.
3. The run was gated in CI (`gate_in_ci: true` in the same file), and every required check is green and comes from this pull request's own workflow runs, on its own branch. No check counts when the pull request's base was changed after it was opened, or when another pull request has the same head branch. A run built on Vims is not gated in CI, so the factory never merges it.
4. No finding on the pull request, in any run, was settled by a person or a ruling.
5. The change touches no protected path.
6. The change is at most `merge.max_lines` lines, added plus deleted (400 by default), and changes no binary file.
7. The pull request is the factory's own, open and not a draft, from a branch of the same repository into the default branch.
8. The default branch has not moved since the suite and the council ran, and its ruleset is as [Before you turn it on](#before-you-turn-it-on) says.
9. GitHub says the pull request can be merged, with no conflict.
10. It has no unresolved review thread, no review asks for changes, and no instructor has written on the pull request, or on its issue since it was first set to `factory:ready`. A review-gate finding's thread does not count as unresolved when its only comment is by the project's own GitHub App and the finding is a `nit`, or is marked `fixed in <sha>` or `settled:`. A reply makes the thread count again.
11. The factory is not paused (**Claim new issues** in Settings → Factory), the project's **Factory** switch is on, and the coordinating machine is not paused.
12. The gate results for this commit list no acceptance criterion under **Needs a person before merge**. When they do, the card says how many, and a person who merges the pull request is confirming them. A new commit is judged on its own gate results.

Turning **Run the Director** off does not stop a merge. Evidence the factory cannot read counts as a condition that fails, with two exceptions: when it cannot read what the instructors wrote, or the message for the squash commit, it merges nothing, the card gives no reason, and it tries again on a later pass.

The factory merges only a pull request no instructor has written on, for an issue no instructor has written on since it was first set to `factory:ready`. Whether a build session was given the words does not matter: once an instructor has written, a person merges. The card says "Not merged by the factory: an instructor has written on this pull request, or on its issue since it was first set to factory:ready." What counts:

- On the pull request, at any time: an instructor's review in any state, a dismissed one too, an inline comment, or a comment in the conversation. One review does not count: an approval with no text and no inline comment of an instructor's.
- On the issue, since it was first set to `factory:ready`: an instructor's comment written or edited since then, and any edit of the issue body or rename of its title by an instructor, whoever wrote the issue or edited it last. Setting the label again later does not move that moment. So a comment an instructor writes before a build starts or between two attempts holds the merge, even one that only answers the factory's question or asks for a retry. Write what the build needs before you set `factory:ready`. A history of the body's edits that the factory cannot read in full for that time holds the merge too.

A comment or a review counts by its author alone, whoever edited it later and whatever it says. Deleting it before the factory reads it takes it back. Once the card shows the sentence above, only a new commit is looked at again.

The factory takes that moment from GitHub's record of the issue's labels. When GitHub shows no `factory:ready` event there, or the issue has had 100 or more label changes and renames, the factory never merges that commit. The card says "Not merged by the factory: GitHub does not show when the issue was first set to factory:ready, so the factory cannot tell what an instructor wrote since."

The factory posts as its GitHub App, which is no instructor. A project whose factory, sessions or reviews post with an instructor's own login never merges by itself, so give the factory [its App](#which-github-credential-a-project-uses), and a login that is no instructor, first.

The factory does not look at an instructor's edit of the pull request's title or body, or of somebody else's comment, at words written anywhere else, or at words written between its last read and the merge.

The factory also merges nothing while the issue is closed, or while it is still about to send the builder an instructor's comment, a failed round or a conflict. The card gives no reason for these, nor for what it could not read.

The protected paths are `.github/`, `.dw/`, `.claude/`, `.review.md`, `CLAUDE.md`, `AGENTS.md` and `.gitmodules`, at any depth, and every symlink and submodule. Add your own as path prefixes under `merge.protected`:

```yaml
merge:
  max_lines: 200
  protected: [src/auth, infra]
```

A prefix matches whole path segments, without regard to case: `src/auth` covers `src/auth/token.rs` and not `src/author.rs`.

While the factory has not merged a run, its card says why, above **Merge** or the [short reason](board.md) that stands in its place while GitHub would not take a merge:

- `Not merged by the factory: ` and the reason, such as `a seat rated the risk medium.` The factory will not merge that commit. **Merge** stays for you, once GitHub would take it.
- `The factory will merge this once <wait> clears.`, while a required check is still running, GitHub is still working out whether the pull request can be merged, or something is paused. Only a pause is waited on for as long as it lasts. A check still running after `limits.checks_minutes` (30 by default), or a pull request GitHub still cannot say is mergeable after three more looks, becomes a `Not merged by the factory` reason, and that is final for the commit even if the check passes later.

The merge is a squash of the commit the council reviewed. The factory then comments on the pull request with the squash commit and the command that undoes it, `git revert <sha>`.

### Before you turn it on

- Every machine runs a build that has the council merge with condition 12 above. The first builds with the council merge do not have it: one of those, when it coordinates, merges a commit whose gate results list a criterion under **Needs a person before merge**. Version 0.96.0 and every earlier one is too old. A later one is new enough when its notes on the [releases page](https://github.com/original-solutions/foundry/releases) list pull request #2222, which added condition 12; every release after the first that lists it is new enough too. Nothing checks this for you, so compare each machine's version on the **Machines** page with that release, and update any that is older or that runs a build you made yourself from before that pull request.
- The repository has a ruleset on the default branch that requires status checks, with branches up to date before merging, and every active ruleset on that branch, not only this one, gives no bypass to the factory's login or its App. One ruleset it can bypass holds every pull request. The factory reads rulesets only, because classic branch protection cannot be read without admin rights. A branch with classic protection alone never merges. Foundry's own `main` has no such ruleset today.

### Risks

- A build session holds `GH_TOKEN`, so it could merge its own pull request, and the Flow board's merge route checks the run, not who calls it. The factory's checks cover only the merges the coordinator sends. Give the build session's login no bypass on the ruleset either.
- After each merge, every other open pull request is behind its base. Each must be updated, which makes a new commit that is gated and reviewed again.

## Merge through a queue

A project can merge its pull requests through a queue. The queue merges each one that has passed its gate straight onto the default branch, one after another, and sends one that conflicts back to its session by itself. It is off for every project until you turn it on.

It tests nothing a second time. The required checks and the review have already passed on the pull request's own commit, and the queue makes no branch and starts no run on GitHub. A pull request that is alone and merges cleanly is merged on the pass it joins.

Two pull requests can merge cleanly and still break each other, such as when one renames what the other calls. The queue does not find that. The default branch's own checks do, after the merge, and the line under the header of **Ready for merge** then says `<branch> is red: <checks>`.

The merge is a squash, only of the commit that passed the gate, and the factory comments on the pull request with the command that undoes it.

Set the mode on the project's page in [Settings → Projects](settings.md#projects):

- `Off`. The board and **Merge** are as [the rest of this page](#let-the-factory-merge) says.
- `When I press`. Nothing joins until a person presses **Add to queue** on its card.
- `Automatic`. A pull request that passed its gate and its review joins by itself. A few [still wait for a person](#what-still-waits-for-a-person).

While the mode is not `Off`, the queue is the only way Foundry merges for that project. Its cards have the [queue's buttons](board.md#a-project-with-a-merge-queue) in place of **Merge**, and an old page that still sends a merge is refused with `This project merges through its queue.` You can still merge on GitHub.

### Before you turn the queue on

Foundry refuses `When I press` and `Automatic` until all of these hold, and says which one fails. Turning the queue off is never refused.

- Every machine that could coordinate the fleet, one that is offline too, runs a build that has the queue. Until then the setting says `Waits for <machines> to update.`
- `factory.autonomy` in the repo's `.dw/config.yml` is `pr`. The queue takes the place of `autonomy: merge`, and the two cannot both be on.
- At least one required check is named: by a ruleset on the default branch, or by `factory.required_checks` in `.dw/config.yml`. Foundry reads rulesets only, never classic branch protection, so a check that only classic protection requires does not count. A private repo on GitHub's free plan has no rulesets, so name its checks in `required_checks`. GitHub does not refuse a merge there: Foundry's own checks are the only guard.
- No active ruleset on the default branch lets the login that merges bypass it, and none requires branches to be up to date before merging.

Foundry does not check one more for you. Classic branch protection on the default branch must not require branches to be up to date: Foundry cannot read it, and GitHub would then refuse every pull request after the first.

The queue checks its conditions as it runs too. When one stops holding, it stops, and the line under the header of **Ready for merge** says why.

**Do not downgrade a machine while a queue is on.** A machine on an older build knows nothing of the queue. When one that could coordinate joins the fleet, or goes back to an older build, the queue stops with `Waits for <machine> to update.` and goes on when the machine has updated or left the fleet. Set the queue to `Off` on every project first. A build from before the queue's buttons also cannot read what the queue stored: [the install guide](../install.md#updates) says how to go back.

### What still waits for a person

With `Automatic`, only these wait until a person presses **Add to queue**:

- A pull request of a project whose `factory.review` is `off`, because nothing scored its change.
- One that a person [took out of the queue](board.md#a-project-with-a-merge-queue).
- One the queue could not merge, because GitHub refused it or because the answer to the merge was lost. The card says which it is.

Nothing else about it waits for you. An instructor's comments and edits, a finding settled by a ruling, an acceptance criterion that needs a person, an open review thread and a change to a [protected path](#let-the-factory-merge) do not hold it: those hold `autonomy: merge` only. So a change to `.github/` or `.dw/` can merge before anyone has looked at it. Use `When I press` for a project where you want to look at each one first.

To stop a pull request, press **Take out of the queue** or request changes in a review on GitHub. Those two are read again just before each merge. An instructor's comment is slower. The factory looks for new comments every 10 minutes, unless you change **Check PRs for feedback every** in Settings → Factory, and a comment it finds starts a feedback round, which keeps the pull request out of the queue until the new commit has passed. A pull request can merge before the factory has read your comment. A comment on the pull request written before its gate passed starts no round at all. If a new commit or an arbiter's ruling made the gate run again, the last pass is the one that counts. When the run is gated in CI (`gate_in_ci: true` in `.dw/config.yml`), the gate passes only once the required checks are green, and the review can run before that, so a comment made while the review runs may come too early. When the run is gated on a machine, the gate passes before the review starts, and it does not wait for the required checks. To be sure, request changes or press **Take out of the queue**.

With `When I press`, one press is enough for a commit, whatever is written later. A new commit needs a new press.

### The order

The queue takes the pull requests in this order:

1. The ones you marked **Merge next**, the earliest mark first.
2. Any that has waited over 4 hours, the longest first.
3. The one whose issue blocks the most open issues.
4. The one that has been ready the longest.

With **Release Manager orders the queue** on, which is the default, a session orders the ones that wait in place of rules 3 and 4. It starts when at least two are waiting, and one has joined, left without being merged, or changed its commit since its last answer. It reads the code and what each pull request changes, and answers with an order and a reason for each, which the card shows. It holds no GitHub token, and it cannot add, remove or hold back a pull request. The queue never waits for it: with no answer, or one it cannot use, the rules above decide. When it was asked only because of a note, the last order stays as it was. To ask it for another order, write to the Director, which passes a note on and brings back the reply.

### When a pull request conflicts

A pull request GitHub says conflicts with the default branch goes back to its build session to resolve it, as **Resolve conflicts** does, with no press. The others go on. Once its new commit has passed the gate, the pull request joins again: by itself with `Automatic`, and after a press with `When I press`. There is no limit on how often this happens. A session that cannot resolve the conflict ends the run as stuck.

When GitHub has not worked out yet whether a pull request merges cleanly, the queue asks again on the next pass and goes on with the others.

GitHub can refuse a merge. When the default branch had just moved, or the pull request had come to conflict, the queue reads it again on the next pass. For any other reason the pull request waits for you with GitHub's words, and the others go on.

### When the queue stops or waits

One line under the header of **Ready for merge** says it:

- `<branch> is red: <checks>`. A required check has failed on the default branch's newest commit. The queue goes on merging, so that the pull request that repairs the branch can land. Look at that check: two pull requests that were green alone may have broken each other.
- `Waiting for GitHub to answer`. A call the queue made to GitHub got no answer, or an error. The next pass tries again.
- `Waiting: the last pass could not finish`. The last pass stopped part way for a reason other than GitHub, such as the machine's own store. The next pass tries again.
- `Paused`. **Claim new issues** is off, the project's **Factory** switch is off, or the coordinating machine is paused. The queue merges nothing and sends nothing back, and keeps every place and press for when the pause ends.
- The condition that fails, such as `` `factory.autonomy` is not `pr` ``, or `Waits for <machines> to update.` The queue cannot run until it is put right. See [Before you turn the queue on](#before-you-turn-the-queue-on).

When you change `Automatic` to `When I press`, a pull request that joined by itself waits for a press. When you set `Off`, **Merge** is back on the cards after the next pass.

## Which GitHub credential a project uses

The factory calls GitHub with one credential for each project, and picks it again on each pass, in this order:

1. The GitHub App held for the repo's owner, when the App is installed on the repo.
2. Otherwise the first login in the project's list that the coordinator holds a token for.

Store an App's key as [Set up the factory](../install.md#a-github-app-key) describes. When the App's GitHub limit is spent, the factory does not fall back to a login: its passes wait on the App's pause, as [When GitHub's limit is spent](#when-githubs-limit-is-spent) describes.

Pull requests and comments made with the App show on GitHub as the App's bot, `<slug>[bot]`, such as `original-solutions-foundry[bot]`, not as a person. Where a project uses the App, the factory makes its own comments, label moves and ready-for-review marks with it. A label the App's bot applies counts as the factory's own. Sessions do not use the App and still use the acting login's token: a run's session opens the run's pull request, pushes and comments with it, so that pull request and the session's comments show as the login.

To see which credential a project uses, read the **GitHub credential** line in the project's section under **Status** in Settings → Factory, the line in the project's **GitHub login** row in Settings → Projects, or the project's line in `foundryd status`.

When a project acts as a login while the coordinator holds the GitHub App of the repo's owner, and GitHub answered that the App is not on the repo, Foundry links to GitHub's install page for that App in two places:

- **Install GitHub App ↗** in the project's **GitHub login** row in Settings → Projects.
- **Install the GitHub App** under the project's `GitHub credential: login …` line in **Needs a look** in Settings → Factory.

Add the repo there. An owner of the organisation may have to approve it. The factory acts as the App's bot from the first pass that finds the App on the repo, which can take a few minutes, and the link goes away then.

There is no link when the coordinator holds no App for the repo's owner: store the App's key first. There is also none while Foundry could not check the App, such as when GitHub refused its key or did not answer, unless GitHub had already said that the App is not on the repo. Settings → Factory cannot tell these two apart, so its card covers both: it gives the command that stores the App, and says what to check if the App is already stored. In that case, see that GitHub answers and accepts its key, and that the App is on the repo.

## Settings for the whole fleet

They are in **Settings → Factory**. They apply to every project.

- **Claim new issues**. Off stops every project from claiming new issues. Runs already going carry on. A project's [merge queue](#merge-through-a-queue) merges nothing until it is on again.
- **Hold back**, under **When the model pool is spent**. What the factory does while the model pool behind the gateway is spent. **Nothing**, the default, claims as it always has. **Issues without priority:high** leaves a ready issue that is not labelled `priority:high` in **Up next** while the gateway of the machine holding the project's lease reads every account cooling down, or none enabled, and claims it once that reading clears. An issue labelled `priority:high` is still claimed. A gateway that cannot be read, or whose last reading is more than 30 seconds old, never holds a claim back, and neither does a machine with no gateway. Gates, feedback rounds and runs already going are never held back. The pool line in each project's section shows the pool's state under either setting, so you can watch it before you turn this on.
- **Model** and **Effort**. What a Claude build and every review and gate session start with, unless the project sets its own. Builds set to Codex start with the Codex model and effort set under **Build agent**, whatever the project. Pick the model from the list, or type another as one word. The list has the aliases `opus`, `sonnet`, `haiku` and `fable`, then the two newest versions of each by full id, such as `claude-opus-5-5`. An alias follows the newest version; an id stays on that version. The effort is one of `low`, `medium`, `high`, `xhigh` and `max`.
- **Build agent**. What a build runs on: **Claude**, the default, or **Codex**. Review and gate sessions stay on Claude. See [Run builds on Codex](settings.md#run-builds-on-codex) for what a Codex build needs.
- **Runs at once**. How many issues the factory works on at once, from its claim until its pull request.
- **Gates at once**. How many gates, the checks that test a build, run at once.
- **Look for issues every**. How often the factory looks for new issues, from 10 to 60 seconds.
- **Check PRs for feedback every**. How often the factory looks for new comments on a pull request that is open, in minutes.

An edit is not sent at once: it waits in the bar at the foot of the page until you save it, as [Save your changes](settings.md#save-your-changes) describes. Save sends the edits, and the daemon checks them: a refused value comes back beside the field it names, so looking every 5 seconds comes back with `the poll interval is a whole number of seconds from 10 to 60`.

![Settings → Factory with the claims banner, two edits in the bar at the foot, and Look for issues every 5 s refused under its row](images/factory-settings.png)

## What each project shows

**Settings → Factory** has a **Status** section below the settings. The **Factory** entry in the settings menu counts what Status has left to do, `2 to do`, so you see it from any settings page. Status puts the projects that need you first. **Needs a look** holds each project with something other than the healthy default: an idle reason, a lease held elsewhere, no status yet, a login instead of the App, no credential, a pool that is not free, the `factory.owner` note, workspaces to remove or foreign claims. Each of its cards says, under each line that is not the healthy default, what to do about it, such as `Run foundryd secret set github:site-bot on studio.` or `Delete factory.owner from the repo's .dw/config.yml.`, or that there is nothing to do, such as while GitHub's limit is spent or another machine holds the lease. A project that is idle because its repo has no `.dw/config.yml`, or one with no `factory` key, also has the button **Create the config**. The card's corner counts what is left to do, `1 to do`, or reads `Nothing to do`, and cards with something to do come first. **Dismiss** on a card hides what it says for good, once you confirm it, for what you know about and accept, such as a project that acts as a login on purpose. It stays hidden on every machine of your fleet and after a restart, and the counts leave it out. That kind of alert then stays hidden for that project even if its cause clears and comes back, and an idle factory stays hidden when it goes idle for another reason, until you restore it. An alert of another kind on that project still shows, and so does the same kind on another project. **Dismissed (n)**, under the groups, lists what was dismissed and still holds, and **Restore** brings it back. A card's routine lines, such as the lease it holds and the App credential, sit in one quiet line at its foot. **Running** maps the projects that are fine by the machine that holds each lease: under each machine's name, with how many it runs, each project is one line with its lease generation, two to a row on a wide screen, and nothing to open. A line every running project shares, such as the App credential, shows once beside the **Running** heading. **Factory off** lists the names of the projects whose factory is off on one line. A machine the page cannot name, such as one no longer in your fleet, reads `machine` and the start of its id, such as `machine 5a0c9e2e`; hover it on a Running machine for the whole id. When every project whose factory is on and that reports a model pool reads the same, the pool line shows once, under **Fleet**, above the groups, with what to do about it when it is not free.

A project whose factory is off reads `Factory off`. With it on and something to look at, its card in **Needs a look** shows these lines:

- `Holds the lease at generation 3, on studio`: one machine runs the factory for each project, and this says which. The generation goes up each time that role changes hands.
- `Idle: …`: the factory is not working, and says why, for example that GitHub failed several passes in a row. When the reason is a `factory:` label that cannot be made, only new claims wait: the factory still works its runs and its merge queue. Rename the label the reason names, or let the project's login create labels on the repo.
- `Idle here: studio holds the lease at generation 3`: the machine you are on is not the one running it.
- `Idle: this coordinator holds no token for site-bot`: the machine that should run it has no token for the project's login. Add the token as [Set up the factory](../install.md#github-tokens-and-the-default-login) describes, or on the machine's page in Settings, as [What a machine keeps](settings.md#what-a-machine-keeps) describes.
- `GitHub credential: app original-solutions-foundry` or `GitHub credential: login docs-bot`: the credential the project's newest pass called GitHub with, as [Which GitHub credential a project uses](#which-github-credential-a-project-uses) describes. Under a login is what to do to act as the App's bot: a link to where the App is installed, when the coordinator holds the App of the repo's owner and it is not on the repo, else the command that stores the App and what to check if it is already stored. It reads `none` before the first pass, when the coordinator holds no usable credential, and when the machine holding the lease runs an older Foundry that does not report it. `foundryd status` prints the same on a line for each project whose factory is on, such as `docs-site  factory: app original-solutions-foundry`.
- **Factory idle**: when the project's factory is idle with a reason, or the machine holding the lease has had no word for 10 minutes, such as `The factory of docs-site has had no word for 10 minutes from studio, which holds its lease at generation 3`, a **Factory idle** card on the Flow board says so, then what to do, with the command to run when there is one.
- `No status yet`: the factory has not reported yet.
- `This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.`: the repo's `.dw/config.yml` names an owner machine. Foundry does not use it.
- `Model pool: spent · capacity expected around 14:00 · issues without priority:high wait`: the state of the model pool behind the gateway, as the machine holding the lease last read it. It reads `free`, `spent` with the time capacity is expected back in your browser's time (or `capacity time unknown`), `no enabled accounts`, or `unknown` with why, such as `unknown (the gateway does not answer)`. What follows says what **Hold back** does about it: `issues without priority:high wait` while the pool is spent or has no enabled accounts, and `claims as usual` while its state is unknown. With **Hold back** at **Nothing**, it reads `not held back (Settings → Factory)` in every state. The line is a status, not an alert: a gateway that cannot be read already raises **Gateway unhealthy**. It does not show when the machine holding the lease has no gateway, or runs an older Foundry that does not report it.

Each section also lists **Workspaces still to be removed**, the workspaces of ended runs the factory has yet to remove, and **Foreign claims**, the issues that carry a claim that is not Foundry's, when there are any. Under the projects, **Workspaces the tidy will not archive** lists each workspace a machine refused to archive, with the reason.

The rest is on the Flow board:

- **Up next**: issues waiting to be claimed, in the order the factory will claim them, each with the reason it has not started, such as `claims are paused for this project` or `claims are paused for the fleet`, `blocked by #2`, `no machine can take it now:` and why, `every machine that can take it is paused:` and why, `waiting for an allowed machine:` and why each cannot take it, or `waiting behind` and the projects the machines are kept for. An issue that waits only for a free run slot shows no reason. When the factory's last read of the issues is more than two minutes old, nothing is claimed, and each issue says so until the next read. An issue labelled `postponed` stays here, with `labelled postponed, so it is not claimed`. An issue the model pool holds back stays here too, with `the model pool is spent; capacity expected around 14:00 (defer_bulk holds issues without priority:high)` or `the gateway has no enabled accounts (defer_bulk holds issues without priority:high)`, unless it is blocked, when it says what blocks it. The time in that reason is the coordinator's local time, while the pool line in Settings → Factory gives it in your browser's, so the two can differ when the machines are in different time zones.
- **Building**: each live run being set up, triaged or built, or fixing what the gate or a review sent back, with its issue, its machine, what it is doing and the minutes so far. A run waiting for a free feedback slot says so.
- **Gate**: each live run whose pull request is open and that the factory is gating, with its attempt and what the gate is doing.
- **Ready for merge**: each live run at step `pr-open`, whose gate and required checks passed and whose pull request waits on review. It holds no run or gate slot.
- **Need you**: runs that are **stuck** or **needs info**, with the reason. A stuck run keeps its workspace until the issue leaves stuck, and any uncommitted work in it is lost then.

A machine [paused in Settings](settings.md#pause-a-machine), by its **Take new work** switch or with **Max sessions** 0, takes no new work. A claim, a gate that needs a review session, a ruling or a Director draft that only paused or busy machines could take waits instead of failing, and its reason says every machine that can take it is paused, and a claim goes to Vims when the project overflows there. A gate with no review session still goes to a machine whose session limit is 0, but not to one whose **Take new work** is off.

Issue numbers link to the issue on GitHub. Click a run's card to peek at it, and `⌘`-click it to open its terminal.

## Runs on Vims

Vims is overflow: the fleet's machines build first, and Vims takes a project's claims when no machine has room. A machine with room that is kept for another project does not send a claim to Vims, and a project with **Allowed machines** ticked never overflows. Turn it on with **Overflow to Vims** in the project's **Vims** block in [Settings → Projects](settings.md#projects), which shows for every repo on GitHub. It needs a Vims template, and **Factory** on: with **Factory** off, **Overflow to Vims** claims nothing and the block says the project is idle. A run stays on the host it was claimed on until it ends. Turning **Overflow to Vims** off lets the project's runs on Vims finish there, and the block counts them until they end. A task you start by hand needs only the template. The integration's own settings are in [Settings → Vims](settings.md#vims).

A project on Vims counts as on in Settings → Factory, and its runs show on the Flow board like any other, in the slots strip's `vims` group. A Vims run's card names its Vims workspace where a fleet run names its machine, and `waits on …` with what it waits for, such as the quota. A run on Vims is never marked dead for a missing session record.

## How the factory reads GitHub

A pass does not ask GitHub for each label's issues. It reads a snapshot of the project's open `factory:*` issues, taken by one search. The first pass after the snapshot is a minute old takes it again, and so does the first pass after the factory changes a label. So at the default poll interval of 30 seconds, every other pass takes it again, and a newly ready issue shows within about a minute. At a poll interval that does not divide a minute, such as 45 seconds, it can take up to two. Only the machine that runs the project's factory keeps it, and it starts again with none after a restart or a change of hands.

An issue is read again only when it changes, or when its timer is due. A change is anything that moves the issue's last update on GitHub: a label, an edit, a comment. The timers cover what that misses: a blocked issue's blockers are read again every five minutes, since a blocker can close without changing the issue it blocks, a building run's approval and comments every 30 minutes, and an open pull request every five minutes. A claim always reads its issue fresh, so the snapshot never starts a run on its own.

Once an hour the log says what each login spent, in one line such as `factory: GitHub use by docs-bot in the last hour: graphql 244 calls, 360 points; rest 1310 calls; remaining 4576 of 5000, resets 2026-11-28T22:00:00Z; most: api repos/acme/docs-site/issues/N/dependencies/blocked_by 610, api repos/acme/docs-site/issues/N 420, api graphql 232, api repos/acme/docs-site/issues/N/comments 40, pr view 12`. It counts calls by login, by GraphQL or REST, and by command. Its points are the ones the snapshot's search reports, the one query that asks GitHub for them. Every other GraphQL call, a `gh issue` or `gh pr` call or another query, is counted as a call and adds no points, so GitHub charges about the points plus those calls. In the line above, 180 of the 244 GraphQL calls are searches, so the hour cost about 360 plus 64 points. It holds no token and no issue text.

## When GitHub's limit is spent

When GitHub says a login's limit is spent, the factory stops calling GitHub on that limit for that login. GitHub has two limits, one for GraphQL and one for REST, and each pauses on its own. A pause starts when GitHub answers a call with a rate-limit error, or when a GraphQL answer says no points are left. A GraphQL pause lasts until the time GitHub resets the limit, when the factory knows it, and five minutes otherwise. A REST pause always lasts five minutes, since the factory never knows when REST resets. So does a pause on GitHub's secondary limit or an HTTP 429, since the reset time the factory knows is the hourly limit's, not theirs. Then one call checks, and the pause starts again if the limit is still spent. While a GraphQL pause holds, including one on the secondary limit or an HTTP 429, the factory also reads GitHub's rate limit (`gh api rate_limit`) at most every 2 minutes. Points left end the pause at once, with the "has reset" line below, and no points left move its end to the reset GitHub reports. That read can report GraphQL points that GraphQL itself does not have. Then the next call is refused and a new pause starts, so the two lines below repeat every 2 minutes until GitHub resets the limit. The log gets one line when it starts, `factory: GitHub's GraphQL limit for docs-bot is spent until 2026-11-28T21:33:00.000Z; no GraphQL calls until then`, and one when it ends, after the first call that works or a read that finds points left, `factory: GitHub's GraphQL limit for docs-bot has reset`. Other logins carry on. The project's passes fail while it lasts, and once three have failed in a row it shows `Idle: … GitHub's GraphQL limit for docs-bot is spent until Sat 28 Nov, 21:33`, in your browser's time zone.

## Stop a run

On a live run at its building step, gating or not, right-click its card, or press and hold it on a touch screen, and pick **Stop**, or click **Stop** in its peek. The **Stop this run** dialog names the run. Click **Stop**, and it asks `Stop run #12? It goes stuck on the holder's next pass.` Click **Stop the run** to confirm, or **Cancel**. The factory marks the run stuck on its next pass, so it does not stop that second. Once Foundry takes the stop, a **Stop pending** tag replaces the button, with the answer beside it. If Foundry refuses, the reason shows instead, for example when the run is not building any more.

## A run on the board

A factory run is one card on the Flow board, headed by its project's face, a **#N** link to its issue, then **PR #N** once its pull request is open (see [Reading a card](board.md#reading-a-card)), and its machine. Its build workspace and its gate workspace share the card. While the run is live, its card sits in the column of its step, **Building**, **Gate** or **Ready for merge**, since the factory tends its sessions. A held-up (stuck or needs-info) run's card is in **Need you**, with the reason, a **Changes** button that opens its workspace's changes when the workspace is on this fleet, **Retry** when it can be retried, and **Resume** when its build session can carry on (see [Retry or Resume](#retry-or-resume)). [Reading a card](board.md#reading-a-card), [The columns](board.md#the-columns) and [Session states](sessions.md#session-states) have the detail.

## When a run needs you

A run that is held up, a factory that cannot work, a run whose gate could not run, and an issue under another claim each show as a card in **Need you** on the Flow board (see [When something needs you](board.md#when-something-needs-you)). A held-up run's card shows its issue and the reason. **Changes** opens its workspace's changes when the workspace is here. A stuck run's **Retry** moves its issue from `factory:stuck` back to `factory:ready`; it shows only when the factory marks the run retryable, which a run that stopped on its issue text or its approval is not, and not while the Director's question about the run is open. Its **Resume** continues the build session it stopped in (see [Retry or Resume](#retry-or-resume)). A card with a retry draft from the Director has the draft's **Retry** in its place, which also posts the Director's reason on the issue through the project's own GitHub connection; after **Leave**, the card's own **Retry** is back. **Factory idle** and **Foreign claim** cards have **Open Settings**, which opens Settings → Factory.

- **Run stuck**. What to do depends on why it stopped. If it passed its time limit, check how far its branch got, then click **Resume** to continue the same session, or **Retry**, or move the issue to `factory:ready` without editing the issue text. After either of those two, a fresh session carries on from that branch. If its build session's model request failed, read the API error in the factory's last comment on the issue. A server error was already retried 12 times over about 6 hours before the run stopped. Once its cause has cleared, click **Resume** to continue the same session, or **Retry**, or move the issue to `factory:ready` without editing the issue text. After either of those two, a fresh session continues from the run's branch. If its session stopped to wait for a person, read the factory's last comment on the issue, then click **Resume** and give the answer in its message, or answer it there as an instructor, which [resumes the session](#retry-or-resume) too. Or fix the cause and move the issue out of `factory:stuck`. If the Director asked a question about a review finding, answer it on the card, as [Answer the Director's question](#answer-the-directors-question) says. If a council review stopped it with findings still open, settle the ones that need no fix, as [Settle a council finding](#settle-a-council-finding) describes. For any other reason, read the factory's last comment on the issue, fix the cause, then move the issue out of `factory:stuck`.
- **Run needs info**. The run asked questions on its issue. Answer them in a comment there or edit the issue, then set `factory:ready`.
- **Gate could not run**. A gate of the run could not run at all. The card says the gate could not run and names the step that failed, such as "the gate could not run because the review round could not build the diff to review (exit 3)", how many times it failed, and when the factory tries again: on the next pass, or in so many passes. It has **Open** when the card has a terminal. Check that a machine holding the project's GitHub login is online, has free disk and can fetch the repo. The factory tries the gate again after 1, 2, 4 and 8 passes.
- **Foreign claim**. An issue in a factory label carries a claim that is not Foundry's. Foundry leaves it alone. Let whatever claimed it finish, or move the issue out of that label.
- **Factory idle**. A project's factory that is on but not working says so on the project's section in Settings → Factory: "Idle: …" with the reason, or "Idle: this coordinator holds no token for" the login. With no token for the login, run `foundryd secret set github:<login>` on the machine. The card says what happened and what to do, with that command when there is one. When the reason is a `factory:` label that cannot be made, runs and merges go on and only new claims wait, as [What each project shows](#what-each-project-shows) says. "Idle here: X holds the lease" alone is not a fault: another machine runs the factory, as above. When that machine has sent no word for 10 minutes, the card says so and what to check.

These clear themselves once the cause is gone. **Dismiss** hides a run that is stuck or needs info for this one time: when the run is held up again later, that is a new card, and it shows. It hides any other alert here until you **Restore** it. See [Dismiss a card](board.md#dismiss-a-card).

With `limits.stuck_rounds` set above 0, an issue whose runs have ended stuck that many times within `stuck_window_hours` (default 24) is not claimed. It keeps `factory:ready` and waits in **Up next** with a `held:` reason that gives the count and either `eligible from` a UTC time or `does not age out under the present settings`. It becomes eligible for ordinary claiming once enough of them age out. Setting `factory:ready` does not release it.

While an issue is held, the factory comments on it once for its newest stuck attempt. A later hold, after a new stuck ending, gets a comment of its own. The comment lists each ending it counts by attempt and time, and says when the issue can be claimed again or that it does not age out. It also names five ways to act sooner. You can close the issue, take the work over by hand, set `stuck_rounds` to 0, raise it past the count, or shorten `stuck_window_hours`.

### Retry or Resume

A stuck run can offer either button, both or neither. They sit side by side on its card, in the card's peek and on the stuck build session's own page.

- **Retry** starts a fresh session. It moves the issue from `factory:stuck` back to `factory:ready`, and the next attempt carries on from the run's branch without the earlier conversation.
- **Resume** continues the same Claude conversation, in the run's own workspace, as the run's next attempt. It shows while the build session's conversation is recorded, the run's approval is recorded, and the factory either marks the run retryable or gives no reason why it can't be. The factory refuses a resume once the session ended more than 7 days ago. The button is usually gone by then, but it stays while the session's exited terminal has not been cleared, and pressing it shows the refusal.

**Resume** opens a box, **Message for the resumed session**. Use it to answer what the session asked or to say what changed, or leave it empty. **Resume now** sends it and **Cancel** closes the box. The card then says "Resume asked. The factory takes it up on its next pass." While the session starts, the button reads **Resuming…**, and once the session is up the card moves to **Building**.

If the factory refuses, its reason shows under the box and your message stays in it. When the reason is that no slot is free or the session's machine is offline or paused, try again later. A machine with **Max sessions** 0 counts as paused. A machine at its session, load or disk limits does not stop a resume you ask for. If the resume fails after the factory took it up, the card's reason says why.

An instructor's comment on the stuck issue resumes the run too, with the comment as the message. The factory looks for one each time it checks pull requests for feedback, every 10 minutes by default, and takes the oldest comment written since the run stopped that it has not used. The comment waits while no run slot is free, while the session's machine is offline or paused, and while claims are paused. If the factory cannot resume the run for another reason, it says why once in a comment on the issue. An issue held by `limits.stuck_rounds` is not resumed this way, though **Resume** still works on it. A comment resumes nothing when the build session's conversation is not recorded, or while the Director's question about the run is open.

When a run offers neither button, read the factory's last comment on the issue, fix the cause, then move the issue to `factory:ready`.

### Answer the Director's question

When the Director cannot tell whether a disputed review finding needs a change, and the council's members do not agree, choose to leave it to you or cannot be asked, the run is stuck and the Director asks a person. Answer on the run's card in **Need you**, in its peek or in **One by one**: the same question is in all three.

1. Read the question. Above it are the finding and its file, the Director's reasoning, which ends with why the council did not decide and each member's choice and reason, and the build session's objection. **Pull request #N** opens the pull request, and **Show the session's report** opens the session's last message.
2. Click the choice that is right. If none is, click **Other**, write your answer, and say whether it settles the finding or sends it back to be fixed. A choice that sends the finding back may ask you for the instruction.
3. Do the same for each question, then click **Continue**. It stays disabled until every question has an answer.

**Continue** stores your answer, posts it on the pull request as the project's **Director** login, or through the project's own GitHub connection when that is blank, and sets the issue back to `factory:ready`. A finding you settled is not raised again, and an instruction reaches the next build session.

- If the post or the last step fails, the card says which. Click **Retry**: it goes on from there, does not ask you again and posts nothing twice.
- If somebody else answered first, the card says so, and nothing more is posted.
- If Foundry cannot post, because the project's **Director** login is refused or its token is not set, or because that login is blank and either the project's own connection cannot post or no machine that can review its pull requests takes the Director's settles, the card says why and gives the lines to paste instead.
- If the card cannot read the question, for example while the acting coordinator runs an older Foundry, it says so and shows what the Director asked. The factory's comment on the issue gives the lines to paste.
- If the factory is off, no machine is known to coordinate, or the run no longer waits for an answer, the card shows only that reason and **Read it again**.
- The card's own **Retry** is not there while a question is open. **Resume** still is: it continues the build session without an answer. The session's own page has no **Retry** then either, and links the card.

You can also answer on GitHub alone. The factory's comment on the issue opens with the question, lists two to four choices, links the pull request, and gives one line to paste for each choice.

1. Copy the line for your choice into a comment on the pull request, not on the issue. `settle f1: <reason>` closes the finding with no change. `fix f1: <instruction>` sends the pull request back to a build session with your instruction. You can change the words after the colon, but keep the answer on one line.
2. If the comment asks more than one question, paste one line for each.
3. Set the issue back to `factory:ready`.

On GitHub, only an instructor's comment answers. The newest answer to a finding counts, whether it was pasted or given on the board. If the issue goes to `factory:ready` with a question still open, no run starts: the label goes back to `factory:stuck`, and the factory comments once to say which question is open.

Findings the Director was sure about are listed under the question as already decided. They are applied once you have answered: the factory posts the ones that need no change on the pull request as the project's **Director** login, or through the project's own connection when that is blank, for your decision, and gives the others to the build session to fix. If someone pushed to the pull request after the Director ruled, the ones that need no change are not posted, and the next review can raise them again.

A comment on the issue does not answer, and does not resume the run while the question is open.

Answering does not edit the issue. To change what the issue asks for, edit the issue.

### The Director

The Director answers for you when a run stopped with questions. A read-only session reads the issue, its instructors' comments and the repo, and drafts the answer the issue's owners would give. It is off until you set **Run needs info** to **Draft** in Settings → Director.

- A **draft** is that answer, shown on the run's card in **Need you**. Nothing is posted on the issue until a person sends it, or asks the Director to act and it answers the run.
- **Left for you** means the Director chose not to answer, or may not take this stop, such as when it already answered the issue as many times as **Answers per issue** allows. The card gives the reason, and you answer on the issue as before.
- A person sends each answer from its card. When you ask the Director to act, it may answer the run itself: it posts the draft, or its own text, without showing it to you first. Sending posts it on the issue through the connection the project's own comments use, its GitHub App where the App is installed on the repo, else its login, and sets `factory:ready`, so the next run reads it.
- A retry for a run stuck on a fault that is not its own is drafted the same way when **Stuck on a fault that is not the run's** is **Draft**. With **Send**, the Director posts the retry itself, with the line "No person sent this.", and sets `factory:ready` with no person. It sends only a retry first drafted under **Send**. A retry for a check that is failing on the default branch too is held, and its card reads `DIRECTOR · RETRY HELD`, until every check it names passes on the default branch's head. Turning **Run the Director** off stops it: nothing is posted and no label is moved while it is off.

You can also ask the Director to act. Write to it on the Director page (`/director`), such as "unblock all stuck issues", and its reply can do the work. It retries, resumes, answers and stops through the same buttons the cards have. It labels, comments on and closes issues itself, because no card has a button for these:

- It retries, resumes or stops a run, answers a run that needs info or an open Director's question, and sets `factory:ready` or `factory:proposed` on an open issue with no live run. It can answer a run that needs info only while the run's card has an open draft, which needs **Run needs info** set to **Draft**. It sets `factory:ready` only when the issue's text is as an instructor approved it. When it is not, read the issue and add the label on GitHub yourself.
- It comments on an issue to change what its build does. The comment is posted through the project's own GitHub connection and says that the Director wrote it for a person's message. A live build gets the text when its session is next idle, and a later attempt gets it when it starts. The issue's text and an instructor's comment win over it: where they conflict, the build stops and asks. A comment does not resume a stuck run, so ask for a retry too. When the issue's pull request is already open, the factory reads the comment at its next look for feedback, every 10 minutes unless you change **Check PRs for feedback every** in Settings → Factory, and starts one more round with it. The pull request is out of the merge queue from then until that round passes. Until the comment is read it stops nothing, so the pull request can merge first: to be sure, set the project's merge queue to `When I press`, or put `queue:out` on the pull request.
- It closes an issue as a duplicate of another, as replaced by another, or as not needed. It posts the reason as a comment and then closes the issue as not planned. It checks that the other issue or pull request exists. It refuses while a run of the issue is live or its pull request is open: stop the run, or close the pull request yourself, and ask again. The line under the reply names the open issues that were blocked by the closed one, because closing it releases them.
- It sends a message to any live agent session, a factory's or your own, on any machine, such as "ask the session on foundry if it still needs the branch". The text arrives marked `From the Director, for a person's message`. A session that is working gets it when it is next idle, and one with text you have typed and not sent gets it after you send that text. Lines you have queued in it are taken first. The message stops waiting for them once the session has been idle for 10 seconds. When the agent takes several of them as one prompt and a slash command was queued behind them, the message can wait for one or more further prompts. A queued line with a `/` in it, such as a file path, or one recalled from history, is not dropped after those 10 seconds: when the agent takes several lines as one prompt, the message waits for at least one more prompt for each such line left over. After a slash command such as `/help`, the session gets it only once it has taken a prompt entered after that command, or after `/clear` or `/resume` in an agent that reports them (Antigravity does not). After an update from a Foundry that did not track typing, or whenever Foundry cannot tell if a line is half typed, a session gets a message only once a line typed in it after that has been taken as a prompt. After 30 minutes it is dropped and shown as `Refused` with the reason. When you ask for the answer, the session's next turn shows under the action, with any secret Foundry knows hidden. A setup terminal, a plain shell, a review, council, ruling or Release Manager session, and the Director's own sessions never get one.
- It passes a note of up to 500 characters to a project's merge queue, such as "ask the queue to take #2211 first". The Release Manager reads the note in its next request, may change its order, and its reply shows under the action's line. A note never merges a pull request and never adds one, removes one or lifts a hold. With the project's merge queue off, or **Release Manager orders the queue** off, the note is refused with that reason. It is refused too while the factory, the project or the machine that runs the queue is paused, and when the Release Manager could not be asked within 8 minutes.
- It never merges, changes a setting or settles a review finding.
- Each action is a line under the reply, with a link to the issue, the run or the terminal of the session it messaged, and its result: `Doing`, `Done`, `Refused` with the reason, or `Not known` when Foundry could not tell whether it was done, when the Release Manager did not reply to a note, when answers were posted and the run is not known to have resumed, or when a message was sent and its answer cannot be given: the session ended first, gave none in 24 hours, or took another prompt before it answered. After a refusal the Director writes once more to say what is left for you.
- When it is unsure about a run or an issue it does not guess. It asks the council's [voting members](settings.md#council): a question, two to four choices, and the issues or runs it is about, at most ten. Each member runs in a read-only session with no GitHub token, answers alone, then reads the others' answers and answers again. When every member's last answer is the same choice, the Director carries it out, on those issues and runs only. A decision that alters a build is also posted as a comment on its issue, and an instructor's comment changes it. It asks them about a disputed review finding it is unsure about too, and there a shared answer is the ruling.
- The question comes to you instead, with each member's choice and reason, when the members do not all agree or one says a person should choose. It also comes to you, with the reason, when there are fewer than two members on different models, no machine can run them, a listed machine runs an older Foundry, no machine or account came free in 60 minutes, or the members did not finish within 60 minutes of a machine being given the question. So does anything only you can know or do, and any change to an acceptance criterion.
- The question and the votes show under the reply. The council takes one question at a time, at most three for each message, and pull request reviews go first. You can keep writing to the Director while it waits.
- It does the first 20 actions of a message, and the page says how many are left.
- While **Run the Director** is off it still answers, and every action is refused with "The Director is paused."

To set it up, once every fleet machine runs a Foundry that has the Director, set the modes in Settings → Director. None of its work needs a second GitHub account: answers, retries and rulings on review-gate findings all post through the project's own connection. To have rulings post under an account of their own, create a director login, make it a dedicated account that is no person's, give it write access to the repo, set its token with `foundryd secret set github:<login>` on every machine that can coordinate, and name it in Settings → Projects.

You can also ask the Director about the factory on its own page, **Director** in the top bar. It can answer about:

- every held-up run, with the whole reason it stopped and its session's last message
- each open issue with a `factory:` label: its title, labels, blockers, body and comments
- every live session: its project, machine, task, state and last message
- each merge queue: its order, what is being tested, and what is held and why

It reads an issue's text only while an instructor's approval of that text holds. For any other issue it is told only the number, the author and `not approved`. It is given a comment only when an instructor or the factory itself wrote it. It sees no source code and no terminal's screen. A message on this page can also ask it to act, as listed above.

When the Director's session runs on a machine with an older Foundry, it is not given these. Updating Foundry on that machine gives them.

[When something needs you](board.md#when-something-needs-you) shows the card and its buttons, and [Director](settings.md#director) the settings.
