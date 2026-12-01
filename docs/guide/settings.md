# Settings

Settings holds what you can change in Foundry, in one place. Some settings belong to the whole fleet, such as a machine's limits or the factory's model, and every machine sees the change. Others belong to the browser you have open, such as the theme, and change nothing for anyone else.

![Settings open on Factory: the categories on the left with a line of values under each, and the factory's settings on the right](images/settings-overview.png)

## Open Settings

- Click the sliders icon at the right of the top bar, on every page.
- Press `Cmd+,` on a Mac, `Ctrl+,` elsewhere. It does nothing while you type in a field or in the terminal.
- In the jump palette, pick **Settings**, or **Settings: Machines** and so on to open one category.

Some links open one category or page directly. While a release waits, the sliders icon carries a blue dot and opens **Machines**. **Settings** on a machine's card in the machines view opens that machine's page. On the Factory view, the line of settings under the head opens **Factory**, and each project's **Factory settings** opens that project in **Projects**.

Settings takes the place of the board, under the top bar. **Board** or **Foundry** in the top bar takes you back. On a phone, **Board** is in the bottom bar.

## The categories

The list on the left has two groups:

- **Fleet**: **Factory**, **Projects**, **Schedules**, **Skills**, **Machines** and **Integrations**. A change here applies to every machine.
- **This browser**: **Notifications**, **Appearance** and **Keyboard**. A change here stays in this browser.

Under each category, a line shows its current values, so you can check a setting without opening its page. For example, **Projects** reads `2 projects · factory on 0`, **Schedules** reads `2 schedules · 1 paused`, or `None` with none, **Skills** reads `12 skills`, or `None`, **Machines** reads `3 machines · 1 offline`, **Notifications** reads `cards · catch-up`, or `all off` with all three off, and **Appearance** reads `dark`. **Factory** shows the factory's settings on one line. **Keyboard** has no line.

Under **Machines**, each machine has its own entry, marked `offline`, `update ready` or `coordinator` when one of those applies. Click one to open that machine's page.

On a narrow screen the categories are one row that scrolls sideways above the page, without the lines of values or the machine entries. Reach a machine's page from **Machines** there.

## Save your changes

Foundry does not send a fleet setting as you type. Each edit goes into a bar at the foot of the page, as old → new, such as `3 changes · Max sessions none → 3 · Max load per core none → 1.5 · Min free disk (GB) none → 10`. The row you changed is marked at its left edge. Click **Save 3 changes** to send them all, or **Discard** to drop them. If Foundry refuses a change, the reason shows beside it, or beside Save, and the change stays in the bar.

A field you have not touched follows the fleet's settings as they change. If someone else changes a field you are editing, its row says so and gives the new value, and Save reads **Look again**. Press it, check the row, then press Save.

If you try to leave the page, or close the tab, with changes not saved, Foundry asks first: `You have unsaved changes. Leave and lose them?`

This browser's settings save the moment you change them. So do the coordinator order arrows under **Machines**.

## Factory

The settings every project's factory runs with: **Pause claims**, **Model**, **Effort**, **Runs at once**, **Gates at once**, **Poll interval** and **Feedback interval**. [Settings for the whole fleet](factory.md#settings-for-the-whole-fleet) says what each one does.

## Projects

**Settings → Projects** is where you manage projects. A project is a repo and a name, shared by every machine. Each project has a block with its name, its repo, **Remove**, and its factory settings:

- **Factory**. A switch that reads **Factory off** or **Factory on**. With it on, the factory builds the project's labelled issues.
- **GitHub logins**. The logins the project's claims and pull requests act as, in order, separated by commas or spaces. The first one the coordinator holds a token for acts, and the others stand in when it holds none for the earlier ones. Where the coordinator holds the GitHub App of the repo's owner and the App is installed on the repo, the factory's own GitHub calls go through the App instead. Leave it blank when you turn the factory on, and the factory takes the coordinator's default login.
- **Pause claims**. Stops the project from claiming new issues. Runs already going carry on.
- **Priority**. **High**, **Normal** or **Low**: the project's share of the fleet beside the others'. A free machine goes to the project furthest below its share, so High takes about twice Normal's share, and Low about half. A project that never set one is Normal. A machine on an older Foundry that relays or saves a project's setting puts its priority back to Normal, so set it again once every machine is updated.

![Settings → Projects with docs-site's factory on with the logins docs-bot and ops-bot, each held on studio, and billing-api turned on with the login shop-bot, waiting in the bar as 2 changes](images/settings-projects.png)

These four wait in the bar at the foot until you save them, such as `2 changes · billing-api factory off → on · billing-api logins (none) → shop-bot`. Save sends each project you changed. If Foundry refuses one, the reason shows beside its field and the change stays in the bar. [Turn a project's factory on](factory.md#turn-a-projects-factory-on) says what a project needs first.

While a project's factory is on, a line under its logins says, for each login, which machines hold a token for it, such as `docs-bot · held on studio`. It can also name machines the login is `not on`, and machines it is `unknown on` because they have not said. Click a machine's name to open its page, where you can add the token. When no online machine reports holding the login, the line turns amber and reads `No online machine reports holding this login.`

**Remove** asks first. Click **Remove from every machine** to confirm, or **Cancel**. Foundry refuses while a live workspace made from the project exists, and says why beside the project.

Under the projects, **Add a project** takes a **Name** and a **Repo URL**. Click **Add**, and the new project is picked in the task box. If Foundry refuses, the reason shows under the form and what you typed stays.

**Remove** and **Add** are sent at once, not through the bar. The **Projects** dialog in the task box is a shortcut to the same list. See [Projects](getting-started.md#projects).

## Schedules

**Settings → Schedules** lists every scheduled task in the fleet. You make one by choosing **Repeat** in the New task dialog. Each row shows:

- the first line of the task;
- its project, or `project removed`;
- when it runs, in its zone, such as `Weekdays at 09:00 · Australia/Brisbane` or `Every week on Mon at 09:00 · Europe/London`;
- `Next run Tue 1 Dec, 09:00`, `Paused`, or `—` when it will not run;
- `Last fired Mon 30 Nov, 09:00`, or `Never fired`. A run that fired may still be waiting for a machine with room.

**Pause** stops a schedule from starting runs. **Resume** starts it again from its next time, and skips the times that passed while it was paused. A schedule whose project was removed runs no more, and has no **Pause**.

**Remove** asks first. Click **Remove schedule** to confirm, or **Cancel**. A removed schedule is gone from every machine.

Pause, Resume and Remove are sent at once, not through the bar. If Foundry refuses one, the reason shows on the schedule's row.

## Skills

In **Settings → Skills**, the skills you add are kept for the whole fleet, each named by its slash command `/foundry:<name>`. Sessions do not get added skills yet; a later release delivers them.

**Add skills** opens a folder picker. It works in Chrome or Edge, with Foundry open at `localhost` or over HTTPS; elsewhere the button is off and says so. Pick one skill folder, the folder holding `SKILL.md`, or a library folder: each folder in it that holds `SKILL.md` is a skill. Foundry reads the folders without changing them and leaves out `.git`, `node_modules`, `.venv`, `__pycache__` and `.DS_Store`.

Before anything is sent, a row per skill shows its folder, its name when that differs, its size, and one of:

- `new`;
- `replaces`, when a skill of that name is already in the library, or earlier in the same pick;
- `refused`, with the reason: over 10 MB or 2,000 files, with its five largest files, or a file path Foundry cannot store, named.

`Name checked on import` means Foundry could not read the name from `SKILL.md`; the machine reads it when you import.

**Import** sends the rows that are not refused, one at a time, as `2 of 5`. A skill the machine refuses shows why, and the rest go on. This browser remembers which folder each imported skill came from.

Each skill in the library shows its name, the first line of its description, its size, and its command with **Copy**. When the browser does not allow copying, **Copy** selects the command for you to copy. **Remove** asks first. `Duplicate name` marks a skill when a newer one has the same name.

## Machines

**Settings → Machines** holds what spans the fleet: the coordinator order, **Add machine**, and the install of a waiting release. Each machine's own settings are on its page.

![Settings → Machines with one machine in the coordinator order, the Add machine button and Install the waiting release](images/settings-machines.png)

### Change the coordinator order

**Coordinator order** lists the machines in the order they take the coordinator role. The first machine online in this order coordinates the fleet, and **Coordinator** marks the one that does now. Each name opens the machine's page.

With two or more machines, click a machine's ↑ or ↓ to swap it with its neighbour. The change is sent at once. The arrows wait until the new order shows before they take another move. Each card in the machines view shows its place, such as `Coordinator order 1 of 2`.

### Add a machine

Install `foundryd` on the new machine first, and make sure it is on the same Tailscale network as the fleet. [Add a machine](../install.md#add-a-machine) has the commands.

1. Click **Add machine**.
2. Type the new machine's Tailscale name, for example `build-box`, or its Tailscale address, and click **Add**.
3. The dialog shows one command to run on the new machine. Click **Copy** and run it there. The code works once and expires in 10 minutes. Where the browser cannot copy, as on a Tailscale address, **Copy** selects the command instead, and you press `Ctrl+C` or `⌘C`.
4. The dialog says `Waiting for build-box to join…`, then `build-box joined` once it has. The machine then shows in the coordinator order, and its card in the machines view.

If Tailscale does not know the name, the dialog says so and keeps what you typed. It refuses the same way for a name a machine in the fleet already has, or one that resolves to a machine already in the fleet. Closing the dialog forgets the command. Open it again for a new code.

The new machine shows under its own Tailscale name, which can differ from what you typed. Rename it on its page if you want something else.

### Install a waiting release

Each machine looks for a newer release on its own and keeps it waiting until you install it. While one waits, the sliders icon in the top bar carries a blue dot. Click it to come here.

**Install the waiting release** lists each machine with a release waiting, ticked, and the release for it. The machine serving the page reads `this machine, last`. Untick any you want to leave out and click **Install**. Each machine installs its release and restarts, and its terminals keep running. The machine serving the page goes last, so its restart cuts off no other install. Each row then says what became of its install, such as **Restarting** or `Running v0.9.1`, and **Done** puts the list back. **Install** waits while an install is still out, or while the machine serving the page restarts, and says so.

With nothing waiting, the list says `No machine has a release waiting.` [Updates](../install.md#updates) has the rules.

### A machine's page

A machine's page has its name as its title, and these sections, in this order:

- **Update**, only while a release waits on the machine.
- **In the shared settings**: its name and its limits.
- **Kept on this machine**: the GitHub logins and gateway keys the machine holds in its own secret store.
- **Remove from the fleet**, except on the machine serving the page, and on a machine not in the machine list yet.

![A machine's page with three limits typed and the bar at the foot listing the 3 changes, with Discard and Save 3 changes](images/settings-machine.png)

Under **Update**, the page says `v0.9.1 is ready`, with **Install**, which installs it on this machine alone. On the machine serving the page it first warns that the machine restarts, and that the page reconnects once it is back.

A machine the fleet does not have says so, with a link back to **Settings → Machines**.

### Rename a machine

Type the new name in **Name**, then click **Save 1 change** in the bar. The new name shows on every machine once the fleet has it.

A machine that has not joined the machine list yet cannot be renamed or given limits. The page says so, and its fields are locked.

### Set a machine's limits

Limits keep a machine from taking more work than you want. They apply when Foundry picks the machine for a task. See [Let Foundry choose a machine](machines.md#let-foundry-choose-a-machine).

- **Max sessions**. Foundry skips the machine while it has this many sessions or more. 0 pauses the machine: see [Pause a machine](#pause-a-machine).
- **Max load per core**. Foundry skips it at this load per core or more.
- **Min free disk (GB)**. Foundry skips it with less free disk than this.

Give all three, then save them from the bar. **Clear limits** empties the fields, and the bar shows that as one change, `Limits … → none`. Foundry refuses a value that does not fit, such as a fraction of a session, a load of 0 or a blank field, and the row says why. You can change the limits while the machine is offline, because the fleet's coordinator keeps them.

The machine's card then shows them, such as `At most 3 sessions · load 1.5 per core · 10 GB disk free`, or **No limits**.

### Pause a machine

Pause a machine when runs placed on it keep failing, for example because its service lost a setting, or when you want it to finish its work and take no more. Set **Max sessions** to 0, give the other two limits, and save. Placement then starts no new runs there, and no task you let Foundry choose a machine for. A task you start on the machine by name still starts, and runs already on the machine carry on.

A pause does not stop gates. A gate starts no session, so the factory still sends gates to a paused machine, and since a paused machine is often the idlest, a gate may well go there. If gates fail there too, also set **Max load per core** below the machine's load, for example 0.001: Foundry skips a machine at its load limit for gates as well as runs. Set it back when the machine is fixed.

The machine's card and its page say **Paused** while its session limit is 0.

To resume, set **Max sessions** back to what it was, or click **Clear limits** and save. Foundry does not remember the limit from before the pause, so note it first.

### What a machine keeps

Under **Kept on this machine**, the page shows what the machine holds in its own secret store. Unlike its name and limits, these stay on that machine, and you change them one at a time, with no bar.

![A machine's page scrolled to Kept on this machine: two GitHub logins, one marked default and one with Make default, the Add token form, and the gateway key Set and the gateway management key Not set](images/settings-machine-kept.png)

- **GitHub logins**. Each login the machine holds a token for, with `default` beside the machine's default login, which a project turned on with a blank login takes while this machine is the coordinator. **Make default** makes another login the default. A default login with no token reads `default, no token held`.
- To add a token, type the **Login** and the **Token**, then click **Add token**. The page says `Token stored for docs-bot.` Both fields clear when you send, whatever the answer, and the token is shown nowhere.
- **Keys**. **Gateway key** and **Gateway management key**, each `Set` or `Not set`. Type a new key and click **Set**, or **Replace** for one already set. Sessions that start after a new gateway key use it, and running sessions keep the old one until they end, so revoke the old key at the gateway.

The machine serving the page can always be changed here. Another machine can be changed only while it is online and runs a Foundry new enough to take the change. Otherwise a banner says why, such as `build-box is offline. Its tokens and keys can be changed when it is back. What it keeps shows as last reported.`, and the section shows its last values with no controls. A machine that is older says `Changing this from here needs a newer Foundry on build-box.`, and adds `Install the update above.` when one is waiting.

### Remove a machine

On the machine's page, click **Remove from fleet**, then **Remove from fleet** again in the dialog. The dialog warns that the machine will be cut off from every machine and cannot join again under its current identity. Its workspaces stay on its own disk.

You cannot remove the machine serving the UI you have open, so its page has no such section. Open the UI of another machine in the fleet to do it. [Remove a machine](../install.md#remove-a-machine) says what happens to the removed machine.

A removal cannot be undone, and for now a removed machine cannot rejoin.

## Notifications

How you hear about a session that finishes its turn or needs you while you are not looking at it: **Cards in the page**, **Desktop alerts** and **Catch-up when you come back**. **Browser permission**, under desktop alerts, says what your browser allows. The tab's title and icon, and what a screen reader hears, are always on. [Notifications](board.md#notifications) says what each one does.

## Appearance

Under **Theme**, pick **Dark** or **Light**. It is the same choice as **Switch to light theme** or **Switch to dark theme** in the jump palette, so a change in either place shows in the other.

## Keyboard

Every key Foundry answers, by where it works. You cannot change them here. `?` shows the same list in a sheet from anywhere outside a field or the terminal. [Keyboard](sessions.md#keyboard) has the list.
