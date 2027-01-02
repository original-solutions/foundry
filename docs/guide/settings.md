# Settings

Settings holds what you can change in Foundry, in one place. Some settings belong to the whole fleet, such as a machine's limits or the factory's model, and every machine sees the change. Others belong to the browser you have open, such as the theme, and change nothing for anyone else.

No session Foundry starts in a terminal credits the agent in commits or pull requests, whether you, a schedule or the factory started it. A headless factory run on [Vims](factory.md#runs-on-vims) has no terminal, and its commits and pull requests still credit the agent. There is no setting for this.

![Settings open on Factory: the categories on the left with a line of values under each, and the factory's settings on the right](images/settings-overview.png)

## Open Settings

- Click **Settings** in the top bar, on every page, or in the bottom bar on a phone.
- Press `Cmd+,` on a Mac, `Ctrl+,` elsewhere. It does nothing while you type in a field or in the terminal.
- In the jump palette, pick **Settings**, or **Settings: Machines** and so on to open one category.
- In the jump palette, type what you want to change, such as `look for issues`, `max sessions` or `desktop`. A setting whose name matches is listed under **Settings** with its page and its value now. One found only by its page, its help text or its value is listed under **More settings**, after the terminals. Pick one and its page opens at that field, scrolled into view, with the field focused and its row lit for a moment. The Theme entry opens **This browser** at **Theme**.

Some links open one category or page directly. While a release or an agent CLI update waits, **Settings** in the top bar carries a dot and opens **Machines**. **Settings** on a machine's card in the machines view opens that machine's page. On the Flow board, **Open Settings** on a **Factory idle** or **Foreign claim** card opens **Factory**.

Settings takes the place of the Flow board, under the top bar. **Flow** or the Foundry mark in the top bar takes you back. On a phone, **Flow** is in the bottom bar.

## The categories

The list on the left is grouped by what you come to do:

- **Operations**: **Factory**, **Projects**, **Schedules** and **Machines**.
- **Intelligence**: **AI accounts**, **Skills**, **Director** and **Council**.
- **Review Gates**: **Review Gate**, **Council Review Gate**.
- **Integrations**: **Credentials** and **Vims**.
- **Personal**: **This browser** and **Labs**.

Each group has its own icon and colour, and the category you have open is marked in its group's colour.

A change under any group but **Personal** applies to every machine. A change on **This browser** stays in this browser. **When nobody is watching**, a page you open from there, applies to every machine and browser.

Under each category, a line shows its current values, so you can check a setting without opening its page:

- **Factory**: the model, the effort and the limits, such as `opus · high · 3 runs · 2 gates`.
- **Projects**: `3 projects`, or `3 projects · 1 stopped` while the factory is stopped on one.
- **Schedules**: how many repeat each way and the next run, such as `2 daily · 1 weekly · next 09:00 tomorrow`, or `None`.
- **Machines**: `3 machines`, adding `· Vims` while a Vims login is set.
- **AI accounts**: the providers in use, such as `Claude · Codex`, or `None`.
- **Skills**: `12 skills`, or `None`.
- **Director**: `running`, or `off` while it is paused.
- **Council**: how many voting members it has, such as `2 voting members`, or `Setup required` with none.
- **Review Gate**: how many personas are on, such as `10 of 11 personas`.
- **Council Review Gate**: `Off · requires Council` while the council has no voting members, `Off · optional` once it has, and `Shadow · 3 seats · 3 lenses` while the gate advises.
- **Credentials**: always `Services and tokens`.
- **Vims**: its limit, such as `8 vCPU`, adding `· relay` while the relay is on.
- **This browser**: `notifications · dark · keys`, naming the theme you chose, or `notifications off · dark · keys` with all three notifications off.
- **Labs**: always `Experimental features`.

A badge beside a category's name says something there wants a look:

- **Factory**: a count such as `2 to do`, while its [Status](factory.md#what-each-project-shows) has something for you to do.
- **Projects**: how many are stopped.
- **Schedules**: how many are `paused`.
- **Machines**: how many are `offline`, `paused` or have an `update ready`. With more than one kind, each badge shows only its count. Hold the pointer over it to read which it is.
- **AI accounts**: how many are `at limit`.
- **Skills**: how many new lessons wait, such as `2 new`.
- **This browser**: `no webhook`, when you have set up **When nobody is watching** and no machine holds a webhook.

Every page opens the same way: its name, one line on what it holds, and its add button at the top right where it has one (**Add project**, **Add schedule**, **Add machine**, **Add account**, **Add member**). A page's parts sit under small headings with a rule beneath, such as **Release** and **Credentials** on **Machines**. On a phone, **Machines** has no such line, and its **Add machine** is beside **All machines**.

On a narrow screen the list is not beside the page. Tap **‹ Settings** above the page: a dialog shows the whole list as on a wide screen, and one tap opens any category. A machine's page, an open project, its Workflow page and **When nobody is watching** go back to the page they belong to, such as **‹ All machines**. There, tap the sliders icon at the right to see the whole list.

## Save your changes

Foundry does not send a fleet setting as you type. Each edit goes into a bar at the foot of the page, as old → new, such as `3 changes · Max sessions none → 3 · Max load per core none → 1.5 · Min free disk (GB) none → 10`. The row you changed is marked at its left edge. Click **Save 3 changes** to send them all, or **Discard** to drop them. If Foundry refuses a change, the reason shows beside it, or beside Save, and the change stays in the bar.

A field you have not touched follows the fleet's settings as they change. If someone else changes a field you are editing, its row says so and gives the new value, and Save reads **Look again**. Press it, check the row, then press Save. On **Review Gate** the row only says that it changed: your save replaces the other person's text, and **Discard** drops all your edits and shows it. Copy your text first if you want to merge the two.

If you try to leave the page, or close the tab, with changes not saved, Foundry asks first: `You have unsaved changes. Leave and lose them?`

Each field on **Director** ends its help with its default, such as `Default: Factory's model, sonnet`. Under a field whose value differs from its default, **Use default** puts the default back, through the bar.

While the acting coordinator runs a Foundry too old for a kind of setting, the fields of that kind are disabled, with the reason under them, such as `A Director setting can be edited once the acting coordinator speaks protocol 30`. This applies to **Factory**, **Director** and its learnings, **Review Gate**, **Council**, **Council Review Gate**, **Projects**, **Schedules**, the lessons under **Skills**, **AI accounts**, **Vims**, the limits for **All machines** and a machine's **Take new work** switch under **Machines**, and **When nobody is watching**.

This browser's settings save the moment you change them. So does a move in the coordinator order under **Machines**, the Director's **Run the Director** switch, a machine's **Take new work** switch, the council's voting members (on a phone, when you press **Add member**, **Save member** or **Remove member** in the member's dialog), **Off** and **Advises** and the lenses on **Council Review Gate**, and everything on **AI accounts**. A machine's name and limits, the factory's settings, the Director's kinds and its three limits, the Review Gate's switches and prompts, each project's factory settings, Vims's settings and what **When nobody is watching** sends all go through the bar. The review seats on **Council Review Gate** wait in a panel of their own on that page, with its own **Save** and **Discard**.

## Factory

The page opens with a **Claiming new issues** banner: green while the **Claim new issues** switch in it is on, plain while it is off. Under it are the settings every project's factory runs with: **Model**, **Effort**, **Runs at once** and **Gates at once** under **Runs**, **Hold back** under **When the model pool is spent**, and **Look for issues every** and **Check PRs for feedback every** under **Timing**, and **Build agent** in a part of its own. **Related settings** links to the projects' own values, to each machine's limits and to [Review Gate](#review-gate). [Settings for the whole fleet](factory.md#settings-for-the-whole-fleet) says what each one does. **Status**, below the settings, says what each project's factory is doing and what it needs from you: see [What each project shows](factory.md#what-each-project-shows).

**Model** and **Effort** are what a Claude build and every review and gate session start with, unless the project sets [its own](#projects). Builds set to Codex start with the Codex model and effort set under **Build agent**, whatever the project: see [Run builds on Codex](#run-builds-on-codex). Pick the model from the list, or type another under **Custom model…**, and the effort from `low`, `medium`, `high`, `xhigh` and `max`. The list has the aliases `opus`, `sonnet`, `haiku` and `fable`, then the two newest versions of each by full id, such as `claude-opus-5-5`. An alias follows the newest version; an id stays on that version. The Director always uses `fable`, at this effort, except that its rulings and drafted answers for a project with its own effort use that one. A session you start from **New session** does not use these, and neither does a task you write in the Composer: they take the defaults in [AI accounts](#ai-accounts).

The banner follows the **Claim new issues** switch as you press it, and the change waits in the bar like any other. Each number has **−** and **+** beside it, so on a phone you can step it without typing. Under **Runs at once** and **Gates at once**, you see how many are going now. Look for issues is set in seconds and feedback in minutes. The **Right now** panel counts the slots in use and the runs building, in their gate and waiting. Its slots are **Runs at once**, or the sessions your online machines may hold when that is fewer. A paused or offline machine, and Vims, add only the runs they still hold. If you lower a machine's limit under the runs it holds, it counts all of them until they end. The total stays **Runs at once** while a project has **Overflow to Vims** on, or while an online machine that is not paused has no session limit.

**Hold back** is a choice of **Nothing**, the default, or **Issues without priority:high**. With the second, the factory claims no issue without the `priority:high` label while the gateway reads every account cooling down, or none enabled, and claims those issues once that reading clears. A gateway it cannot read holds nothing back. It saves through the bar with the other factory settings. While the acting coordinator runs an older Foundry that cannot carry it, a change to it is refused, and the reason shows beside **Save**.

### Run builds on Codex

**Build agent** sets what a build runs on: **Claude** or **Codex**. Review and gate sessions stay on Claude.

- A build on **Codex** needs a **Codex model** and a **Codex effort**: a save without one is refused with `Choose a Codex model and an effort for builds.`
- It runs on your first Codex account under [AI accounts](#ai-accounts), whether that is a ChatGPT plan, an OpenAI API key or an endpoint.
- It runs on a Linux machine only. A Mac takes no Codex build.

Update every machine in the fleet before you set builds to Codex. Until then Foundry refuses the save and names the machine that is in the way, such as `studio runs an older Foundry, which cannot run Codex. Update it, or remove it from the fleet, then try again.` You can always set builds back to Claude.

A ChatGPT plan needs one thing more. It pays for a build only on a machine whose Foundry supports that, and Foundry does not refuse the save for it. While a plan is the account that would pay, an older machine is passed over, and the build waits when no other machine can take it. An older machine still takes work that an API key or an endpoint pays for.

## Director

The Director drafts the answer to a run that stopped for you, and rules on review findings a build session disputes. A disputed council finding goes to you: the Director rules on review-gate findings only. You send, edit or leave each draft, unless **Stuck on a fault that is not the run's** is set to **Send**, when the Director sends its retries itself, or you ask the Director to act and it answers the run itself. [The Director](../specs/director.md) says what it does.

**Run the Director** is a switch at the top. It is on while the Director works, and reads **Running**. Turn it off to pause the Director: it then reads an amber **Paused**. It saves the moment you press it, not through the bar. While it is off, drafts stay, nothing is sent, no label is moved and no ruling is asked. A retry held under **Send** when the switch is turned off, or when **Stuck** leaves **Send**, becomes a drafted retry that a person sends or leaves. If the save fails, the switch goes back and the reason shows beside it.

Under **What it may answer**, each kind of stop has its own choice: **Run needs info**, when the run asked questions before building, and **Stuck on a fault that is not the run's**, when a server error from the model or a required check that is red on `main` too stopped it, and **Disputed finding**, when a build session disputes a review finding. **Run needs info** offers **Off** and **Draft**, and **Stuck on a fault that is not the run's** offers **Off**, **Draft** and **Send**, under the line "Each kind of stop earns its own trust. Draft shows you the answer first. Send retries without you." With **Draft**, the Director drafts a retry for such a stuck run, and a person sends or leaves it from the card. With **Send**, the Director posts the retry on the issue through the project's own GitHub connection, with the line "No person sent this.", and sets the issue back to `factory:ready` with no person, through the same checks as a person's **Retry**. Only a retry first drafted while **Stuck** was **Send** is sent this way: choosing **Send** later, or turning **Run the Director** back on, never sends a draft already waiting. A retry for a check that is failing on the default branch too is held until every check it names passes on the default branch's head, and its card reads `DIRECTOR · RETRY HELD` until then; a retry for a server error is sent at once. **Run needs info** has no **Send**: a save that asks for it is refused. **Disputed finding** offers **Off**, the default, and **Rule**: with **Rule**, the Director rules on each disputed finding with no person, as wrong, stands or unsure. It is the only way to turn rulings on; the `factory.arbiter` key in `.dw/config.yml` does not.

With more than one project, a **Project** select under the switch picks the project whose learnings and counts the page shows. With one project, that project is chosen. A project you removed that still holds learnings stays in the select, marked `(removed)`: its learnings can be discarded but not added to or edited.

Beside **Run needs info** and **Stuck on a fault that is not the run's**, a line such as `14 of last 20 sent unchanged` says how far you have trusted the chosen project's drafts of that kind, with a thin bar filled to the same share. It counts the last 20 drafts of that kind you decided, newest first: a draft you sent as written, sent after editing, or left counts as decided, and only one sent as written counts as unchanged. A draft the Director sent because you asked it to act counts as one you sent: unchanged when it was sent as written, edited when the Director used its own text. A retry the Director sent itself under **Send**, or a draft nobody has decided, is not counted. The count never disables **Send**: with none of 20 sent unchanged, **Send** can still be chosen and saved. With fewer than 20 decided, the line counts those there are, and with none it reads `no drafts decided yet` and shows no bar. The count is worked out from the Director's records each time the page loads, and nothing stores it. It locks nothing: every mode can be chosen and saved whatever it reads.

Under **Learnings**, the chosen project's learnings are listed, highest number first. A learning is a short rule you write for the Director, from 1 to 500 characters. Each Director session for the project is given the project's learnings, and an answer that rests on one cites it by number. Only a person writes a learning: no session, run or factory step adds or changes one. A learning never overrides an issue: where a learning and the issue's text or an instructor's comment disagree, the issue wins and the Director leaves the stop to you. **Add a learning** opens a field with **Save** and **Cancel**. **Edit** turns a row into the same field, and **Discard** asks once before it deletes. Each saves at once, not through the bar. A number is never given to another learning, even after its learning is discarded, and a draft keeps the text of each learning it cited, so a later edit or discard does not change what a past draft says it used. The list shows the 20 highest numbers, and **N more** shows the rest.

Under **Limits**, **Answers per issue** is a number from 1 to 5, with **−** and **+** after it. A run that stops again after the Director answered that many times goes to you. **Compact at** is a number of tokens from 50000 to 500000, 150000 by default: the size at which the Director's conversation is built again from its records. **Days kept** is a number of days from 1 to 14, 7 by default: events older than that are summarised by a hand-off, then discarded. The kinds and the three limits save through the bar.

## Council

The **voting members** are who votes when a question is put to the council. The seats that review pull requests are another list, on [Council Review Gate](#council-review-gate). Changing one list does not change the other.

The Director puts a question to the members when it is unsure what to do (see [the Director](factory.md#the-director)). The page reads `Ready for questions` once nothing is missing.

### Voting members

The list starts empty. Click **Add member** and choose:

- **Agent & connected account**: the agent the member runs on, and the account it uses. An agent named with no account, such as `Claude`, uses whichever account Foundry finds on the machine. **AI accounts** in the dialog takes you to the page where you [connect another](#ai-accounts).
- **Model**: for Claude, the models Foundry knows, or another typed under **Custom model…**, whatever the account. For Codex or Grok, the models your machines report. Once you name an account, only the ones its own machines report are listed. An agent with no reported models takes a name you type.
- **Effort**: a Claude member may leave its model and effort to **Factory**. A Codex or Grok member needs both, and is refused without them: `Choose a Codex model and an effort for this member.` A Codex member runs on any Codex account you connect: a ChatGPT plan, an OpenAI API key or an endpoint. On a ChatGPT plan it can answer only on a machine whose Foundry supports that, so update an older one first.

Each member is a row you can change in place, and the trash can at the end of the row removes it. A change made in the row saves the moment you make it, not through the bar. A Codex or Grok row that still lacks a model or an effort waits, unsaved, until you choose both. Changing a member's agent clears its model and effort.

On a phone, tap a member to open **Edit member**. What you change there is saved only when you press **Save member**; **Cancel**, or closing the dialog, drops it. **Remove member** removes the member at once.

The council can answer once it has at least two members on different models, and one machine can run all of them. Until then the page says what is missing and names the agent or account, such as `The council cannot answer questions: it needs at least two members on different models.` or `The council cannot answer questions: one@example.com is not signed in.` You can save a list that is not ready yet.

**Newest decision** shows the last question the council decided: the question, each member's model, choice and reason, and the result. If it has decided none, the last question it was asked stands there. Before the first question, **Example vote** shows what an answer will look like. It is not a real question. After you add or change a member, `Claude will vote on the next question sent to Council.` stands in its place until you remove a member or open the page again.

**Past votes** lists every question the members voted on, the newest first: the date and time it was asked, in your time zone, the question, and what each member chose. A member that left the choice to you shows `The person`. Each member keeps the agent and model it had when it voted, also after you change or remove it. The section shows once there is a vote.

At the end of the page, a line says whether **Council Review Gate** is off, advises or decides, and names each project whose own setting differs, such as `On shop it advises.` **Shadow review settings** beside it opens [Council Review Gate](#council-review-gate), where you change it.

## Review Gate

The page holds the personas of Foundry's built-in review, for every project. Each persona reads a pull request with its own question, and all of them run at the same time.

**Built-in review** chooses who reviews: Foundry itself, or the review-gate checkout on each machine. It starts off, and while it is off, what you set here changes no review. While a machine in the fleet runs a Foundry too old for it, or one Foundry has not heard from, it cannot be turned on, and the line under it names that machine.

When the council decides for a project, this gate does not review it. **Replaced by Council** names those projects and links to each. With none, the panel is not there.

Under **Personas**, each row has the persona's name, its question and a switch. Ten of the eleven start on, and **Test integrity** starts off. Click a row to open its prompt and change it. The question in the row is the first bold line of the prompt, or its first line when none is bold.

**Shared rules** and **Checker** are at the foot of the page. Every persona gets the shared rules after its own prompt. The checker joins duplicate findings and drops the ones it can show are wrong. Every review depends on these two texts, and an edit can let bad changes merge or stop reviews from finishing.

A text that differs from its default is marked **Edited**. **Reset to default** puts the default back in the box. Switches, edits and resets save through the bar.

A refused save keeps what you typed and says why:

- `Keep at least one persona on.`
- `This needs a prompt.`
- `A prompt can be 16 KB at most.`

Update every machine in the fleet before you change anything here. Foundry refuses a save while a machine is too old for it, and names the machine.

## Council Review Gate

The council can review each pull request beside Review Gate. This page sets what the council does for every project, and the seats and lenses it reviews with. While it advises, Review Gate still decides whether a pull request passes. While it decides, it is the only gate.

### Turn the gate on

The gate starts **Off**. **Advises** lets the council review beside Review Gate, and its findings never send a pull request back. Both save at once, as the default of every project.

It can be turned on only while the council can answer and one of your machines can run every seat. Until then the page says what is missing. With no voting members it reads **Set up Council first**, and **Set up Council** opens [Council](#council). You can always choose **Off**.

### Make the council the only gate

Choose **Advises** first and compare the two for a while. Then choose **Decides**. Foundry asks you to confirm, and saves nothing until you do. It names each project that changes and lists the pull requests that stay with Review Gate there:

- those it passed, which can still merge on that pass;
- those with an open finding, which go back to it;
- those it is checking or reviewing now, which finish with it.

Every other pull request gets its next review from the council alone. A council finding sends the pull request back.

**Decides** is never a default. On this page it changes each project the council advises on, as that project's own value. A project the council cannot decide for stays as it is: one whose `.dw/config.yml` sets `review` or cannot be read, and one with no review. To change one project, use **Council review** in [Projects](#projects).

While the council decides for a project, the page says **Council is the only gate** and names it. A project whose `.dw/config.yml` has since set `review` to something else, or turned its review off, follows its file, so the page does not name it. To go back, set **Council review** to **Off** or **Advises** in Projects. A change on this page does not reach a project with a value of its own.

A gate that is on stays on when something it needs goes missing. The page then says so, with the account or agent that is missing:

- `Council cannot answer questions. This gate stays on until you turn it off.`
- `No machine can run these seats, so no review can start.`

**Off** and **Advises** set the default. It reaches each project that reviews its pull requests with `review_gate: true`. Where a project's own value differs from the default, the page names the project, such as `On shop it is off.`, and **Projects** beside it opens **Settings → Projects**, where you open that project. To give one project its own value, use **Council review** in [Projects](#override-a-default-for-one-project).

### Lenses

A lens is what a seat looks for: a name, and the question put to the reviewer. Three are built in:

- **Correctness**: does the change work, and is it tested?
- **Shipping risk**: what breaks if it is wrong, and how hard is it to undo?
- **Intent**: does the change do what the issue asked, and nothing else?

You can open a built-in lens to read its question, but you cannot edit or remove it. **Add lens** adds one of your own, with a name no other lens has: `A lens with this name exists.` A lens with no seat is not used, and the page says so, such as `Security is ready. Assign a seat to include it in pull request reviews.` Open a lens you added to edit its question, or to remove it once no seat uses it. A lens saves at once. The list of lenses is hidden while the seats have changes you have not saved.

### Review seats

Read-only sessions review each pull request on their own, one per seat. There are three seats, one per lens, until you change the list. You can change the seats whether the gate is on or off.

Each row is one seat, with its lens, its agent and account, its model and its effort. Several seats can share one lens, and those are numbered in list order. **Add seat** adds a seat, and the trash can at the end of a row removes it. The last seat cannot be removed. On a phone, tap a seat to change it or remove it.

What you change waits in a panel on the page, which lists each change and holds **Discard** and **Save**. A review that is already running keeps the seats it started with. A review that waits to start takes the seats Settings names when it starts again.

Each seat you add costs its own model calls on every review. There is no upper limit.

Keep a seat on each built-in lens if the factory [merges on its own](factory.md#let-the-factory-merge) where the council decides. Without one, its pull request waits for you. For a project the council decides for, whose merge queue is on `auto`, the page names a built-in lens with no seat: `No seat checks intent. shop can merge without it.`

**Agent & account** sets what a seat runs on. A seat on **Claude**, **Codex** or **Grok** with no account named uses whichever account Foundry finds on the machine. A seat on a named account runs only where that account is signed in. Changing a seat's agent clears its account, its model and its effort. Foundry keeps the model and effort a saved seat last had on Claude, and fills them in again when you move the seat back to Claude.

- A seat on **Claude** with no model or effort of its own uses the **Model** and **Effort** on [Factory](#factory).
- A seat on **Codex** needs a model and an effort: a save without one is refused with `Choose a Codex model and an effort for this seat.` With no account named, it runs on your first Codex account under [AI accounts](#ai-accounts). A named account or the first one can be a ChatGPT plan, an OpenAI API key or an endpoint.
- A seat on **Grok** needs both too: `Choose a Grok model and an effort for this seat.` It runs on a Grok plan. One machine runs every seat of a review, and for a Grok seat that machine needs `grok` 1.0.116 or later, a **Ready** [Grok account](#grok) and, on Linux, `bwrap`. When no machine in the fleet has them, the review could not run: it is tried again after longer and longer waits, and then the run is [stuck with `gate-could-not-run`](factory.md#how-the-council-reviews). When only a machine outside a project's **Allowed machines** has them, the run [waits until an allowed one can take it](#projects). When the machine already chosen for a review loses one of them before its seats start, the review could not run and is tried again in the same way.

Update every machine in the fleet before you set a seat to Codex or Grok. Until then Foundry refuses the save and names the machine that is in the way, such as `studio runs an older Foundry, which cannot run Codex. Update it, or remove it from the fleet, then try again.` You can always set a seat back to Claude.

A ChatGPT plan needs one thing more. It pays for a seat only on a machine whose Foundry supports that, and Foundry does not refuse the save for it. While a plan is the account that would pay, an older machine is passed over for the review, and the review could not run and is tried again when no other machine can take it. An older machine still takes work that an API key or an endpoint pays for.

The same goes for a list that is not one seat per lens: Foundry refuses the save while a machine is too old for it, such as `studio runs an older Foundry, which cannot run a council that is not one seat per lens. Update it, or remove it from the fleet, then try again.` You can always go back to one seat per lens.

The page says when every seat is on one provider, such as `All seats use Claude`, because seats on another may catch what these miss.

## Projects

**Settings → Projects** is where you manage projects. A project is a repo and a name, shared by every machine. Six settings are set once for every project, and any project can override any of them:

- **GitHub login**. The account the project's claims and pull requests act as. The list offers the logins your machines hold a token for. Where the coordinator holds the GitHub App of the repo's owner and the App is installed on the repo, the factory's own GitHub calls go through the App instead. A line in the project's row says which App or login the factory acts as. It shows while **Factory** is on, or **Overflow to Vims** is on for a project whose **Factory** was never turned on, and the project's newest status holds the lease and has a credential; otherwise there is no line. When it acts as a login and the coordinator holds that App but the App is not on the repo, the line also has the link **Install GitHub App ↗**, which opens GitHub's page for installing it. There is no link when the coordinator holds no App for the repo's owner, or while Foundry could not check the App, unless GitHub had already said that the App is not on the repo, as [Which GitHub credential a project uses](factory.md#which-github-credential-a-project-uses) describes. To name stand-ins, for when the coordinator holds no token for the first login, type them in the [Projects dialog](factory.md#turn-a-projects-factory-on).
- **Factory**. **Enabled** or **Disabled**. Enabled, the factory builds the project's labelled issues. Disabling it stops the project from claiming new issues, and runs already going carry on. There is no separate pause.
- **Priority**. **High**, **Normal** or **Low**: the project's share of the fleet beside the others'. A free machine goes to the project furthest below its share, so High takes about twice Normal's share, and Low about half. A machine on an older Foundry that saves the project's setting can put its priority back to Normal, so check it once every machine is updated.
- **Model** and **Effort**. What a new run of the project starts with. The defaults are the ones on [Factory](#factory). Council seats and builds on Codex keep the models set for them, and the Director always uses `fable`.
- **Council review**. **Off**, **Advises** or **Decides**: whether the council reviews the project's pull requests, beside Review Gate or in its place. **Decides** asks you to [confirm](#make-the-council-the-only-gate) before it saves. Its default is set on [Council Review Gate](#council-review-gate), not on this page.

### Set the defaults

The list opens with **Default GitHub login** above it and an **All projects** row that holds **Factory**, **Priority**, **Model** and **Effort**. A change there reaches every project that uses the default, and the bar says how many, such as `All projects priority (3 projects follow) Normal → Low`. A project whose own GitHub login, Factory or Priority equals the new default uses the default from then on. A project's own Model or Effort stays its own until you press **Use default**.

Each project below has one row, with what its factory is doing under its name, such as `1 building, first attempt` or `stopped · .dw/config.yml is missing`. When the factory is on and that file is missing, or has no `factory` key, press **Add config** on the row, or **Create the config** on a narrow screen: Foundry checks the repo and opens New task with the task that writes the file. A ring under a setting means it uses the default, and a chip such as `Low` is the project's own value. A project's own **GitHub login** or **Council review** has no column, so it is named beside the project's name, such as `Council review: Advises`. The list does not read `.dw/config.yml`: it counts and shows the Council review saved here even when that file sets another one, which the project's own page shows. On a phone the projects with a value of their own come first, under **Project overrides**, and the rest are under **Using defaults**. If a project that uses a default cannot take a new one, such as **Enabled** for a repo that is not on GitHub, Foundry refuses the change for every project and names that one. Override the setting on that project too. The override and the new default can go in one save.

Foundry sets the defaults for GitHub login, Factory and Priority about a minute after the fleet is updated. GitHub login and Factory start from what your projects already have. Priority starts at **Normal**, so a project on another priority starts with its own value. Until they are set, they read **Not set yet** and cannot be changed, and each project keeps its own values, which you can still edit. Foundry sets them once there is a project, while every machine in the fleet is online, since one that is offline may already hold them. If a machine is gone for good, remove it in **Settings → Machines**. A new project uses every default, except that while the default is **Enabled**, one that cannot have its factory on starts with its own **Disabled**.

### Override a default for one project

Click a project to open it. The address names the project, so you can link to it. A table shows each setting, its value for all projects and this project's value.

- **Override** gives the project its own value, starting from the default. It keeps that value when the default changes, even while the two are equal.
- **Use default** goes back to the default, and follows it from then on.
- **Reset all to defaults** does the same for all six. It never changes the repo's file. A **Council review** value saved here is counted and cleared even while that file sets another one.

A project whose `.dw/config.yml` has a `review` key takes its reviewer from that file. Its **Council review** row shows the file's value with `Set in .dw/config.yml`, and has no button. A value you saved here before still counts as an override: the row reads, for example, `The Off saved here is not used. Use default clears it.` Press **Use default** on the row to clear only that value.

Foundry reads that file before it lets you change **Council review**, and the row says `Checking .dw/config.yml…` while it does. When it cannot tell what the file says, the row cannot be changed, gives the reason and offers **Try again**:

- `Foundry could not read .dw/config.yml, which may set this.` The daemon's reason follows. A GitHub project, for example, needs a factory login that can read the repo.
- `.dw/config.yml does not load, so Foundry cannot tell whether it sets this.` Fix the file in the repo first.

**Reset all to defaults** waits for the file too when the project has its own **Council review** value.

The links under the table open **GitHub logins**, **Factory settings** and the project's **Workflow** page.

The table's last row is **Build workflow**, the skill a build session of the project runs. It has no value for all projects, so it reads `Set per project` in that column. The list offers `factory-build`, which is what a project runs until you choose another, and the skills the project's machines hold in their skills hub. [Build workflows](build-workflows.md) says what a skill has to do to be one. The **Build** row of the project's Workflow page names the skill, and its **Change** link opens this row.

- A build goes only to a machine that has the skill. The row names the ones that lack it, such as `Not on studio. A build goes only to a machine that has it.` When no machine can take an issue, the issue waits and its card gives the reason, such as `mini: no night-build skill`.
- A gate that runs its checks on a machine, and not in GitHub Actions, still needs `factory-build` there. Once you choose another skill, the row names the machines without it: `No factory-build on studio. A gate that runs its checks on a machine still needs it.`
- A run keeps the build workflow it was claimed with. A change reaches the builds claimed after it.
- It can be saved only once every machine that could coordinate the fleet runs a Foundry that knows the setting. A machine on an older one takes no build of the project, and reads the project's **Factory** as off.

Under the table are the settings with no default:

- Rulings have no field of their own: the Director's rulings post under the project's **Director** login, or through the project's own GitHub connection when that is blank. Rulings are on for the project once **Disputed finding** is `Rule` in Settings → Director and **Run the Director** is on. The `factory.arbiter` key in the repo's `.dw/config.yml` does not turn them on: it is ignored whatever its value, and never stops the project's runs. While the file on the default branch sets it, the project's **In effect** block shows a note: "`factory.arbiter` is ignored. Turn rulings on in Settings → Director."
- **Director login**. Only for rulings on review-gate findings: the GitHub login the Director posts them under. Leave it blank and they post through the project's own GitHub connection, as its App where the App is installed on the repo, else the first of its logins with a usable token, and so does an answer you give to the Director's question on the Flow board. With it blank, a ruling needs a machine that can review the project's pull requests and runs a Foundry that takes the Director's settles (`REVIEW_SETTLES_SINCE`): while there is none, no ruling is asked and a disputed finding leaves the run stuck with the reason. When the only such machines have just gone offline, the ruling waits up to five minutes for one to come back. When a ruling finds a finding `wrong`, the next review of that pull request keeps to such a machine while one is online or has been away for less than five minutes. With none left, the review runs without the settle, which stays owed to the review after it. When the ruling would post as one of the project's logins and not as its App, the machine that runs the Director must also be on a Foundry that takes such a ruling (`RULING_UNNAMED_SINCE`). The ruling waits up to five minutes for such a machine that has just gone offline. With none, no ruling is asked and the run is stuck with the reason. Drafted answers and retries never use this login: they always post through the project's own connection. A login you name settles a disputed finding on the pull request, so it needs write access to the repo, and every machine that can coordinate needs its token, set with `foundryd secret set github:<login>`. A named login never falls back to the project's connection: while it is refused, no ruling is asked and a disputed finding leaves the run stuck with the reason. It must not be one of the project's GitHub logins, the coordinator's default login when the project takes it, or an instructor in the repo's `.dw/config.yml` on its default branch: saving one is refused beside the field. Foundry reads the instructors when you save a new Director login, and if it cannot read them the login is not saved. Settings → Director turns the Director on. While the acting coordinator runs an older Foundry, a change to a project's Director login, to its **Allowed machines** or to its merge queue can be refused: the reason shows beside the changed field and the change stays in the bar. Some controls are disabled instead, with the reason, while that coordinator is too old for them: a project's own **Model** and **Effort** and, once the project defaults are set, the default GitHub login, **Factory** and **Priority** and every project's values of those three. Every other save of the project's factory settings goes and keeps its Director login, and so does a save made then on a machine on an older Foundry: every machine on the current Foundry keeps the login. A machine on the current Foundry keeps its own factory settings for a project in place of such a save when the save's copy carries a change to factory settings, of any project or of the factory as a whole, by another machine on the current Foundry that it has not had, or when it does not know which Foundry the machine that made the save runs. It then keeps its own factory settings for every project the copy changed since, for each change it has not had and for each later change by the machine that made the save, takes the rest, and logs what it kept. It takes the save once a machine on the current Foundry that has the change brings it, or once it hears from the machine that made the save. Once any machine on an older Foundry that holds a project's last save of its factory settings is upgraded, the project's Director login is cleared on every machine, whichever machine made that save. Every machine then shows a **Setting overwritten** item for the project's factory settings. After you upgrade each machine on an older Foundry, check each project's Director login and set it again if it is blank. While a machine on the current Foundry acts, a save that a machine on an older Foundry makes or relays keeps the project's Director login, and the save is refused when one of its GitHub logins is that login.

![Settings → Projects: the default GitHub login, the All projects row with Factory, Priority, Model and Effort, and a row per project with a ring for each default it uses and a chip for each override](images/settings-projects.png)

Changes wait in the bar at the foot until you save them, such as `docs-site priority Normal → High`. Save sends the defaults, then each project you changed. A project you gave its own value for a setting whose default you changed goes before the defaults, unless that value equals the new default. If Foundry refuses such a project, the defaults are not sent, and the bar says so. If Foundry refuses a change, the reason shows beside its field and the change stays in the bar. [Turn a project's factory on](factory.md#turn-a-projects-factory-on) says what a project needs first.

While a project's factory is on, a line under its **GitHub login** says, for each login, which machines hold a token for it. When every machine Foundry knows holds the login, the line is short, such as `held on 3/3 machines`, and hovering it shows the login. It turns amber when none of those machines is online. Otherwise the line names the machines, such as `docs-bot · held on studio`. It can also name machines the login is `not on`, and machines it is `unknown on` because they have not said. Click a machine's name to open its page, where you can add the token. When not every machine holds the login and no online machine reports holding it, the line turns amber and reads `No online machine reports holding this login.` A line like it sits under the **Director** login. It turns amber when the acting coordinator does not report holding that login, and ends with that machine's name, such as `not on studio, the acting coordinator`.

The open project lists its factory runs under the table. First come the runs that are going, each with its issue, where it runs, its step, its minutes and its pull request. Then come the runs that are stuck or need info, each with its reason. The `↗` at the end of a fleet run's row opens its workspace. A going run on Vims shows its Vims workspace name instead. A fleet run whose workspace has no terminal shows the workspace's name, and a going run whose workspace Foundry cannot find reads `workspace not here yet`. A stuck or needs-info run whose workspace Foundry cannot find reads `workspace not here`, on Vims too. With no runs it reads `No runs right now.`, and before the factory has reported on the project it reads `No status yet.`

Under the runs, the open project has **Allowed machines**, with every machine of the fleet listed. Tick the machines that can build the project, such as the one Mac with Xcode for an iOS app. With none ticked it reads `Any machine`, which is the default. With some ticked:

- The project's builds, its feedback rounds and its gates go only to those machines. **Resume** on a stuck run is the exception: it goes on in its session, on the machine that session is on, even when that machine is not ticked. Use **Retry** to move the build to an allowed machine. A review runs in its gate's workspace, so it is on that machine too. Rulings, the Director, the Release Manager and a shadow council run on any machine.
- When none of them can take an issue, the issue keeps its `factory:ready` label and waits. Its card says which machines it waits for and why each cannot take it, such as `waiting for an allowed machine: mini: paused; studio: offline`. Other projects are still claimed.
- A run already claimed waits too, when it needs a machine again and no allowed one can take it. That wait does not count toward the run's time limit, and the run holds none of the fleet's run slots while it waits. A run that has not reported its pull request yet, whose gate failure was sent back to it, or that is in a feedback round, takes a slot again to go on. So it can wait longer when they are all taken, and that time does not count either. A run whose reported pull request still stands, such as one waiting for its gate, needs no run slot to go on. A claim that has to start again ends stuck when every allowed machine still keeps its branch in an archived workspace: set `factory:ready` to claim the issue afresh.
- The project does not overflow to Vims, even with **Overflow to Vims** on.
- A run already going when you change the list keeps its machine.
- A machine you remove from the fleet stays ticked and reads `(no longer in the fleet)`. When no allowed machine is left, issues wait with `no allowed machine is left in the fleet: choose one in Settings → Projects`. Tick another machine, or untick them all to go back to `Any machine`.

A change waits in the bar like the others, such as `docs-site allowed machines Any machine → studio`. While the acting coordinator runs an older Foundry, a change to the list is refused and stays in the bar. Every other change to the project's factory settings still goes, except those that coordinator is too old for as well: the **Director** login entry above lists them.

Under the allowed machines, and under the **Vims** block when the project has one, is **Merge queue**, which says how the project's pull requests merge. [Merge through a queue](factory.md#merge-through-a-queue) says what the queue does and what it needs.

- **Mode**. `Off`, the default, leaves merging as it is. With `When I press`, only a person's press adds a pull request to the queue. With `Automatic`, a pull request that passed its gate and its review joins by itself, and the row lists what still waits for a person.
- **Release Manager orders the queue**. On by default. The Release Manager decides the order of the pull requests that wait. Off leaves the order to the queue's rules, and stops a session that is choosing one.

`When I press` and `Automatic` cannot be chosen while the queue could not run, and an amber line says why:

- `Waits for old-machine to update.` names each machine that could coordinate the fleet and last reported a build without the queue. One that is offline counts.
- `The queue cannot run: ` and the reason, such as `the project's repo could not be read with its login.`

Foundry checks both again when you save. A refused change shows the reason under **Mode** and stays in the bar. Choosing `Off` is never refused. Do not downgrade a machine while a queue is on.

A project whose repo is on GitHub also has a **Vims** block, under its allowed machines and above its merge queue. See [Vims](#vims). The block holds:

- **Idle**. When the factory leaves the project idle, an amber line at the top of the block reads `Idle:` and the reason, such as only **Overflow to Vims** being on while **Factory** is off.
- **Overflow to Vims**. A switch. With it and **Factory** on, each claim goes to a fleet machine when one has room, and to Vims when no machine has room and Vims has. A run stays on the host it started on. With **Factory** off, it is kept and claims nothing. Turning it off while runs of the project are on Vims is allowed: each finishes on Vims, and while they do a line under the switch reads `1 run still finishing on Vims`, or the count of them. If Foundry refuses to turn it on, the reason shows under the switch.
- **Vims template** and **Vims gate template**. The Vims templates a run's workspace and its gate are made from. **Overflow to Vims** needs a template.
- **Vims login**. The login Vims runs act as. You do not edit it here. Foundry writes it from the Vims integration's login when **Overflow to Vims** is turned on.

For a Vims host that is on and paused, the switch shows off. When a logins change or turning **Factory** on would have Foundry refuse the factory change while that host is on, the bar lists the host as `<name> overflow to vims paused → off`, and Save turns it off first. A project whose only login is the Vims integration's login needs no such turn-off.

These wait in the bar too. [Machines](machines.md#vims-pool) shows the pool once a project is on.

Under the merge queue, a project whose repo is on GitHub has an **In effect** block, above the project's **Factory config** editor. It shows what the project's next run will use:

- **Factory**. The model and effort a build starts with, such as `opus · high`, each marked `fleet` or `project` for where it comes from. While builds are set to Codex, it shows the fleet's Codex model and effort.
- **Director**. `fable` at the project's own **Effort**, or the fleet's when it has none, which its rulings on the project's findings start with. It never takes the Codex effort.
- Each of the `limits` in the repo's `.dw/config.yml` on its default branch, in the order the factory reads them, with its value. A limit the file leaves out shows its default value, marked `default`.
- **Config**. `Loads` when the file loads, or `This config does not load:` and each error.
- A note for each merge setting in the file that the factory will not act on, such as `factory.autonomy: merge needs factory.review: council; the factory will not merge.`

**Factory** and **Director** link to [Settings → Factory](#factory), where the fleet's model and effort are set. A value marked `project` is set in the project's own table, at the top of the open project. Until the file has been read, the block shows only the two model lines. When the machine you are on runs an older Foundry, it shows no limits: only the two model lines and **Config**.

**Rename** and **Remove** are in the `…` menu at the top of an open project, beside **Reset all to defaults**. Press Escape or click elsewhere to close the menu. **Rename** opens a field with the project's name, with **Save** and **Cancel**. A renamed project keeps its settings. If Foundry refuses the name, the reason shows beside the project. **Remove** asks first. Click **Remove from every machine** to confirm, or **Cancel**. Foundry refuses while a live workspace made from the project exists, and says why beside the project.

**Add project**, at the top right of the page, opens a dialog that takes a **Name** and a **Repo URL**. Click **Add**, and the dialog closes and the new project is picked in the task box. Foundry first checks that this machine can read the repo, with the login a task in it will use. If it cannot, the button reads **Add anyway**, for a repo only another machine can read. If Foundry refuses, the reason shows under the form and what you typed stays.

**Rename**, **Remove** and **Add** are sent at once, not through the bar. The **Projects** dialog in the task box is a shortcut to the same list. See [Projects](getting-started.md#projects).

## Schedules

**Settings → Schedules** lists every scheduled task in the fleet. You make one in the New task dialog. Its repeat menu reads **Don't repeat** until you pick **Every day**, **Weekdays** or **Every week**. **Add schedule**, at the top of the page, opens New task already set to **Every day** at 09:00.

The **Today** card shows today's date and your browser's zone, over a line from 00:00 to 24:00. Each time a schedule runs today has a mark on it, in its project's colour: filled, with a tick beside its time, once it has fired; hollow while it is still to come; grey when the time passed and any schedule due then did not fire. Hover a mark to read which projects it holds and which of them fired. The line also shows the time now, and the card names the next run and how long until it, such as `next: demo today 18:00 · in 3h 40m`, or `no run due`. A schedule in another zone has its mark at your browser's time for it. On a phone the card shows a short bar for each run time instead of the line.

Below it, schedules are grouped by the task they run: those with the same task text and the same repeat share one head, which shows the first line of the task, the repeat and how many projects run it, such as `weekdays · 2 projects`. Each row shows:

- its project, or `project removed`;
- the time it runs, in its own zone;
- `fired today 09:00` or `fired Sun 29 Nov 23:00`, or `never fired`. A run that fired may still be waiting for a machine with room;
- `next Tue 1 Dec 09:00`, `paused`, or `—` when it will not run;
- its zone, when it is not your browser's;
- its model, its effort when it has one, and how long a run may work and what happens then: `120 min, then end` or `120 min, then tell`.

On a phone, tap a row in a group of several to open it. A schedule alone in its group is always open.

**The week →**, beside the page's name, opens **The week** under the Today card, and closes it again. It shows when every schedule runs, Monday to Sunday, from 00 to 24: a dot on each day it runs, hollow while it is paused, with a count when several start in the same minute. Hover a dot to see which schedules it holds. It counts the runs a week, rings the next run, and names the busiest minute, such as `Busiest Mon 02:30 · 3 start together`, so you can spot runs that all start together. Hover a row, or tab into it, to light its dots; hover a dot to light its rows. On a wide screen The week, while open, stays in view as you scroll the list.

The week is also a way to add one. Point at a day's line and a hollow dot shows the day and the time under the pointer, to the quarter hour, such as `+ Wed 14:15`; click there, or tap on a phone, and New task opens set to **Every week** on that day at that time, in your browser's zone. Tab to a day's line and press Enter for that day at 09:00. Clicking a dot adds nothing; it is there to light its rows. You still write the task and pick the project, then **Schedule**.

The switch on a row pauses its schedule. Off, it starts no runs, and its marks leave the rest of today. On again, it runs from its next time, and skips the times that passed while it was paused. A schedule whose project was removed runs no more, and has no switch.

The **⋯** button at the end of a row opens its menu: **Edit**, **History** and **Remove**.

**Run now** starts one run of the schedule's task straight away, in a fresh workspace named like a fired run with `-now` on the end, such as `nightly-deps-261207-0805-now` for its zone's date and time, so it never takes the name a fired run uses. It asks `Do you want to choose the machine to run on or let Foundry choose?`: **Let Foundry choose** starts it on any machine with room, and it may wait for one; **Choose a machine** lets you pick this machine or another online one, then **Run**, and says so on the row if the machines could not be read; **Cancel** starts nothing. The row then says `Started`, followed by any warning Foundry gave about the machine and, once the session is listed, **Open its session**, or `Waiting for a machine with room`. If the run cannot start, the reason shows on the row. When the workspace was made but its session did not start, the reason says so, and the workspace stays. Run now leaves the schedule as it was: its next run and when it last fired do not change. A paused schedule can be run now too; one whose project was removed cannot.

**Edit** opens a form under the row holding its task, its repeat (**Every day**, **Weekdays** or **Every week**, with its day), its time in its zone, its model, its effort, and its limit: **Stop after**, in minutes, and **Then**, **End it** or **Only tell me**. [Repeat a task on a schedule](getting-started.md#repeat-a-task-on-a-schedule) says what they do. A new limit applies to a run that is already working too. **Save** changes the schedule in place, and **Cancel** or Esc leaves it as it was. A schedule whose project was removed has no **Edit**.

A schedule made before Foundry had limits reads as 120 minutes and **End it**. If you have a nightly job that takes longer than two hours, change its limit after updating, or Foundry ends it at two hours.

A schedule made before scheduled tasks ran without asking used to follow the Claude Code settings of its machine. After updating, its next run asks nothing and has no sandbox, whatever those settings say. Pause or remove a schedule that you do not want to run like that. The page says so below the schedules: "A run does not ask before it edits a file or runs a command, and it has no sandbox." [Repeat a task on a schedule](getting-started.md#repeat-a-task-on-a-schedule) says what a run can reach.

**History**, under the row, lists that schedule's runs: the time each was due, the machine it ran on, how it ended and how long it took, then each thing that happened to it with its time. A time that fired but started nothing reads `fired at` with its time and `not started`. A run whose transcript file is no longer on its machine reads `transcript gone`. With no runs it says "No runs yet."

**Remove** asks first. Click **Remove schedule** to confirm, or **Cancel**. A removed schedule is gone from every machine.

The switch, Edit and Remove are sent at once, not through the bar. If Foundry refuses one, the reason shows on the schedule's row.

![Settings → Schedules on a Thursday afternoon: the Today card with four runs already fired, then one task that runs every day in three projects and a dependency report that runs on weekdays in one, each row with its time, last and next run, Run now and its switch](images/settings-schedules.png)

## Skills

**Settings → Skills** lists the skills in each machine's skills hub, `.claude/skills` in the home of the user `foundryd` runs as. A session on a machine reads that machine's hub as it is at that moment, so a prompt names a skill there as `/<name>`. Foundry keeps no copy of a hub skill. A factory start on a machine whose hub has no `factory-build` is refused. When the coordinator starts, it changes each schedule whose task begins `/foundry:<name>` to begin with the name of the matching skill in a machine's hub. A factory run on [Vims](factory.md#runs-on-vims) gets the hub of the machine that placed it. Skills uploaded to the fleet before are gone: each machine deletes its copy when it starts.

The page adds nothing. Each skill shows once, however many machines hold it: its name, the first line of its description, the machines that have it, such as `Mac, VPS` or `Mac only`, and its command `/<name>` with a copy button. When the browser does not allow copying, the button selects the command for you to copy. **Find a skill**, beside the heading, or above the list on a narrow screen, stays in view while you scroll: type words from a skill's name or from what it does, and only the skills holding every word stay, with the words marked, the whole description shown, and a count such as `2 of 21 skills`. Esc or the clear button brings every skill back.

Under the list, `VPS has no skills hub.` names each machine without one. A folder in a hub whose name is not a skill name is left out, and a line names it: `Mac skips Bad_Name: a skill name is lowercase letters, digits and hyphens.`

### Lessons

A session can note what it learned about a skill. Foundry gives it a lessons file for each skill, and what it added shows here at the end of each turn and when the session ends. A skill with lessons waiting shows how many, such as `1 new`, and the skill with the most comes first. A band above the list counts them and says which machine writes them, for example `2 new lessons in 2 skills. Mac writes them to its skills folders.`

- **Lessons** opens a skill's lessons. A long lesson shows its first lines, and **Show all** opens the rest. Each names its project and date.
- **Discard** asks first. Click **Discard lesson** to confirm, or **Cancel**.

One machine writes the lessons: the one that holds your skills source, the git clone the hub's skills come from. Turn automatic writing on there, once:

```bash
foundryd lessons write-here on
```

The command is a switch: it stays on until you turn it off with `foundryd lessons write-here off`. While it is on, that machine adds each new lesson to `references/field-lessons.md` in the skill's source folder, then the lesson leaves the page. It only appends, and it never commits: the lessons wait in the clone for you to fold them into the skill and commit. It skips a skill whose folder is not inside a git work tree: the command warns you when it finds such skills, or no skills at all, on that machine. A lesson for such a skill, and one for a skill its hub does not hold, stays on the page until you discard it.

When no machine has it on, the band says so: `No machine writes lessons yet. To have them written to your skills automatically, run this once on the machine that holds your skills source:` Under that it shows the command with a **Copy** button, and then `From then on, that machine adds each new lesson to the skill's references/field-lessons.md by itself. It never commits.` When two machines have it on, it reads `Mac and VPS both write lessons. Turn it off on one.`, since each would add the same lesson to its own folders. With more than two, it reads `Mac, VPS and Pi all write lessons. Leave it on for one.`

## Machines

**Settings → Machines** holds what spans the fleet: the limits every machine shares, the machines in coordinator order, **Add machine**, the release, the agent CLI updates and the other hosts. Each machine's own settings are on its page. To store a GitHub token on many machines at once, use [Credentials](#credentials).

![Settings → Machines with the All machines limits above the machines in coordinator order, the legend, and the release line](images/settings-machines.png)

### Set limits for every machine

**All machines**, at the top of the list, holds the limits every machine follows: **Max sessions**, **Max load / core** and **Min free disk**. Change one with **−** and **+**, or type it, then save from the bar. An empty box reads `none`: the fleet sets no such limit. On a phone each limit is a row with its value: tap the row to open its **−** and **+**. [Set a machine's limits](#set-a-machines-limits) says what each one does, and how one machine takes its own.

A limit you set here applies at once to every machine without its own value for it. **Max sessions** 0 pauses every such machine. The controls are locked, with the reason under the list, until the machine that coordinates runs a Foundry new enough to keep these limits. A machine on an older Foundry does not follow them when it places work, so update every machine first.

### Read the machines

Each row is one machine, in coordinator order. Click it to open the machine's page.

- **Name and status**: `Coordinator`, `Online`, `Paused`, `Coordinator, paused`, `Offline`, or `Unknown` until the page has heard from it.
- **Its limits.** A line running through the column means the machine follows the fleet's limit. A branch mark with a number means the machine has its own.
- **Its live numbers**: sessions and load per core, as it last reported them, in red while the load is at its limit or the free disk is under its limit. Under the disk limit, the row also shows the free disk. When compiles on the machine [wait for memory](machines.md#limits), the row also shows how many.
- **AI providers**: how many of the agent providers have a working sign-in there, such as `3 / 4`. Point at the bars for each one's state. **AI accounts** opens [their page](#ai-accounts).

On a phone a row is shorter. Beside the name it has the sessions, such as `1 / 3`, or `Paused`. Under it is one line, such as `0.93 load · 2 providers`: the load per core, and how many agent providers have a working sign-in, or how many limits of its own the machine has, such as `1 override`. That line says `Coordinator`, `Offline` or `Unknown` when the machine is one, and does not say `Online`. The coordinator's load is there only when the machine is past a limit, and a paused machine with nothing running says `No new sessions` and no count of providers. Open the machine's page for each limit and each provider.

**Fleet overview**, under the list, opens the [machines view](machines.md). On a phone, **AI accounts** and **Fleet overview** are rows under **Manage fleet**, below the machines.

### Change the coordinator order

The machines are listed in the order they take the coordinator role. The first machine online in this order coordinates the fleet, and its row reads `Coordinator`.

With two or more machines, drag a machine by the handle at its left, which on a phone is its place number, onto the place it should take. With a keyboard, focus the handle and press `↑` or `↓`. The change is sent at once. The handles wait until the new order shows before they take another move. Each card in the machines view shows its place, such as `Coordinator order 1 of 2`.

### Store a token on every machine

The Machines page has no token form of its own. Under **Credentials**, **Manage accounts →** opens [Settings → Credentials](#credentials), where you enter a GitHub login's token once and choose the machines that store it.

To give one machine a different token, or to add one machine's token alone, use **Add login** on that machine's page.

### Add a machine

Install `foundryd` on the new machine first, and make sure it is on the same Tailscale network as the fleet. [Add a machine](../install.md#add-a-machine) has the commands.

1. Click **Add machine**.
2. Type the new machine's Tailscale name, for example `build-box`, or its Tailscale address, and click **Add**.
3. The dialog shows one command to run on the new machine. Click **Copy** and run it there. The code works once and expires in 10 minutes. Where the browser cannot copy, as on a Tailscale address, **Copy** selects the command instead, and you press `Ctrl+C` or `⌘C`.
4. The dialog says `Waiting for build-box to join…`, then `build-box joined` once it has. The machine then shows in the coordinator order, and its card in the machines view.

If Tailscale does not know the name, the dialog says so and keeps what you typed. It refuses the same way for a name a machine in the fleet already has, or one that resolves to a machine already in the fleet. Closing the dialog forgets the command. Open it again for a new code.

The new machine shows under its own Tailscale name, which can differ from what you typed. Rename it on its page if you want something else.

### Install a waiting release

Each machine looks for a newer release on its own and keeps it waiting until you install it. While one waits, **Settings** in the top bar carries a dot. Click it to come here.

**Install the waiting release** lists each machine with a release waiting, ticked, and the release for it. The machine serving the page reads `this machine, last`. Untick any you want to leave out and click **Install**. Each machine installs its release and restarts, and its terminals keep running. The machine serving the page goes last, so its restart cuts off no other install. Each row then says what became of its install, such as **Restarting**, `Running v0.9.1` or `Refused: it will not run this release`, and **Done** puts the list back. **Install** waits while an install is still out, or while the machine serving the page restarts, and says so.

With nothing waiting, **Release** says whether every machine runs the same release. [Updates](../install.md#updates) has the rules.

### Update agent CLIs

A machine can also report that one of its agent CLIs, such as Claude Code or Codex, has a newer version out. Foundry installs it only when you ask. While a machine that is not offline has one waiting, **Settings** in the top bar carries a dot, and the **Machines** entry in the Settings list has a badge such as `1 update ready`, or `1 paused` if the machine is paused.

**Update agent CLIs** lists each CLI with an update, ticked, with its machine and both versions, such as `0.179.0 → 0.180.0`. Untick any you want to leave out and click **Update**. Each CLI picked runs its own update command on its machine. Foundry does not restart, and running sessions keep going. Each row then says how its update goes: **Updating…**, then `Up to date` or why it failed. One that failed or was not sent can be sent again. If a second try fails exactly as the first did and the page heard nothing of it, the row stays on **Updating…**: reload the page to see the failure and send it again. An offline machine's row reads `Offline` and cannot be ticked.

The section shows only while an update waits.

### Other hosts

**Other hosts** lists the hosts runs can build on besides the fleet, such as Vims. Each opens its own page, such as [Vims](#vims). On a phone there is no such section: each host is a row under **Manage fleet**.

### A machine's page

**All machines**, at the top of a machine's page, goes back to the list. A machine's page lists the other machines at its left, on a wide screen, so you can go from one to the next. Under **All machines** the page has, in this order on a computer:

- **Its name and status**, the **Take new work** switch, which [pauses the machine](#pause-a-machine), and **Reset to fleet defaults**.
- **Placement limits**: each limit's fleet default, and the machine's own value where it has one. On a phone each limit is a row with the value in effect, and says `Inherited from fleet` or the fleet's default under its name.
- **AI accounts**: how each agent provider is signed in on this machine. **Sign in** or **Manage accounts** starts a sign-in here, and **Manage priority** opens [AI accounts](#ai-accounts). On a phone, tap the provider's row instead, and the link is **Priority →**.
- **Update**, only while a release or an agent CLI update waits on the machine.
- **On this machine**: the factory runs and sessions there now. A run that needs you reads `failed` or `needs info`, or `Failed` or `Needs info` on a phone. **Open in Machines view →**, or **Open Machines view** on a phone, opens the [machines view](machines.md). On a computer it also has the sessions over the machine's limit, such as `2 / 6`.
- **Kept on this machine**: the GitHub logins, gateway keys, integration tokens and notification webhook the machine holds in its own secret store, and its model gateway.
- **Remove from fleet**, except on the machine serving the page, and on a machine not in the machine list yet.

On a phone, the machine's name is the page's heading, and the page does not list the other machines. Under the name is its status, then how many sessions are running, such as `2 of 6 sessions running`, its load and its free disk. The page does not count the machine's overrides. **Reset to fleet defaults** is under the limits. Under **AI accounts** are **Take new work** and **Storage**, which opens the machine's [Storage page](machines.md#storage). On a computer, get there from the machine's card in the machines view. **Update** is under **On this machine**.

![A machine's page: its name and switch, three placement limits with one overridden, what each control does, its AI accounts, and under them what runs on it](images/settings-machine.png)

Under **Update**, while a release waits, the page says `v0.9.1 is ready`, with **Install**, which installs it on this machine alone. On the machine serving the page it first warns that the machine restarts, and that the page reconnects once it is back. Each agent CLI with an update has its own row there, with its own **Update** button.

A machine the fleet does not have says so, with a link back to **Settings → Machines**.

### Rename a machine

Click the pencil beside the machine's name, type the new one, then click **Save 1 change** in the bar. The new name shows on every machine once the fleet has it.

A machine that has not joined the machine list yet cannot be renamed or given limits. The page says so, and its controls are locked.

### Set a machine's limits

Limits keep a machine from taking more work than you want. They apply when Foundry picks the machine for a task. See [Let Foundry choose a machine](machines.md#let-foundry-choose-a-machine).

- **Max sessions**. Foundry skips the machine while it has this many sessions or more. 0 pauses the machine: see [Pause a machine](#pause-a-machine).
- **Max load per core**. Foundry skips it at this load per core or more.
- **Min free disk (GB)**. Foundry skips it with less free disk than this.

A machine follows the fleet's limits, set under [All machines](#set-limits-for-every-machine), until you give it its own. Each row shows the fleet's value, then `Inherited`, or the machine's own. On a phone, tap a limit to open its controls. Click **Override**, change the value with **−** and **+** or type it, and save from the bar. **Use default** goes back to the fleet's value for that limit, and **Reset to fleet defaults** does it for all three, which the bar shows as one change, `Limits … → fleet defaults`. The other limits still follow the fleet when you override one.

A machine cannot turn a fleet limit off, only set another value. A free disk of 0 GB where the fleet has a limit is refused, for the same reason. The lines under the limits say what each one does. On a phone, a limit says it once you tap it. Foundry also refuses a value that does not fit, such as a fraction of a session or a load of 0, and the row says why. You can change the limits while the machine is offline, because the fleet's coordinator keeps them.

The machine's card then shows the limits in effect, its own and the fleet's together, such as `At most 3 sessions · load 1.5 per core · 10 GB disk free`, or **No limits**. A machine still on an older Foundry does not know the fleet's limits, so it places work by the machine's own alone, and its pages show only the machine's own limits, or **No limits**. A much older Foundry, from before a limit could be left blank, shows a blank limit as the number Foundry stores for it: `4294967295` sessions, a load per core of `1.7976931348623157e+308`, and `0 GB disk free`. Each means the machine has no value of its own.

### Pause a machine

Pause a machine when runs placed on it keep failing, for example because its service lost a setting, or when you want it to finish its work and take no more. At the top of the machine's page, or under **AI accounts** on a phone, turn off **Take new work**. It saves the moment you turn it, with no bar, and reads an amber **Paused**. Placement then sends the machine no new factory run, gate, review-gate round, Director session or ruling, and no task you let Foundry choose a machine for. A task you start on the machine by name still starts, and work already on the machine carries on. The switch leaves the machine's limits as they are.

When every machine that could take a piece of work is paused or busy, the work waits, as it does when the fleet is busy, and goes ahead once a machine can take it. A pause never fails it. A run a project would overflow to Vims still goes there when Vims has room.

The machine's card on the machines board then says **Paused**, its row under **Settings → Machines** reads `Paused`, or `Coordinator, paused` when it coordinates the fleet (on a phone, `Paused` with `Coordinator` under the name), and the **Machines** entry in the Settings list has a badge such as `1 paused`.

To resume, turn the switch on. It reads **Taking work**.

**Max sessions** 0 also stops new runs, review-gate rounds, Director sessions and rulings on the machine, and tasks you let Foundry choose a machine for, but every project's gates still come. To keep gates off too, turn off the switch. The marks above also show for a machine whose Max sessions is 0, and its page says `Paused at 0` beside **Max sessions**, whatever the switch says. To resume such a machine, set **Max sessions** back to what it was, or click **Use default** and save, unless the fleet's own limit is 0. Foundry does not remember the limit from before, so note it first.

### Route a machine through a gateway

Under **Kept on this machine**, click **Change** beside **Model gateway**. **Route this machine's Claude sessions through a gateway** is **Off · default** or **On · shown below**. Off, the machine's sessions sign in with the accounts in [AI accounts](#ai-accounts). Pick **On** and type the **Gateway URL**, then click **Save**: sessions that start after that use the gateway, and the accounts list does not apply on the machine. A council seat that names an account is the one exception: it runs on that account. The model and effort defaults still do. Pick **Off** to clear the stored URL. The gateway key is set in the same section. A URL set at install, with `FOUNDRY_GATEWAY_URL`, cannot be changed here, and the page says so.

### What a machine keeps

Under **Kept on this machine**, the page shows what the machine holds in its own secret store. Unlike its name and limits, these stay on that machine, and you change them one at a time, with no bar.

![A machine's page scrolled to Kept on this machine: a row each for the GitHub login, the gateway key, the gateway management key, the Vims token, the notification webhook and the model gateway, with the state and the button of each](images/settings-machine-kept.png)

Each row says what the machine holds, `set`, `not set` or `unknown`, and its button opens the form that changes it.

- **GitHub login**. Each login the machine holds a token for, the default first. With more than one, they are listed with `default` beside the machine's default login, which a project turned on with a blank login takes while this machine is the coordinator, unless it follows a **Default GitHub login** set in [Projects](#projects). **Make default** makes another login the default. A default login with no token reads `default, no token held`.
- To add an account, click **Add login**, then **Sign in with GitHub**. A dialog opens a terminal on that machine running GitHub CLI's own sign-in, which shows a one-time code and a link. Open the link in your browser, type the code and approve. GitHub signs in the account your browser is signed in to, so open the link in a private window to use another one. You make and paste no token, and the `gh` login you use yourself is not touched. The machine needs `gh` installed.
  - When it ends, the dialog says `Signed in as docs-bot on studio.`, and the machine holds that login's token. Signing in again as the same account replaces its token. The login is stored as GitHub spells it. If the machine already holds it in another case, that entry gets the new token too, and both are listed. A run uses the entry in exactly the spelling it asks for when the machine holds one. A token you paste later replaces only the entry for the spelling you type, or one of them when you type neither, so while two spellings are listed, paste it for each, or sign in again to replace both.
  - Foundry uses the access the account already has and gives it no more. So the dialog also lists each project whose GitHub repo the account cannot push to, and each it could not check. The sign-in stands either way. If the repo belongs to an organisation, an owner may need to give this account access or approve GitHub CLI.
  - If it fails, the dialog says why and what to do. Closing the dialog before the end cancels the sign-in and stores nothing, unless the machine is already storing the token: then the login is kept and shows in the list. A sign-in left open ends after 15 minutes. If GitHub gives the account a token that expires, nothing is stored, because Foundry does not refresh one: make a token by hand instead.
- To add a token you made by hand, click **Add login**, type the **Login** and the **Token**, then click **Add token**. The page says `Token stored for docs-bot.` Both fields clear when you send, whatever the answer, and the token is shown nowhere. `foundryd secret set github:<login>` on the machine does the same.
- **Session keys**, the line under the rows, says how the machine's sessions get their model keys:
  - `issued by the gateway, epoch 7`: the gateway issues each session its own. The epoch is the one the machine last read from the gateway. It goes up when the gateway's operator revokes every key, and `epoch unknown` means the machine has not read it yet.
  - `issued or static, epoch 7`: the same, but a session the gateway issues no key for can start on the stored gateway key.
  - `static key`: every session uses the stored gateway key.
  - `refused: not-enrolled`: the machine's last request for a key failed, with the reason, such as `not-enrolled` or `unreachable`. The machine's card in **Need you** on the Flow board says what to do. See [When something needs you](board.md#when-something-needs-you).
  - `unknown`: the machine has no gateway, runs an older Foundry, or has not reported what it keeps yet.
- **Gateway key** and **Gateway management key** are each `set` or `not set`, with `not used` added while the machine's `FOUNDRY_GATEWAY_KEYS` is `issued`, even when the line above says `refused`. Click **Set**, or **Replace** for one already set, type the new key and click **Save**. **Clear**, beside **Save** on a key that is set, asks first: while the machine has a gateway URL, clearing the gateway key means new sessions there do not start until a new key is stored, unless its `FOUNDRY_GATEWAY_KEYS` is `issued` or `issued-or-static` and the gateway issues their keys. Sessions that start after a new gateway key use it, unless the gateway issues theirs, and running sessions keep the old one until they end, so revoke the old key at the gateway. A machine with no gateway needs neither. See [A machine with no gateway](machines.md#a-machine-with-no-gateway).
- **Vims token**, `set` or `not set`, stored the same way as a key. It is what lets the machine reach Vims.
- **Notification webhook**, `set` or `not set`, the address Foundry posts to when nobody is watching, an http or https URL. [When nobody is watching](#when-nobody-is-watching) says what it sends. Click **Set**, or **Replace** for one already set, paste it and click **Save**. The page says `Stored. Only the acting coordinator posts.` The address is shown nowhere afterwards. `foundryd secret set notify-webhook` on the machine does the same. While Foundry does not know whether the machine holds one, the row reads `unknown`. You can still set it on the machine serving the page. On another machine the row takes no address then, and says why: the machine needs a newer Foundry, has not reported what it keeps yet, or did not report whether it holds a webhook. The last means it could not read the names of its secrets, and an update does not change that. The row clears when a later check reads them.

The machine serving the page can always be changed here. Another machine can be changed only while it is online. Otherwise a banner says `build-box is offline. Its tokens and keys can be changed when it is back. What it keeps shows as last reported.`, and the section shows its last values with no controls. A machine whose Foundry is too old for the fleet to link to reads as offline here too. On a machine that is online, a setting its Foundry is too old to take says `Changing this from here needs a newer Foundry on build-box.`, and adds `Install the update above.` when one is waiting.

### Remove a machine

On the machine's page, click **Remove from fleet**, then **Remove from fleet** again in the dialog. The dialog warns that the machine will be cut off from every machine and cannot join again under its current identity. Its workspaces stay on its own disk, and sessions already running there carry on, outside the fleet.

You cannot remove the machine serving the UI you have open, so its page has no such button. Open the UI of another machine in the fleet to do it. [Remove a machine](../install.md#remove-a-machine) says what happens to the removed machine.

A removal cannot be undone, and for now a removed machine cannot rejoin.

## AI accounts

Which model new sessions start with, and which accounts they run on. A council seat runs on the agent you pick for it under [Council Review Gate](#council-review-gate).

Under **Session defaults**, **Provider**, **Model** and **Effort** set what a session you start from **New session** starts with. **Provider** offers only **Claude**; you pick [Codex](sessions.md#start-codex), [Antigravity](sessions.md#start-antigravity) or [Grok](sessions.md#start-grok) for one session at a time, when you start it. Pick the model from the list, or type another under **Custom model…**, and the effort from `low`, `medium`, `high`, `xhigh` and `max`. The list has the aliases `opus`, `sonnet`, `haiku` and `fable`, then the two newest versions of each by full id, such as `claude-opus-5-5`. An alias follows the newest version; an id stays on that version. With none set, it starts on `opus` at `high`, and an effort saved before that is not one of the five also starts at `high`. A pick is saved the moment you make it. You can change the model and effort in **New session** for that one session. A new task in the Composer takes its model and effort from here, unless you pick others, and so does a schedule you save from it. A schedule then keeps the model and effort it was saved with. The factory does not use them: its sessions start with what [Factory](#factory) sets.

Under **Account priority**, a table has a row for each account that is turned on and a column for each machine. Claude, Codex and Antigravity each have their own rows. An account's name is the email of a Claude sign-in, or the label of a Codex sign-in, a key or an endpoint, with its plan or its kind under it. The order is top to bottom within a provider: drag a row by its handle, or focus the handle and press the up or down arrow key. With more machines than fit, the table scrolls sideways and the accounts stay in view.

A cell shows what an account is for one machine. Point at it, or move to it with the keyboard, for the words:

- **First choice**: a session that starts on that machine without naming an account uses this one.
- **Not in use**: it is ready there, and another account is above it. Foundry never moves to it because the one above has a problem.
- **Sign in**: it was never added on that machine. Press the cell to add it there.
- **Signed out**, **At limit** and **Failed**: the account was added there and cannot be used now. Each has a line under the table that names the account and the machine, with its button when there is one. When it is the machine's first account, a start there is refused until you fix it, move it down or turn it off.
- **Not known yet**: Foundry has no status for it yet.
- **Not installed**: the provider's command is not on that machine, and Foundry cannot install it there.

A dimmed column is an offline machine, with its last report. On a machine that runs through a gateway, the Claude cells are dimmed, because its sessions do not use these accounts.

**…** at the end of a row opens its menu: **Disable** and **Remove**. While another machine does not have the account, there is one more above them: **Sign in on another machine** for a sign-in that is **Ready** everywhere it was added, or **Add to another machine** for a key or an endpoint, whatever its state. **Disable** stops new sessions on an account on every machine and takes its row off the table. A line under the table then says how many are disabled.

**Provider access →** opens **Account access**. It lists every Claude and Codex account, also the disabled ones, each with a switch that turns it on or off and **Remove**. **Sign in elsewhere** is there too for an account that is turned on and is missing from another machine. A sign-in must also be **Ready** everywhere it was added; a key or an endpoint need not be. [Grok](#grok) accounts and each machine's [Antigravity](#antigravity) sign-in are there too. **Account priority →** goes back.

On a phone, each provider has a card in place of its rows. It lists the provider's accounts in order. Tap an account to see its state on each machine and its actions.

What each state means, and what to do about it:

- **Ready**: a session can start on it.
- **Signed out**: the line under the table says `Signed out on <machine>.` **Sign in again** opens the same sign-in there. Closing the dialog before the sign-in is finished cancels it. A sign-in that is never finished changes nothing.
  - For a **Codex** account, finishing it signs the account back in, with its folder and its conversations. Once it is finished, the new login replaces the old one for good, whether or not its check then passes, and the account is **Ready** only when it passes. Codex says no more than that it is signed out, and it says the same when its `config.toml` or its saved sign-in on that machine is damaged.
  - For a **Claude** account that was Claude Code's default login on that machine, finishing it signs the account back in, in a new folder that Foundry keeps. Its earlier conversations stay in the default location, usually `~/.claude`: to resume one of those sessions, run `claude auth login` on that machine as the user `foundryd` runs as.
  - For any other **Claude** account, finishing it does not bring the account back today. Foundry still lists the account on that machine, so it says `<email> is already signed in on <machine>. The new sign-in was discarded.` and the account stays signed out there. Press **Remove** in the row's menu instead, then **Add account → Sign-in** with the same Claude account. It comes back with its folder and its conversations, except on a machine where it was Claude Code's default login: there it gets a new folder, and its earlier conversations stay in the default location. **Remove** takes the account off every machine, so sign in again on each machine it was on. The exception is a machine with no gateway where the account is Claude Code's default login and still signed in: once you have signed in again on another machine, it lists the account again by itself within about 5 minutes, and needs no new sign-in. An offline machine takes it off when it next joins, and only if you have not signed in again anywhere by then, so bring it back online first. Running sessions are untouched.
- **At limit**, for a Claude account: a session on it hit its usage limit, and starts on it there stop until a model turn completes. **Try again** on its line only opens that session's terminal. To start a new session on the account anyway, pick it in **New session** and press **Try again** when the start is refused. Foundry does not learn that a Codex session you start yourself hit its account's limit, so read Codex's own message in the terminal. A build or a council seat on Codex whose quota is spent, or whose ChatGPT plan is at its usage limit, makes its account **Failed**, not **At limit**.
- **Failed**, for a Claude key: its vendor refused it, or it has completed no turn there yet. **Try again** is on its line only when a session has run on it there, and opens the last one. A key you just added has no such session, so its line has no button. You try the key itself from **New session**, with the key picked: see [Try a failed account again](sessions.md#try-a-failed-account-again). For a Codex account, a ChatGPT plan included: a council seat or a factory build on it was refused there (a 401, 402 or 403), its quota is spent, or the plan is at its usage limit. Councils and builds do not use it on that machine until a turn completes on it there, and an issue that needs it waits with `<machine>: <label> is Failed`. To clear it, start a session on it from **New session**, press **Try again**, and let one turn complete. Foundry does not learn that a Codex session you start yourself was refused, so its cell does not change. Read Codex's own message in the terminal.

**Add account**, at the top right of the page, asks for a provider, **Claude**, **Codex** or **Grok**. A Grok account is a sign-in only: see [Grok](#grok). For Claude and Codex it also asks for an account type:

- **Sign-in** asks for a machine and opens a terminal there. When the machine does not have the provider's CLI, the terminal installs it first, with the vendor's own installer, into `~/.local/bin` on that machine: from `https://claude.ai/install.sh` for Claude, or `https://chatgpt.com/codex/install.sh` for Codex. The sign-in then starts in the same terminal. If the install fails, the terminal says why, and no account is added. For Claude it runs `claude auth login`, and you finish the sign-in in your browser, in Anthropic's own flow. For Codex, a machine without Codex is shown as `online, installs Codex`. A machine on an older Foundry cannot install it: it is shown as `Codex not installed` and cannot be picked until you update it. You type a **Label**, because Codex does not tell Foundry whose account it is: `Use the same name on each machine for the same ChatGPT account.` **Sign in with a device code** is the main way, and `Enter` presses it. The terminal runs `codex login --device-auth` and shows a link and a code. Open the link in any browser and enter the code, in OpenAI's own flow. It is the main way because it works from any computer. ChatGPT may ask you to turn on device code sign-in in its security settings first. **Use this computer's browser** runs `codex login` instead. It works only when your browser runs on the machine you picked, because OpenAI sends the sign-in back to an address on that computer, `http://127.0.0.1:1455`. From any other computer that page does not load, and pasting its address into the terminal does nothing: close the dialog and sign in with a device code. Foundry never sees the token of either. It keeps each Codex account in a folder of its own, and does not list, use or change the sign-in in your own `~/.codex`, so sign in once here even if you already use Codex on that machine. A ChatGPT plan runs your sessions, builds and council seats. OpenAI recommends an API key for automated work, and its plan exception is for private repositories and one job at a time.
- **API key** takes a **Label** and the key, and stores the key on each machine you pick in **Machine**, which takes several. Set a spending limit with the vendor before you add it, because factory builds in this fleet can reach the key. **Remove** deletes it on every machine that has it; an offline machine deletes it when it next joins. To stop a key at once, revoke it with its vendor.
- **Endpoint**, for Codex only, takes an **Endpoint URL** as well, for an endpoint that speaks OpenAI's Responses API. It is for upstreams you are permitted to call, and never for one that routes calls through a subscription. Foundry does not check what is behind it. Claude's endpoint is the machine's gateway, which you set [on that machine's page](#route-a-machine-through-a-gateway).

To put an account on one more machine, press that machine's **Sign in** cell in its row. Or open the row's **…** menu and press **Sign in on another machine** for a sign-in, which is there while it is **Ready** everywhere it was added, or **Add to another machine** for a key or an endpoint, which is there whatever its state. For a key or an endpoint you paste the key again.

**Where a key joins the order.** A new key or endpoint is used after every sign-in, whatever its place on the page, until you drag a row in that list. The drag saves the list as you see it, with the key in the place you gave it. A sign-in you add after that goes behind the key. A machine with no sign-in, and no default login of its own, uses the key.

**A Claude key needs one session first.** Claude Code asks once on each machine whether to use a new key, and nobody is there to answer when the factory starts it. So the key starts as **Failed**. Before the factory can use it on a machine, start one session there with the key picked, choose **Try again**, say yes to Claude Code and let one turn complete. This costs one short model call.

**To change a key**, press **Remove** in its row's menu and add the new key as a new account. A session already running keeps the old key until it ends.

An Anthropic Console account signs in the same way, by choosing Claude Code's Console login in that terminal; its row shows no plan, and Foundry stores no key for it. This has not yet been checked against a real Console login ([A Console login](../claude-code-contract.md#a-console-login)): if Claude Code reports no email or organisation for it, the dialog says `The sign-in could not be checked, so no account was added.` and no row appears.

The only model provider keys Foundry stores for accounts are the ones you add here, each on the machines you ticked. A machine's gateway key and gateway management key are not accounts: they are under **Kept on this machine** on that machine's page ([What a machine keeps](#what-a-machine-keeps)).

### Antigravity

Antigravity has no accounts in Foundry. Each machine uses the one Google account that `agy`, its command, is signed in to there, for the user Foundry runs as. If you already use `agy` as that user, that sign-in works and there is nothing to add. There is no order, no **Disable** and no **Remove**, and Foundry never opens the sign-in itself: it only asks `agy` whether it is signed in.

**One plan is for one person.** Google's terms do not let people share a plan. Every Antigravity session on a machine uses the account signed in there, whoever starts it. So a fleet that several people share must not run Antigravity on one person's plan. [Google's terms](../specs/antigravity.md#googles-terms) says what this rests on.

On **AI accounts**, Antigravity has one row, **Google account**, with a cell for each machine. Press a signed-out machine's cell to sign in. On **Account access**, under **Antigravity**, each machine has a row:

- **Signed in**: a session can start there.
- **Signed out**: press **Sign in**.
- **Not installed**: press **Sign in**. The terminal installs `agy` first, with Google's own installer from `https://antigravity.google/cli/install.sh`, into `~/.local/bin` on that machine, then goes on to the sign-in. A machine without `agy` that is offline, or whose Foundry is too old to install it, has **Machine settings →** in place of **Sign in**.
- **Not known yet**: Foundry has no answer from `agy` yet. A start is not refused for this, and `agy` asks for the sign-in itself if it needs one. **Machine settings →** opens the machine's page.

**To sign in**, press **Sign in** and work in the terminal that opens. On a Linux machine `agy` prints a link that you can open in any browser. Then finish its first-run setup: a colour scheme, Google's Terms of Service and a choice about data use. Foundry answers none of it for you. Type `/exit` when it is done, and the dialog says `Antigravity is signed in on <machine>.` Closing the dialog ends the terminal, and so do 15 minutes without a finished sign-in. A signed-out machine has the same **Sign in** button in **New session** and **New task**.

**To change the account**, type `/logout` in an Antigravity session on that machine, then sign in again. This also changes the account that you use `agy` with there outside Foundry, and an ended session you resume later runs on the new one. Foundry checks each machine every five minutes, so a sign-in or a sign-out outside its dialog can take that long to show here.

[Start Antigravity](sessions.md#start-antigravity) says how to start a session and what it can reach.

### Grok

A Grok plan runs the sessions you start on one machine, and the council seats you set to Grok when they run there. The account belongs to that machine: to use the same plan on two machines, sign in on each, which makes two accounts. Its accounts are on **Account access**, under **Grok**, and not in the table. There is no order and no **Disable**, and Foundry never picks a Grok account for a build or a scheduled task. For a council seat it does. When a machine has several **Ready** accounts, it takes one by an internal id, not by the order shown here, and you cannot choose which. So any Grok account on a machine that runs reviews may be used.

**One plan is for one person.** xAI's terms do not let people share an account. Anyone who can open this fleet can start a session on every Grok account in it. So a fleet that several people share must not run Grok on one person's plan. [xAI's terms](../specs/grok.md#xais-terms) says what this rests on.

**To add an account:**

1. Press **Add account** on **AI accounts** or **+ Add account** on **Account access**, and pick **Grok**.
2. Type a **Label**. One machine uses a label once.
3. Pick the machine. `online, installs Grok` means that it has no `grok` yet, and the sign-in's terminal installs it first with xAI's own installer, from `https://x.ai/cli/install.sh`, into `~/.local/bin`. You cannot pick a machine that says `Grok not installed`, whose Foundry is too old to install it, or `older Foundry`, whose Foundry is too old to run it, until you update that machine.
4. Sign in one of two ways:
   - **Sign in** runs `grok login --oauth`, and you finish in your browser.
   - **Sign in with a device code** runs `grok login --device-auth`. It is for a machine whose browser is not yours.

When it is done, the dialog says `Signed in as <label> on <machine>.` A new sign-in that fails, is cancelled or is not finished within 15 minutes adds no account. Foundry never opens the sign-in. It keeps each account in a folder of its own, and does not use or change the sign-in in your own `~/.grok`, so sign in once here even if you already use Grok on that machine.

Under **Grok**, each account has a row with its label, its machine and its status:

- **Signed in**: a session can start on it.
- **Signed out**: the account's folder holds no sign-in. Foundry checks this at each start and every five minutes. Press **Sign in**.
- **Failed**: xAI refused the sign-in during a turn. The next turn that completes, or a new sign-in, makes it **Signed in**. A start is refused until then, with **Try again** beside it: see [Try a failed account again](sessions.md#try-a-failed-account-again).

A Grok account never shows **At limit**. Grok reports a busy server and a used-up plan in the same way, so read its own message in the terminal.

**Sign in**, or **Sign in again** in any other status, signs the account in to the same folder, so its conversations stay. When it does not finish, the account's status does not change, unless Grok had already dropped the old sign-in: the dialog says so, and the account becomes **Signed out** at the next check.

**Remove** takes the account off the list. Its folder on the machine stays, with its sign-in and conversations, and running sessions are not touched. Add an account with the same label on that machine and it comes back with its old folder.

**A `config.toml` can change what pays.** The account's folder is `<home>/accounts/<id>` on its machine, where `<home>` is `FOUNDRY_HOME`, or `~/.local/share/foundry`, and its `config.toml` is Grok's and yours: Foundry writes none. If you put an API key or another sign-in command in it, that pays for the sessions, not the plan you signed in with, and Foundry does not notice.

**What does not run on Grok.** Foundry takes no API key and no endpoint for Grok, and a Grok session never uses the machine's gateway. Factory builds and scheduled tasks do not run on it. A council seat can: pick Grok for it under [Council Review Gate](#council-review-gate). It starts with nobody at the terminal, and xAI's terms do not say whether a plan may be used that way.

A machine with an older Foundry shows `<machine> runs an older Foundry, which cannot run Grok. Update it first.` in place of the buttons on its rows.

[Start Grok](sessions.md#start-grok) says how to start and resume a session, what it can reach and what was not tested.

## Credentials

**Settings → Credentials** shows each GitHub login the fleet uses and which machines hold its token, and stores one token on many machines at once. Use it for a login every machine needs, such as one the coordinator posts under, since any machine can become the coordinator. It also holds tokens for GitLab, Bitbucket and other git servers: see [Tokens for other services](#tokens-for-other-services).

The menu above the accounts chooses the service: **GitHub**, **GitLab**, **Bitbucket** or **Other services**, each with its number of accounts. The page opens on **GitHub**, and what follows is about GitHub.

On a phone the accounts come first and the chosen account's machines under them, with shorter labels: **Project logins** is **Project login settings →**, and **Add on 3 machines** is **Add token on 3 machines**. The default account reads **Default**, and the line that says an account is available for project overrides is not shown. The token form takes the whole page there, and **‹ Credentials** above it goes back to the accounts.

Under **GitHub** is each login that a machine holds a token for, and the default login of **All projects** even when no machine holds it. The default comes first and reads `Project default`. The others read `Available for project overrides`. When the default login cannot be read, the page says `The project default login could not be read: ` and the reason, and no token can be sent from here until a later read succeeds, which the page tries by itself. A machine's own page still stores a token meanwhile. Two names that differ only in letter case are one account. Each has a bar with one part per machine, and a count such as `2 of 3`. **Project login settings →** opens **Settings → Projects**, where the default login is set.

Click an account to see its machines. Under **Machine access**, each reads one of these:

| Status | What it means |
|--------|---------------|
| `Token stored` | The machine can be reached, takes settings and last reported that it holds the token. |
| `No token` | The machine can take the token and does not hold it. |
| `Offline` | The machine cannot be reached, so what it holds is not counted. A machine whose Foundry is too old for the fleet to link to reads `Offline` too. |
| `Update needed` | The machine can be reached, but its Foundry is too old to take a token from here. |

A machine counts as confirmed when it can be reached, takes settings and last reported that it holds the token, whatever the last save did. A row that reads `Save failed` or `Not confirmed` can still count, for a token the machine held before or for one spelling, of several, that this save did store. The name of a machine that last reported the token links to its page, whatever its row reads.

The factory finds a token whatever letter case the login is written in. It uses the token stored in exactly that spelling when the machine holds one. Otherwise it uses the token of the same login in another letter case, and when there are several, the first in the machine's sorted list. A machine on an older Foundry finds only the exact spelling, so until it is updated it takes no run for a login it holds only in another letter case. When a machine's own default login is the account in any letter case, the page stores the token there in that default's spelling. When the account is also the project default and the two spellings differ, the page may store the token there under both. A machine the page gives both spellings is counted, and reads `Token stored`, once it holds either. A machine the page gives only its own default's spelling reads `No token`, and is not counted, until it holds that one, even though the factory finds the token it holds in another letter case. Storing the token here adds that spelling.

A machine can hold the project default account only in another letter case, such as `FM_BOT` when the project default is `fm_bot`. Nothing more is needed there: projects that follow the default use the `FM_BOT` token. Storing the token here again puts the new one under the `FM_BOT` it already holds, and those projects use it from then on.

To store a token:

1. Click **Add token**, or **Manage tokens** when every machine that can take one already holds it. For a login that is not in the list, click **Add account** and type the **GitHub login**. A login that differs from a listed one only in letter case is that account. A machine that holds none gets its own default login's spelling when that is the same account, else the spelling listed. For the project default account it gets both. A login that is not letters, digits, `-` and `_`, at most 39 characters, says so, and nothing can be sent. With no account in the fleet, the page opens on this form.
2. Type the **Personal access token**.
3. Under **Choose machines**, tick the machines that should store it. Machines with no token start ticked. One that holds the login reads `Already stored` and starts unticked: ticking it replaces its token. A machine that is offline or needs an update has a lock and cannot be chosen.
4. Click **Add token on 3 machines**, which names how many are ticked.

Each machine stores its own copy, one after another in the order shown. One machine failing does not stop the rest. A machine that holds the login in another letter case keeps the spelling it holds, unless its own default login is the same account: then the token is stored in that default's spelling, and for the project default account in the project default's too. Every other spelling of the account that the machine already holds gets the new token as well, so no old copy is left behind. Every spelling the machine already holds is sent, even after one of them fails. When the project default's spelling is not held and its save does not succeed, the machine's own default's spelling is not sent either, unless the machine already holds it: once it held that one alone, the project default's could no longer be added. If any was refused the machine reads `Save failed`, else if any had no answer it reads `Not confirmed`, and entering the token again sends them all, the project default's first. When the last machine has answered, the token is cleared from the page, whatever the answers, and each machine reads one of these:

- `Token saved`: it stored the token.
- `Save failed`, with the reason. Click **Retry** on its row, or **Retry failed machine** above the list, which reads **Retry failed machines** when several failed, and enter the token again. Only the machines that failed are ticked. If a machine that failed goes offline, it reads `Offline`, and **Retry** is back when the machine is.
- `Not confirmed`: no answer came back. It is counted as neither saved nor failed, and the row goes back to its reported status when the machine reports again. When the machine needs the token under more than one spelling, a report that shows one of them arriving does not settle the others, so the row can keep reading `Not confirmed`. Enter the token again to be sure of every spelling, or reload the page to see the reported status.

A spelling that was held back was never sent, so its row keeps the status of the save that failed, `Save failed` if it was refused or `Not confirmed` if no answer came, through every report until the machine shows that spelling or you send the token again.

Leaving or reloading the page stops the machines not yet reached. A machine that joins the fleet later needs the token entered again.

### Tokens for other services

A token stored under **GitLab**, **Bitbucket** or **Other services** is for cloning and fetching projects on that host. A machine that holds one uses it for a project there only when the project's repo address starts with `https://`, has no port and no password in it, and its factory is off. Every other project on that host does not use this token. [Projects](getting-started.md#projects) says which token is used when there are several. Nothing else uses it: the factory, issues and pull requests work with GitHub only.

| Service | What to type | The token |
|---------|--------------|-----------|
| **GitLab** | **GitLab login**, for gitlab.com | **Personal access token** |
| **Bitbucket** | **Bitbucket account**, for bitbucket.org | **API token** |
| **Other services** | **Service hostname**, such as `git.example.com` | **Access token** |

Adding an account, giving its token to more machines, **Retry** and the status list work as they do for GitHub, with these differences:

- Under **Other services** the button reads **Add service**.
- What you type is stored in lowercase, so each account has one spelling.
- A GitLab login or a Bitbucket account is letters, digits, `-`, `_` and `.`, at most 255 characters. A hostname has no `https://`, port or path, and cannot be `github.com`, `gitlab.com` or `bitbucket.org`. A name that cannot be used says so under the field, and nothing can be sent.
- There is no project default among these accounts.
- A machine whose Foundry is too old to hold these tokens reads `Update needed` and has a lock, even when it can take a GitHub token.

To remove a token, click **Remove token** in the machine's row, then **Remove**. The row reads `Removing…`, then `No token`. If it reads `Remove failed`, the reason is under it. If it reads `Not confirmed`, the machine did not answer, so the token may already be gone: the row corrects itself when the machine next reports without it. In both cases the token still counts as held, and you can click **Remove token** to try again. An account that no machine holds any more leaves the list. Its machines stay on the page, reading `No token`, until you choose something else. A GitHub token cannot be removed from this page.

## Vims

**Settings → Vims** holds the settings of the one host runs can build on besides the fleet's machines. [Runs on Vims](factory.md#runs-on-vims) says how a run behaves there.

![Settings → Vims with the pool's use, its settings and each machine's token](images/settings-integrations.png)

**Pool capacity** shows how much of the vCPU limit is in use now. The bar has one part for each workspace running on Vims, with its issue and size below, and what is still available. A workspace with no issue, such as one started by hand, shows its own name instead. After you lower the limit, the use can be above it: the card shows the true number and a full bar. When Foundry cannot tell the use, for example because Vims cannot be reached, the card says why and shows no number.

**Project overflow** opens **Settings → Projects**, where you choose which projects run on Vims when the fleet is full.

**Host settings** holds three settings:

- **Login**. The one GitHub login Vims runs act as. It starts empty. Clear it and save to remove it. A project already on Vims then makes no new claims on Vims until the login is set back, as after any change of the login.
- **vCPU limit**. Vims's account quota. The vCPU of every Vims project's running workspaces counts against it. It must be a whole number, 1 or more. [Machines](machines.md#vims-pool) lists the same workspaces with what waits for room.
- **Relay**. Marks new claims on Vims as relay runs, which build in a session you can open once relay sessions ship. While it is on, or while a relay run has not ended, a machine on an older build cannot join. Turning it off marks new claims as headless again and lets relay runs finish.

These wait in the bar until you save them. Vims also needs a token on each machine that talks to it. **Tokens by machine** lists each machine with `Token set`, `No token stored` or `unknown`. Click **Set token** or **Manage** to land on that machine's **Vims token** field. See [What a machine keeps](#what-a-machine-keeps).

## This browser

What you choose here is kept in this browser only. Other browsers and other people keep their own. Every choice takes effect the moment you make it.

### Notifications

How you hear about a session that finishes its turn or needs you while you are not looking at it: **Cards in the page**, **Desktop alerts** and **Catch-up when you come back**. Each shows `On` or `Off` beside its switch. Under **Desktop alerts**, the page says when your browser does not allow them, such as `Browser permission not asked yet`. The tab's title and icon, and what a screen reader hears, are always on. [Notifications](board.md#notifications) says what each one does.

### Theme

Under **Theme**, pick **Dark**, **Light** or **System**. **System** follows the device's colour scheme, and changes with it while the page is open; the line under the choices says which way the device is now. On a phone the three are plain buttons in one row. On a wider window each choice is a small picture of Foundry in that theme's colours, **System**'s half light and half dark, and the choice you pick opens out from its picture. It is the same choice as **Switch to light theme** or **Switch to dark theme** in the jump palette, so a change in either place shows in the other. Under **System**, the palette command picks **Light** or **Dark** and stops following the device.

### Keyboard

The keys that work anywhere in Foundry. You cannot change them here. **All shortcuts →** opens the list of every key, grouped by where it works, as `?` does from anywhere outside a field or the terminal. [Keyboard](sessions.md#keyboard) has the list.

## When nobody is watching

**When nobody is watching →**, at the foot of **This browser**, or after **Notifications** on a phone, opens this page. It is for every machine and browser, not only this one. Once it has been saved, the line beside that button shows the digest's time and the webhook, such as `digest 07:30 · webhook on 2 of 3`. **This browser →** goes back. The page sets what Foundry sends to a webhook, so that someone hears about work that ran while no page was open:

- **Morning digest**: **Send at**, with its **Zone**. Once a day at that time, Foundry posts what the fleet did since the last digest. It shows 07:30 in your browser's zone until you choose another.
- **Send to the webhook**. What is posted as it happens: **Session waiting for you**, **Session stuck** and **Session failed**, which are for scheduled sessions only, then **Run stuck**, **Run needs info** and **Scheduled session over its limit**. All six are ticked until you choose.

Nothing is sent until these have been saved once. Until then the page says so, and **Turn on** saves them as shown. Saving a change does the same. A change waits in the bar until you save it. Below them, **Webhook destinations** says for each machine that can act as coordinator whether its webhook is `Set`, `Not set` or `Unknown`. The coordinator comes first, then the machines with no webhook. With more than two, **Machines →** beside **Other machines** opens the rest. **Set webhook →** or **Manage** opens that machine's page, where you set its **Notification webhook**. On a phone, tap `Set`, `Unknown` or **Set webhook** beside a machine to open its page, and tap the count beside **Other machines**, such as `1 not set · 2 set`, to open the rest. Only the acting coordinator posts, so set the webhook on every machine that may take over. If the acting coordinator has none, nothing is posted, and the line beside **When nobody is watching →** on **This browser** ends in `not on the coordinator` when another machine has one, or reads `no webhook` when none does.

## Labs

New features you can try before they change Foundry for everyone. Every experiment starts off. Its switch saves at once, and you can turn it off at any time.

The first experiments on the page are for this browser only. The top of the page says how many of them are on, such as `1 of 2 enabled`. If the browser refuses to store the choice, it lasts until you reload the page.

**What this unlocks** names the waiting issues under each blocker on the board, whichever column it is in. A blocker that itself waits on another issue shows only how many wait on it. Without the experiment, **Up next** shows only how many there are. The page has a preview of it. While it is on, **Open the board** takes you to the column with the first names. While it is off, it takes you to **Up next**. [Set what is up next](board.md#set-what-is-up-next) says how to read the names.

**Click away to close** closes a card's peek when you click empty space on the board, such as the gap between two columns. `Esc` and the close button still work. **Open the board** takes you there. The peek stays open while you select text in it, and while it holds text you typed and did not send or a council finding you ticked. [Peek at a card](board.md#peek-at-a-card) has more.

**On every machine** holds the experiments the whole fleet shares. They are not in the count at the top, and a choice here is everyone's.

**Detailed sessions** shows each command, its output and a summary of Claude's thinking in session terminals, instead of folding them into one line. It covers every Claude session Foundry starts on your machines: yours, scheduled ones, factory builds, reviews, council seats and the Director. It applies to sessions started from now on, and a session that is running doesn't change until it is resumed. Codex, Antigravity and Grok sessions, and anything on Vims, stay as they are. When the change can't be saved, the switch goes back and the page says why. While the acting coordinator is too old for the setting, the switch is locked and says so.
