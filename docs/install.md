# Installing foundryd

`foundryd` runs as a service on each machine. It starts at login on macOS and at boot on Linux, comes back if it stops, and downloads release tags, which install when picked in the UI.

## What you need

- Tailscale, signed in. The daemon listens on the Tailscale address and on localhost only.
- `gh`, logged in to any GitHub account. `original-solutions/foundry` is public, and the daemon uses `gh` to find and download new releases.
- Claude Code on the `PATH` of the user that runs the service. On a machine without it, signing in to a Claude account installs it, as below.
- To run Codex sessions on the machine: Codex CLI, on the `PATH` of the same user. A machine without it still runs Claude Code, and **New session** says `Codex is not installed on <machine>.` Sign in to Codex from **Settings → AI accounts** ([AI accounts](guide/settings.md#ai-accounts)), not with `codex login` in a shell: Foundry does not use the sign-in in `~/.codex`.
- Optional, to run Antigravity sessions on the machine: Antigravity CLI (`agy`) 1.6.4 or later, on the `PATH` of the same user. A machine without it still runs Claude Code and Codex. Sign in from **Settings → AI accounts**, or as that user with `agy` in a shell: Foundry uses the one Google account that `agy` is signed in to. A fleet that several people share must not run it on one person's plan ([Antigravity](guide/settings.md#antigravity)).
- Antigravity on a Linux machine with no keyring, such as most servers: there is nothing to set up. `agy` then keeps its sign-in in a file, and reads that file only when `SSH_CONNECTION` is set. Foundry sets it to `1` for the sign-in, for its checks and for the sessions. In a shell on that machine that you did not open over SSH, run `SSH_CONNECTION=1 agy` to use the same sign-in.
- Optional, to run Grok sessions on the machine: Grok Build (`grok`) 1.0.116 or later, on the `PATH` of the same user. A machine without it still runs the other agents. Sign in only from **Settings → AI accounts**, not with `grok login` in a shell: Foundry does not use the sign-in in `~/.grok`. A fleet that several people share must not run it on one person's plan ([Grok](guide/settings.md#grok)).
- You need not install a provider's CLI by hand. When you sign in to an account from **Settings → AI accounts** on a machine that lacks its CLI, the sign-in terminal first downloads the vendor's own installer and runs it, then goes on to the sign-in. The installers are `https://claude.ai/install.sh` for Claude Code, `https://chatgpt.com/codex/install.sh` for Codex, `https://antigravity.google/cli/install.sh` for Antigravity and `https://x.ai/cli/install.sh` for Grok. Each puts the CLI in `~/.local/bin` of the user that runs the service, without `sudo`, and may edit the user's shell profile. Grok's also links the name `agent` there, in place of any other `agent` in that folder, unless the Cursor CLI has recorded that the name is its own. It also writes to that user's own `~/.grok`: its download, its shell completions, and an `installer` entry in `~/.grok/config.toml`, which it creates when there is none. Its fish completions go in `~/.config/fish/completions`. The machine needs `curl`. The daemon adds `~/.local/bin` to the end of its own `PATH` when it starts, so it finds the CLI with no change to the service and no restart.
- On a Linux machine that takes factory runs: `bwrap`, `socat` and unprivileged user namespaces. See [Factory runs on Linux](#factory-runs-on-linux).

## Get the binary

Download a release. The asset name is `foundryd-<arch>-<os>.tar.gz`, for example `foundryd-aarch64-macos.tar.gz` or `foundryd-x86_64-linux.tar.gz`.

```sh
gh release download <tag> --repo original-solutions/foundry --pattern 'foundryd-<arch>-<os>.tar.gz'
tar -xzf foundryd-<arch>-<os>.tar.gz
```

The archive holds `foundryd` and `foundry-holder`. Keep them in the same folder.

Or build from source:

```sh
npm --prefix web ci && npm --prefix web run build && cargo build --release
```

The two binaries are then in `target/release/`.

## Before you install

A gateway is optional. No gateway: sign in from Settings › AI accounts, or run `claude auth login` as the user foundryd runs as, and leave `FOUNDRY_GATEWAY_URL` unset. Claude Code sessions then run on the account their start chose, and the gateway steps below are skipped. Codex and Grok sessions run on the account their start chose with or without a gateway, and Antigravity sessions on the Google account that `agy` is signed in to. A login made with `claude auth login` is listed in Settings › AI accounts as that machine's default login.

With no gateway, the daemon checks the machine's default login (`~/.claude`, or `CLAUDE_CONFIG_DIR` from the service) when it starts and every 5 minutes, and while that check does not answer logged in the machine lists a **Claude Code logged out** item. The item is not listed while sessions start on an account signed in from Settings › AI accounts. Each session start checks the sign-in its start chose, in that account's own directory, and a start whose sign-in is not Ready is refused with the reason ([ai-accounts.md](specs/ai-accounts.md), A6).

With a gateway, set its address in the shell you install from. `install` writes it into the service.

```sh
export FOUNDRY_GATEWAY_URL=https://your-gateway.example
```

Store the gateway key. The command reads one line from stdin.

```sh
./foundryd secret set gateway
```

When the gateway is CLIProxyAPI, store its management key the same way, so the daemon can read the health of its accounts. Store it only then. A gateway with no `gateway-management` key, such as a provider's Anthropic-compatible endpoint, shows no health: the daemon sends it no health read and lists no item for it.

```sh
./foundryd secret set gateway-management
```

Do this before you start the service. With `FOUNDRY_GATEWAY_URL` set and no `gateway` key, the daemon refuses to start sessions, unless `FOUNDRY_GATEWAY_KEYS` is `issued` or `issued-or-static`: sessions then take keys the gateway issues.

A gateway with a Foundry issuer can give each session a key of its own that lasts at most an hour. To use one, enroll the machine first. This prints one line, `<machine id> <public key>`, which the gateway's operator enrolls on the gateway:

```sh
./foundryd keys show
```

Then set how sessions get their keys in the shell you install from. `install` writes it into the service, and keeps it from the existing one when your shell does not set it, as it does `FOUNDRY_GATEWAY_URL`.

```sh
export FOUNDRY_GATEWAY_KEYS=issued
```

`FOUNDRY_GATEWAY_KEYS` takes one of three values. Any other stops the daemon at start with a line that names the three.

- `static`: each session gets the stored `gateway` key. This is also what an unset or empty variable means, and the value for a gateway with no Foundry issuer.
- `issued`: each session gets keys the gateway issues, and neither `gateway` nor `gateway-management` is used. When the gateway refuses, sessions do not start, and the refusal says why.
- `issued-or-static`: as `issued`, but when the gateway does not issue a key the session starts on the stored `gateway` key. It is an opt-in, for while a fleet moves to `issued`. Its risk: a key in a session's environment can be copied and spends the whole pool until it is replaced everywhere. A machine the gateway has revoked never falls back to that key.

The gateway's address can also be stored on the machine, as an `http` or `https` URL, with `./foundryd secret set gateway-url`. `FOUNDRY_GATEWAY_URL` in the service wins over it. Each session start reads the stored URL afresh, so no restart is needed. `./foundryd secret clear gateway-url` clears it: sessions then use `FOUNDRY_GATEWAY_URL` when the service sets it, and Claude Code's own login when it does not.

To clear either key, run `./foundryd secret clear gateway` or `./foundryd secret clear gateway-management`. Clearing stores an empty value, which the daemon takes as not set, and clearing a key that is not set succeeds. Unless `FOUNDRY_GATEWAY_KEYS` is `issued` or `issued-or-static`, a running `foundryd` reads `gateway` from the store for each new session, so once it is cleared the next session it starts fails with "the secret gateway is not set", without a restart. A running `foundryd` keeps checking the gateway with a `gateway-management` key it already holds until its next restart, or until the gateway refuses that key, and `secret clear gateway-management` says so. **Clear** on the machine's page in **Settings → Machines** reaches the running daemon at once, the held management key included: under **Kept on this machine**, click **Replace** on the key's row, then **Clear**, and confirm. Either way only the machine's secrets file changes: a Mac that once ran a keychain-era release still holds old copies in its login keychain under service `foundry`, which you delete by hand.

To use a Vims host, store its access token the same way with `foundryd secret set vims`. No restart is needed. It can also be stored from the machine's page in **Settings → Machines**: under **Kept on this machine**, click **Set** on the **Vims token** row.

`install` keeps `FOUNDRY_GATEWAY_URL` from the existing service file when your shell does not set it. To take a machine off its gateway, unset it in your shell, remove `FOUNDRY_GATEWAY_URL` from that file, and run `install` again as [Change a setting](#change-a-setting) says, so the service restarts without it. A `gateway` key left in the secret store is then not used.

`install` also copies `PATH`, `FOUNDRY_PORT` and `CLAUDE_CONFIG_DIR` from your shell when they are set. When you install again, a variable your shell does not set keeps its value from the existing service, as [Change a setting](#change-a-setting) says. The data directory is `FOUNDRY_HOME`, or `~/.local/share/foundry`.

## macOS

```sh
./foundryd install
```

This copies both binaries to `<home>/versions/<version>/`, points `<home>/current` at that folder, and writes the launchd agent to `~/Library/LaunchAgents/io.github.original-solutions.foundryd.plist`. It then loads the agent. The service runs `<home>/current/foundryd run`.

The log is `~/Library/Logs/foundry/foundryd.log`. When it is over 64 MiB as the daemon starts, the daemon moves it to `foundryd.log.1`, replacing the one before, and starts a new one.

## Open the UI

The daemon serves the UI at its own address, `http://127.0.0.1:7433/` (or `FOUNDRY_PORT`). To open it in your browser:

```sh
foundryd dashboard
```

It prints the address, then opens it with `open` on macOS or `xdg-open` on Linux. It reads `FOUNDRY_PORT` from the shell you run it in, so give it the value you gave `install`. Run it from `<home>/current/`, or link `<home>/current/foundryd` into a folder on your `PATH`.

It exits 1 when no daemon is running there, and when it cannot open a browser. A Linux server with no desktop is the second case: `127.0.0.1` there is the server itself, so open the UI from your own machine at the server's Tailscale address instead: `http://<tailscale address>:7433/`, or the `FOUNDRY_PORT` you gave `install`.

## Linux

Run `install` as the user that will run the service. Never as root: Claude Code refuses its permission mode as root, and `install` refuses to run as root.

```sh
./foundryd install
```

This places the binaries as on macOS and writes the unit to `<home>/foundryd.service`. It then prints the lines that install it. Run them:

```sh
sudo install -m 644 <home>/foundryd.service /etc/systemd/system/foundryd.service
sudo systemctl daemon-reload
sudo systemctl enable foundryd
sudo systemctl restart foundryd
```

The unit runs as your user. Read the log with `journalctl -u foundryd`.

The unit sets `OOMPolicy=continue`: when the kernel kills one process for lack of memory, such as a compile in a session, `foundryd` keeps running. A machine set up before this line was added keeps its old unit, because an update replaces the binaries and not the unit. systemd then stops the whole service on such a kill and starts it again 10 seconds later. To bring the unit up to date on such a machine:

1. Update the machine to a release that writes the line.
2. As the service user, run `install` from the installed version, with `FOUNDRY_HOME` set if you use it:

   ```sh
   <home>/current/foundryd install
   ```

3. Run the `sudo` lines it prints. The last one restarts the daemon. Terminals keep running.
4. Check the unit. This prints `OOMPolicy=continue`:

   ```sh
   systemctl show foundryd -p OOMPolicy
   ```

`install` writes the whole unit again. From the old one it keeps only `FOUNDRY_GATEWAY_URL`, `FOUNDRY_GATEWAY_KEYS`, `PATH`, `FOUNDRY_PORT` and `CLAUDE_CONFIG_DIR`, each only when your shell does not set it ([Change a setting](#change-a-setting)). Any other variable or line you added to the unit by hand is lost. Before step 3, move each one to a drop-in with `sudo systemctl edit foundryd`, which `install` does not change.

### Factory runs on Linux

A Linux machine that takes factory runs needs `bwrap`, `socat` and unprivileged user namespaces, which Claude Code's sandbox uses. On Debian and Ubuntu:

```sh
sudo apt install bubblewrap socat
```

The daemon runs without them, and the machine still takes manual sessions and tasks. It is held from factory work: it takes no factory build, no gate session and no council review. An issue waiting for a machine shows the reason as "the sandbox cannot start on this machine: it needs bwrap, socat and user namespaces", and `journalctl -u foundryd` says which check failed. The daemon checks every minute, so it needs no restart once they are there.

A machine on a `foundryd` from before this check, a Mac included, takes no factory build, no gate session and no council review either. Its reason is "its foundryd does not say whether it can start the sandbox: update foundryd on it".

A machine below `SANDBOX_SINCE`, the build that checks each tool call of a factory session, also takes no council, arbiter, Director or Release Manager session. Its reason says it is below `SANDBOX_SINCE`. Update foundryd on it.

To check the sandbox by hand, run what the daemon runs, as the user that runs the service. Both commands must exit 0:

```sh
bwrap --unshare-user --unshare-pid --dev-bind / / --proc /proc unshare -Ur true
socat -V
```

A Mac needs none of these and is not checked for them.

A check from outside Foundry runs in `bwrap` as well, in a sandbox of its own, so a Mac runs no checks.

#### Ubuntu

This section covers Ubuntu 26.04 only. On stock Ubuntu 26.04 the first command above fails even with both packages installed: AppArmor's `bwrap-userns-restrict` profile denies every capability to what `bwrap` starts, so Claude Code's sandbox cannot make its nested user namespace. Two files allow it for what `bwrap` starts and leave `kernel.apparmor_restrict_unprivileged_userns` at 1.

Ubuntu 24.04 also restricts unprivileged user namespaces by default, but it is not covered: its AppArmor 4.0 has no `abi/5.0`, which the first file names, so the file does not load there. No steps for it have been checked. Until the check above passes on it, a 24.04 machine takes no factory build or gate session.

`/etc/apparmor.d/foundry_bwrap`:

```text
# Claude Code's sandbox makes a user namespace inside bwrap's. Ubuntu's unpriv_bwrap
# denies every capability to bwrap's children, which stops it. This profile is
# unpriv_bwrap with only the capabilities below allowed.
# /etc/apparmor.d/local/bwrap-userns-restrict sends bwrap's children here.
# Undo: delete both files, then
#   apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict
#   apparmor_parser -R on a copy of this file
abi <abi/5.0>,

include <tunables/global>

profile foundry_bwrap flags=(attach_disconnected,mediate_deleted) {
  allow file rwlkm /{**,},
  allow network,
  allow unix,
  allow ptrace,
  allow signal,
  allow mqueue,
  allow io_uring,
  allow userns,
  allow mount,
  allow umount,
  allow pivot_root,
  allow dbus,

  allow pix /** -> &foundry_bwrap,

  allow capability sys_admin,
}
```

`/etc/apparmor.d/local/bwrap-userns-restrict`:

```text
priority=1 allow pix /** -> &bwrap//&foundry_bwrap,
```

Load them in this order, then run the check above again:

```sh
sudo apparmor_parser -r /etc/apparmor.d/foundry_bwrap
sudo apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict
```

A machine with Ubuntu's MySQL server needs one more file. In a build session, `/usr/sbin/mysqld` runs under its own profile and the sandbox's together, and its own takes no signal from inside the sandbox. Without these rules, `mysqld` does not stop when told to, and `mysqld --initialize-insecure` never exits. Add them to `/etc/apparmor.d/local/usr.sbin.mysqld` and keep the lines already there:

```text
signal (send, receive) peer="bwrap//&foundry_bwrap",
signal (send, receive) peer="/usr/sbin/mysqld//&bwrap//&foundry_bwrap",
```

Then reload the profile:

```sh
sudo apparmor_parser -r /etc/apparmor.d/usr.sbin.mysqld
```

### Links in credential folders

On Linux and on a Mac, a factory build cannot read the folders that hold your credentials. A link inside one of them can still lead to a file it can read: when `~/.aws/credentials` is a link to `~/dotfiles/aws/credentials`, the sandbox closes `~/.aws` and not `~/dotfiles`. The daemon looks for such links in `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.azure`, `~/.kube`, `~/.config/gh` and `~/.config/gcloud` (without its `virtenv`). It reads the names and the links there and opens no file.

A machine with a link that leads out to a place a build may read takes no factory build, no gate session and no council review. An issue waiting for a machine shows the reason with the link's name: `a build may be able to read a credential on this machine: the link ~/.aws/credentials leads out to a place the sandbox does not close`. A credential folder the daemon cannot read holds the machine in the same way. Manual sessions and tasks still run.

To make the machine able again, do one of these. The daemon looks every minute, so it needs no restart.

- Put the file itself in the folder, in place of the link.
- Make the whole folder the link: `~/.aws` as a link to `~/dotfiles/aws`. On Linux the sandbox then closes the folder it leads to. The look passes this on a Mac too, but nobody has checked there that the sandbox closes it, so on a Mac use the first way.
- For a folder that cannot be read, give it back to the user that runs the service.

The look does not find everything. A hard link to a credential, a second mount of its folder, and a link made while a build runs all leave the file readable to that build. Keep such files off a machine that takes factory runs.

## Add a machine

1. Install `foundryd` on the new machine, as above. It must be on the same tailnet as the fleet.
2. Open the UI of any machine already in the fleet, open **Settings → Machines** (**Settings** in the top bar, or in the bottom bar on a phone, then **Machines**) and click **Add machine**.
3. Type the new machine's Tailscale name, for example `trilogy-mac`, and click **Add**.
4. On the new machine, run the command the dialog shows, for example `foundryd join 100.101.102.103 K7QX3M9PRT`. Run it in a shell with the same `FOUNDRY_HOME` and `FOUNDRY_PORT` you gave `install`, as `<home>/current/foundryd join …`, or as shown once `<home>/current/foundryd` is linked into a folder on your `PATH`. The code works once, within 10 minutes, and only on the machine whose name you typed. If the command says the machine could not be added to the machine list, run the same command again while the code is valid. When it names a machine that already has the name, rename that machine first. When it names one that already has the address, remove that machine first with **Remove from fleet** on its page in Settings, from the UI of another machine, and run the command again. A machine removed from the fleet has to be given a new identity before it can join again; see [Remove a machine](#remove-a-machine) for what that does. The new machine may show in the machines view all the same, when the fleet was only slow to answer, and running the command again is still what finishes the join. While **Relay** is on in **Settings → Vims**, or a relay run has not ended, the fleet does not list a machine whose build is too old for relay runs, and the command says so. Update that machine to the fleet's release, then run the command again. The same goes for a machine whose build is too old for Codex and API keys, once the fleet has had a Codex account or an API key or endpoint: the command says it `runs an older Foundry. Update it, then add it again.`
5. Restart the service on the new machine: `launchctl kickstart -k gui/$(id -u)/io.github.original-solutions.foundryd` on macOS, `sudo systemctl restart foundryd` on Linux.

The dialog says when the machine has joined, and its card shows in the machines view under the machine's own Tailscale name: the short name, even when you typed its full name or its address. There are two exceptions, and in both the card keeps the name you typed until you rename it. One is when `foundryd join` warned that it could not ask Tailscale what the machine is called. The other is an older `foundryd join`, which sends no name of its own.

Run `foundryd join` from a release at least as new as the one on the machine you join through. An older `foundryd join` still joins. But when the machine cannot be listed it says to ask for a new code, where running the same command again is what works, and it gives up after 10 seconds while the fleet may take half a minute to answer.

## Remove a machine

Open the UI of another machine in the fleet, open the page of the machine to remove (**Settings → Machines**, then its name), click **Remove from fleet**, and confirm. A machine cannot be removed from its own UI. Every machine then refuses it: each revokes its key and closes its links, and the board stops listing its workspaces, terminals and sessions. Its workspaces stay on its disk.

The removed machine is sent its removal before its links close, and stops listing itself. A removal cannot be undone: a machine that missed it, or that took an entry the removed machine wrote for itself while cut off, drops that entry as soon as it hears from a machine that holds the removal.

A removed machine has to be given a new identity before it can join again. That is not built yet, so for now a removed machine cannot rejoin.

## Change a setting

This section changes the service's own variables. The fleet's settings, such as a machine's name and limits or the factory's model, are changed in the UI: see [Settings](guide/settings.md).

`install` takes `FOUNDRY_GATEWAY_URL`, `FOUNDRY_GATEWAY_KEYS`, `PATH`, `FOUNDRY_PORT` and `CLAUDE_CONFIG_DIR` from the current shell when they are set. One the shell does not set, or sets empty, keeps its value from the existing service file, and `install` prints a line naming the variable and the file. On macOS that file is the agent's plist. On Linux it is `/etc/systemd/system/foundryd.service` when it can be read, otherwise `<home>/foundryd.service`. If the existing file cannot be read, is a binary plist, or has no `FOUNDRY_HOME`, `install` changes nothing, exits non-zero and names the file: fix it, or remove it and export the variables the service needs, then run it again.

To change a variable, export it, and `FOUNDRY_HOME` if you use it. To remove one, delete it from the file `install` names. Then run:

```sh
<home>/current/foundryd install
```

On macOS this replaces the agent. On Linux it rewrites the unit; run the `sudo` lines it prints.

## Set up the factory

A project's factory claims the `factory:ready` issues of its repo and builds each one on a machine of the fleet. [P2-factory.md](specs/P2-factory.md) says how. A machine takes a run only when it holds a token for the project's GitHub login and has the `factory-build` skill, or the project's own [build workflow](guide/build-workflows.md). A gate that runs its checks on a machine, and not in GitHub Actions, needs `factory-build` there even when the project has its own build workflow. A machine without them still runs manual sessions. A machine with no gateway runs its factory sessions on an account from Settings › AI accounts, which [Before you install](#before-you-install) says how to sign in. The factory never picks: a run starts on the first account in the order that is not disabled and has a sign-in on that machine, and pauses with the reason when that sign-in is not Ready ([ai-accounts.md](specs/ai-accounts.md), A6 and A8).

Run the commands below with the same `FOUNDRY_HOME` you gave `install`, as `<home>/current/foundryd …`.

### GitHub tokens and the default login

The machine needs a token for each GitHub login it may act as. The simplest way is to sign in: in the web app, open Settings → Machines, open the machine's page, click **Add login** under **Kept on this machine**, then click **Sign in with GitHub**. It runs GitHub CLI's own sign-in on that machine, so there is no token to make or paste, and it needs [`gh`](https://cli.github.com) installed there. [What a machine keeps](guide/settings.md#what-a-machine-keeps) says what the page shows and how to read the result.

The other way is a token you made by hand. The command reads one line from stdin and never prints it:

```sh
foundryd secret set github:<login>
```

The letter case of the login does not matter: a machine that holds `FM_BOT` takes a run for `fm_bot` and finds its token. A machine on an older Foundry does not, so while the fleet is being updated the run goes to a machine that is up to date or holds the exact spelling. A login held in the exact spelling asked for comes first, and each spelling keeps its own token. Settings → Credentials may still store a token under two spellings. Signing in gives the new token to an entry the machine already holds in another case too. A pasted token replaces one entry only, so where two spellings are listed, set it for each.

A run pushes branches, which may change a workflow file, and writes issues, labels, comments and pull requests. Signing in asks GitHub for what that needs, and a classic token with the `repo` and `workflow` scopes covers it too. Neither gives the account access to a repo it does not already have. No restart is needed.

Where a project sets `gate_in_ci`, the factory login's token also needs Actions write, which the `repo` scope includes and a fine-grained token grants as **Actions: Read and write**. On a repo where the factory calls GitHub as [a GitHub App](#a-github-app-key), the App needs that permission instead. Foundry uses it to cancel the GitHub Actions runs of a commit it sends back for review findings or a failed acceptance receipt, and to rerun them if that commit is gated again. Without it Foundry logs a warning and the runs finish as before.

Then name the machine's default login:

```sh
foundryd github default <login>
```

This machine's default is read once, when a project's factory is turned on with no login named while this machine is the acting coordinator. It becomes that project's login, unless the project follows a **Default GitHub login** set in **Settings → Projects**: it then takes that one ([Turn a project's factory on](#turn-a-projects-factory-on)). Set the machine's default on every machine that can be coordinator.

A token is kept only on the machine that holds it. One pasted into the Settings page passes through the machine serving the page on its way there. One from **Sign in with GitHub** is made on the machine that keeps it, and does not pass through the machine serving the page. The factory hides every token and gateway key the machine holds from the comments it posts, the messages it sends a session and the events it records.

### A GitHub App key

Where the org has a GitHub App installed on its repos, the factory calls GitHub as the App instead of a login. [Which GitHub credential a project uses](guide/factory.md#which-github-credential-a-project-uses) says how it chooses. Store the App's ID and its private key for the repo owner on the coordinator and on every machine that can be coordinator, as for the default login:

```sh
{ echo <app id>; cat <key>.pem; } | foundryd secret set github-app:<owner>
```

The App ID is the first line and the PEM key follows it. No restart is needed. To check that it took, run `foundryd status`: the project's line reads `<project>  factory: app <slug>` after its next pass. A line that still reads `login <login>` means the App is not installed on that repo, its key could not be used, or the machine holding the lease holds no App for the owner.

Where a project sets `gate_in_ci`, give the App the repository permission **Actions: Read and write**. When you add it to an App that is already installed, the org has to accept the new permission before it applies. The factory cancels and reruns GitHub Actions runs as the App there, and a login's token does not stand in for it. Without it Foundry logs a warning and the runs finish as before.

### A check on this machine

A check is a program that looks at a pull request in review. Foundry downloads none: a person adds one from a folder that holds its `plugin.json`, on each machine that is to hold it.

```sh
foundryd plugin add <folder>
```

It shows the check's name, version, command, network use and secrets and what adding it agrees to, and keeps a copy of the folder after a yes. Set each secret the check names, read as one line from stdin:

```sh
foundryd secret set plugin:<name>:<SECRET>
```

`foundryd plugin list` shows what is kept, and `foundryd plugin remove <name>` removes a check and its secrets. No restart is needed. This version of Foundry keeps checks and lists them in the machine's record, and does not run them yet.

### A script on this machine

A script is a program a person writes for Foundry. It is to start on an event of a run, such as a pull request opening, and answer with a badge and facts to show. Write one, try it once on a sample event, and keep it on each machine that is to hold it:

```sh
foundryd plugin new <name>
foundryd plugin try <name>
foundryd plugin add <name>
```

`new` writes the folder `<name>` with a `plugin.json` and a `main.py` that needs only `python3`. `try` needs no install and no daemon. It really runs the script as you, and prints what each place in Foundry would show, the script's settings page, its log and what is wrong with its answer. It takes `--event <event>` for another event, `--action <id>` for one of the script's buttons, and `--set <id>=<value>` for a setting. `add` shows the script's name, version, command and secrets, and keeps a read-only copy of the folder after a yes. A script runs as you, with no sandbox: it can read and change anything you can. A script and a check cannot have the same name.

A script's secrets are set as a check's are, and `foundryd plugin list` and `foundryd plugin remove <name>` work for both. This version of Foundry keeps scripts and lists them in the machine's record, and does not start them yet.

JSON Schemas say what each file and message holds: [the manifest](guide/contracts/script-manifest.schema.json), [the input a script reads](guide/contracts/script-input.schema.json) and [the answer it writes](guide/contracts/script-answer.schema.json).

### The `factory-build` skill

Each run is a Claude Code session that starts with `/factory-build`, unless its project names another [build workflow](guide/build-workflows.md). Install the skill from the public [`rawphp/skills`](https://github.com/rawphp/skills) repo, as the user the service runs as (on Linux, the service user):

```sh
git clone https://github.com/rawphp/skills ~/rawphp-skills
cd ~/rawphp-skills/factory-build && AGENTS_SKILLS_HUB=~/.claude/skills ./install.sh
```

`install.sh` links the clone's `factory-build` folder into `~/.claude/skills`, the machine's skills hub. A `factory-build` folder already there is moved to `~/.claude/skills/.backups/` first. Keep the clone in place, because the hub links to it: move or remove it and the machine has no `factory-build`. `git -C ~/rawphp-skills pull` updates the skill. The command a "no `factory-build`" stuck reason ends with is these two lines joined, the clone by `;`, so it is safe to run again when `~/rawphp-skills` already exists: the clone fails and `install.sh` links the existing clone into the hub again, as it is on disk, without updating it. Run `git -C ~/rawphp-skills pull` first to install the current skill. Foundry keeps no copy of it ([machine-skills.md](specs/machine-skills.md), MS3).

The daemon checks the hub, `~/.claude/skills` under the service user's home, every 5 seconds, following its links, and places no run on a machine whose hub has no `factory-build` folder holding a `SKILL.md`. For a build of a project with its own build workflow it asks for that skill's folder instead. It checks only that the file is there, so it cannot tell an older copy of the skill from this one. One check that misses `factory-build` still counts it as there; two in a row take it away. A project's own build workflow has no such grace: one check that misses it takes it away. A factory build also checks the hub again just before it starts, and goes stuck when `factory-build` is gone.

Install it into `~/.claude/skills` even when the service sets `CLAUDE_CONFIG_DIR`. Every factory build is given the hub with `--add-dir`, whichever account it runs on, and so is a manual or scheduled session on an account from Settings › AI accounts. A manual or scheduled session on the machine's default login is not: it reads its personal skills itself, from `~/.claude/skills` when the service sets no `CLAUDE_CONFIG_DIR`, and from `$CLAUDE_CONFIG_DIR/skills/` when it does, so it does not see the hub ([machine-skills.md](specs/machine-skills.md), MS1).

### Protect the default branch

Do this before you turn the project's factory on. A build session holds a GitHub token for the project's login, and Foundry cannot stop a session from using it, so the repo's own rules on GitHub have to hold the default branch ([unattended-work.md](specs/unattended-work.md), B6).

The repo's default branch must have a ruleset that:

- blocks force pushes;
- requires every change to come through a pull request with the gate's checks passed;
- gives the factory's login no bypass, by name or through a role or team it belongs to.

The checks to require are the ones that run your gate on GitHub Actions, the same ones `required_checks` names in `.dw/config.yml` (below). A gate that Foundry runs itself posts no check to GitHub, so a ruleset cannot require it: without the gate in GitHub Actions, the ruleset still asks for a pull request, but GitHub does not stop one whose gate failed from being merged.

Other branches are not held: a build session could push to any of them with the token. Foundry does not check the ruleset, so a project without one still turns on, and nothing warns you.

### Turn a project's factory on

The project's repo URL must be `https://github.com/<owner>/<repo>`, because the factory reaches GitHub only over HTTPS. The repo's default branch must hold a `.dw/config.yml` whose `factory` block has `instructors`, `base`, `provision`, `gate`, `limits` with at least `gate_retries`, and `autonomy`, `pr` or `merge`. This repo's own [`.dw/config.yml`](../.dw/config.yml) is one. `limits` may also set `minutes` (180 by default), `checks_minutes` (30), `interruption_resumes` (2), `review_rounds` (10), and `stuck_rounds` (0, off) with `stuck_window_hours` (24) (`docs/specs/stuck-rounds.md`). `required_checks` lists GitHub checks that must pass on the pull request after the gate passes, waited for up to `checks_minutes`. `gate_in_ci: true` makes those checks the gate. A pull request into the default branch that changes nothing under `.github/` is gated on its GitHub Actions checks alone, with no gate workspace, and any other pull request runs the gate as before. It needs a non-empty `required_checks`, and `gate` stays required. [CI as the gate](specs/ci-gate.md) says why. `review` is `off`, `review-gate`, `council` or `shadow`, and wins over `review_gate`; `review-gate` and `shadow` run a review-gate round after the gate and `council` runs a council review, as [The factory](guide/factory.md) describes. `autonomy: merge` loads only beside `review: council`, with an optional `merge` block of `max_lines` (400 by default) and `protected`, a list of repo paths. Any other merge setting, or a `merge` block with a bad value, loads as `autonomy: pr` with a note, which `foundryd factory check` prints and the project's **In effect** block in Settings → Projects shows. A note is never a config error. With both set, the factory merges a pull request on its own only when every condition of [council.md](specs/council.md) CN8 holds, as [The factory](guide/factory.md#let-the-factory-merge) describes. Foundry ignores `owner`, since the lease decides which machine acts. A file that does not load leaves the project idle with a **Factory idle** attention item.

In the UI, click **Projects** in the task box, then click the project's **Factory off** switch, which then reads **Factory on**. To name GitHub logins, type them in the box beside the switch and click **Save logins**. Left blank, the project takes the one it follows in **Settings → Projects**, **Default GitHub login**. When that is blank, or the project has a login of its own instead of following it, it takes the acting coordinator's default login. Turning the switch off again pauses the project's claims. The [Factory view](guide/factory.md) shows what the factory does after that. A refusal shows under the project, for example when the repo URL is not on `https://github.com/`, or when no login is named and neither default is set.

A project that is on acts as its login, so every later edit that keeps it on names the login. The UI sends the saved login for you.

The daemon's API does the same on any machine of the fleet. Find the project's id:

```sh
curl -s http://127.0.0.1:7433/api/factory
```

Each entry of `projects` has its `id`, `name` and `factory` setting. Turn it on:

```sh
curl -s -X POST http://127.0.0.1:7433/api/projects/<project id>/factory \
  -H 'Content-Type: application/json' -d '{"on": true, "paused": false}'
```

With no login named, the project takes the one it follows in **Settings → Projects**, **Default GitHub login**. When that is blank, or the project has a login of its own instead of following it, it takes the acting coordinator's default login. Add `"logins": ["<login>", …]` to name logins in order. An older client's `"login": "<login>"` still works, but not beside `logins`. The answer is `{"factory": {...}}` with the login it took. A `422` says why it refused. To pause its claims:

```sh
curl -s -X POST http://127.0.0.1:7433/api/projects/<project id>/factory \
  -H 'Content-Type: application/json' -d '{"on": true, "paused": true, "logins": ["<login>"]}'
```

To turn it off, send `{"on": false, "paused": false}`. A project that follows the default login keeps it. A project with logins of its own loses them unless you send them too, so the next turn-on takes the acting coordinator's default login. Use the port you gave `install` if it is not 7433.

### Move a repo from the runner to Foundry

The Paradev runner (`original-solutions/factory-on-paradev`) builds every factory repo until it moves. The runner and Foundry never watch the same repo. Before the first repo moves, the issues under [Before P2 starts](specs/P2-factory.md#before-p2-starts) are closed, P1's acceptance run has passed, and every machine runs a P2 release.

Foundry goes first, and builds itself until 10 runs have reached `pr-open` or `stuck` and no factory bug is open. Then factory-paradev-spike, spec-reader, clockwork, factory-on-paradev and people-hub move one at a time, each after the last moved repo has 5 clean runs.

To move one repo:

1. Stop the runner claiming: `factory-runner claims pause`.
2. Wait until no issue of the repo is in `factory:triage` or `factory:building`. `factory-runner status` lists the runner's runs, and `gh issue list --repo <owner>/<repo> --label factory:building` lists the issues in one state.
3. Take the repo out of `repos:` in the runner's config, `~/.config/factory-runner/config.yml`, and restart the runner with `launchctl kickstart -k gui/$(id -u)/io.github.original-solutions.factory-runner`.
4. Let the runner claim for its other repos again: `factory-runner claims resume`.
5. Turn the project's factory on in Foundry, as above.

Foundry leaves an issue in `factory:triage` or `factory:building` alone when its newest claim comment by the project's login is the runner's, and lists it as a card in the board's **Need you** column, and under **Foreign claims** in **Settings → Factory**. A runner claim posted as any other login is left alone too, but not listed.

An issue the runner left in `pr-open` gets no feedback round from Foundry. Label it `factory:ready` again and Foundry claims it. The run carries on from the issue's open pull request when the project's login opened it, it is a branch of the same repo, and it targets the run's base, which must be the repo's default branch. To keep the runner's branch, give the project the login the runner opened its pull requests as. Otherwise close the runner's pull request before you relabel the issue, and delete its branch if it is `fac/<issue>-1`. The run starts again from the base on that branch name.

The way back is per repo, and mirrors the way forward:

1. Pause the project's claims in Foundry, as above.
2. Wait until no issue of the repo is in `factory:triage` or `factory:building`.
3. Turn the project's factory off in Foundry.
4. Put the repo back in the runner's `repos:` and restart the runner.

If Foundry is too broken to finish its runs, label each issue it left in `factory:triage` or `factory:building` `factory:ready` again and take its assignee off, so the runner claims it afresh. While Foundry cannot build foundry, the runner builds the fix.

When the last repo moves, skip step 4 of the way forward and stop the runner instead, which leaves it installed:

```sh
launchctl bootout gui/$(id -u)/io.github.original-solutions.factory-runner
```

A login loads it again, but with an empty `repos:` it claims nothing. It stays stopped for a week. Then `retro` compares the two, and the runner is uninstalled.

### Compare Foundry with the runner

The runner's `retro` reads Foundry's runs from an export. Write every run the machine holds into a folder:

```sh
foundryd factory export ~/foundry-runs
```

It writes `runs/<owner>__<repo>__<issue>__<attempt>.jsonl` there, in the runner's own format. Every machine is sent the fleet's factory records, so any machine that is linked to the others will do. Then run `retro` over the export for the week the runner was stopped, and over the runner's own data:

```sh
factory-runner retro --data-dir ~/foundry-runs --since <first day> --until <day after the last>
factory-runner retro --data-dir ~/.config/factory-runner --since <date>
```

For the runner, pick `--since` so its window holds its last 30 runs. `retro` prints the number of runs in the window on its first line. It reads merged pull requests' reviews with `gh`, so run it where `gh` can read the repos.

The exit criterion asks for a gate pass rate and a stuck rate no worse than the runner's. `retro` prints no gate pass rate. Its nearest line is `reached pr-open without a person`: the share of runs that passed the gate and reached `pr-open` before any question or stop. Foundry passes when that share is no lower than the runner's and its `stuck` share is no higher.

### Check a `.dw/config.yml` before it merges

A repo with no factory block yet can start from the one `foundryd factory init` prints. From the repo's root:

```sh
mkdir -p .dw
foundryd factory init --login <login> --gate '<test command>' > .dw/config.yml
```

`<login>` is the GitHub login whose comments instruct the factory, and becomes the only entry of `instructors`. Repeat `--gate` for each command the gate runs, in order. `--base <branch>` names the branch runs start from, `main` when left out. The file has an empty `provision`, `limits` with `gate_retries: 2`, and `autonomy: pr`, and `factory check` accepts it. The command prints to stdout and writes no file, and reads no network, no secret and no file. Commit `.dw/config.yml` to the repo's default branch yourself: Foundry never commits it.

Check that a repo's factory block will load, with the loader the factory itself uses, from the repo's root:

```sh
foundryd factory check
```

It checks `.dw/config.yml`, or the file named after `check`. Each problem prints as `<file>: <field>: <message>`, such as `.dw/config.yml: factory.limits.stuck_rounds: must be an integer of at least 0`, or as `<file>: <message>` for a problem with the whole file, such as `.dw/config.yml: not valid YAML: …`. `<file>` is the file checked, and the check exits 1. A file it cannot read prints `<path>: cannot be read` and exits 1. A key the factory reads and ignores, `factory.owner` or `factory.arbiter`, prints a note and leaves the exit code alone. The check exits 0 when the file loads.

The check also reads the workflows in `.github/workflows/` of the repo the file is in. Each one whose push trigger matches a `foundry-queue-build/` branch prints a note such as `note: .github/workflows/ci.yml: runs on a push to a foundry-queue-build/ branch; this build makes none, so leave those branches out only while a machine on an older build can coordinate the fleet`. The merge queue of this build makes no branch, so the note matters only while a machine on an older build can coordinate the fleet: that build makes each candidate on a short-lived `foundry-queue-build/` branch, and a workflow that runs on every push spends runners there. A bare `on: push`, `branches: ['**']`, and a `branches-ignore` that leaves the branch in each give the note. With such a machine in the fleet, narrow the workflow's push trigger, for example to `branches: [main, 'foundry-queue/**']`. The note leaves the exit code alone, and a file with no repo around it gives none.

It cannot check rules that compare the file with the fleet's settings, such as a project's logins against its `instructors`. It reads no network and no secret.

## Updates

A running service looks for a newer release tag every 10 minutes. It downloads and verifies a newer release on its own, and then waits: the release installs only once someone installs it from the UI, in **Settings → Machines** or on the machine's own page there, and only on the machines picked there. A hand install still works as described in the sections above, and clears any release waiting on that machine.

On each pushed `vX.Y.Z` tag, the release workflow (`.github/workflows/release.yml`) publishes `foundryd-<arch>-<os>.tar.gz`, named from `std::env::consts::ARCH` and `OS` (`aarch64`, `x86_64`, `macos`, `linux`). Beside each archive it publishes `foundryd-<arch>-<os>.tar.gz.sig`, an Ed25519 signature made with the key in the repository secret `RELEASE_SIGNING_KEY`, and it attaches GitHub SLSA build provenance attestations to the archives. The job that signs runs in the `release` Environment, which only `v*.*.*` tags may use. It publishes nothing when the tag is not strict semver `vX.Y.Z` matching `Cargo.toml` and `Cargo.lock`, when the tagged commit is neither on `main` nor a version-only child of a `main` commit with a green `check.yml` push run, when `RELEASE_SIGNING_KEY` does not match the public key built into `foundryd` (`RELEASE_KEY` in `crates/foundryd/src/update.rs`) and on `main`, or when an archive fails verification: `foundryd --version` and `foundry-holder --version` on each target's own runner, expected binary architecture, embedded web UI bundle, SHA-256 digest match across build and publish, a valid 64-byte signature, and an archive holding exactly executable `foundryd` and `foundry-holder`. The build restores no cache and writes none: it compiles every crate itself, from archives cargo downloads and checks against `Cargo.lock`, so nothing another workflow run left behind reaches a release. With GitHub Immutable Releases enabled, once published a tag and its eight assets are permanently locked: new binaries always ship under a new tag. Push the tag; do not make the release in the GitHub UI first.

The signature shows that an archive was signed with the release key, so an asset changed or uploaded without that key is never installed. The daemon does not read the provenance attestations: they are for a person checking an archive by hand (`gh attestation verify`).

None of this guards against push access. `RELEASE_SIGNING_KEY` is a repository secret, which any workflow pushed to the repository can read, and the `release` Environment has no required reviewers. GitHub runs the tagged commit's own copy of `release.yml`, so the checks on `main` and on `check.yml` hold only for a tag whose workflow still has them: they stop a mistaken tag, not someone who can push one. Guarding against push access takes settings outside the repository: the key moved into the `release` Environment, required reviewers on that Environment, and a ruleset on who may create `v*` tags.

When a higher tag exists, the daemon downloads the asset and its `.sig`, and checks the signature against the key built into `foundryd` before it unpacks anything. A release whose signature does not verify is refused, as described below. A release with no signature is never made ready: the daemon tries it again at the next look. Once the signature checks out, the daemon checks that `foundryd --version` says the tag's version, unpacks it under `<home>/versions/` and records it as ready in `<home>/update.json`. It does not restart. A machine holds one ready release at a time: a higher tag replaces it, and a release that is deleted, or made a draft or a pre-release, is no longer ready after the next check.

While a release or [an agent CLI update](guide/settings.md#update-agent-clis) waits, **Settings** carries a blue dot, in the top bar or, on a phone, in the bottom bar, on every machine's UI. Each machine in the machines view, which the top bar's **Machines** link opens (on a phone, the bottom bar's **Machines** tab), shows the version it runs and the tag waiting on it. While the dot shows, **Settings** opens **Settings → Machines**, where **Install the waiting release** lists the machines with a release waiting, all ticked. **Install** sends each ticked machine the tag shown for it, through whichever machine serves the page, and the serving machine's own install goes last. A machine's page in Settings offers the same install for that machine alone, under **Update**. An install from the UI points that machine's `<home>/current` at the ready version and restarts the daemon. The service starts the new version. Terminals keep running: each one lives in its own `foundry-holder` process. Older releases differ. A machine on a release before v0.9.0 shows its version as unknown. One on a release before v0.10.0 offers no install and still takes each newer tag by itself, as before. One on v0.10.0 holds a newer release ready but cannot install it from the UI, because it has no install endpoint, so its install fails with the reason shown: install the first release with that endpoint by hand, as in the sections above. A machine on a release before v0.22.0 is below the fleet's protocol floor, and a machine whose release enforces the floor refuses its link, showing the reason on that machine's page, until it is updated. A machine on one of these releases from v0.10.0 on needs a hand install, as in the sections above, or an install from its own UI when its release has one, since a refused link carries no install call. A release before v0.10.0 takes each newer tag by itself, which should bring the machine back, but a Mac that still keeps its secrets in the keychain needs the hand install described below. [manual-updates.md](specs/manual-updates.md) has the full rules.

The new version has to prove itself. It counts as healthy once it has run for 60 seconds. If it starts three times without getting there, the next start puts the previous version back and records the tag as refused in `<home>/update.json`. A start that hangs for 5 minutes exits and counts as a failed start. A refused tag is skipped while it is the highest. A higher tag is made ready, and installing it clears the refusal.

A release is refused the same way, so it is not downloaded again, when its signature does not verify, when its archive has no `foundryd` or no `foundry-holder`, when the new `foundryd --version` exits non-zero or prints anything but `foundryd <version>`, or when the system says the file cannot be executed (no such file or interpreter, not executable, not a program for this machine).

Every machine keeps its secrets in `<home>/secrets.json` (mode 0600), readable only by the service user, so a new binary reads them with no keychain prompt and release binaries need no stable code signature. Sessions run as the service user, so a session can read and change that file, the machine's identity and key table included. Isolation stronger than that is P4.

Earlier releases kept a Mac's secrets in the login keychain. On a Mac that ran one of them, only a version installed by hand copies them into `<home>/secrets.json`. No copy is made while an update is on trial, by the daemon or by `foundryd secret set` or `foundryd join`. So an update installed from the UI, or by an older release's own updater, fails its start with an error saying so, and is rolled back and refused like any version that does not stay up, and so is every later release until a hand install has made the copy. Once it has rolled back, install the first release that uses `secrets.json` by hand on each such Mac, as in the sections above, with someone at the logged-in desktop. A hand install of the version still on trial keeps that trial, so it does not copy either. macOS asks once for each secret foundry stored (up to four: the machine's identity, its key table and the two gateway keys): choose "Always Allow" or enter the login password for each. If a keychain read fails, the new version writes nothing and exits, and the next start asks again. The copy leaves the keychain items where they were. Every later update reads the file and needs no prompt.

Only a daemon started from `<home>/current` takes part in updates. One run any other way (`cargo run`, `./foundryd run`) never makes a release ready, offers none to install, and is never counted as a trial.

If `gh` is missing or a download fails, the daemon logs a warning and tries again 10 minutes later. So does a version check that times out (10 seconds) or hits a passing system error, such as being out of processes or memory. Each `gh` and `tar` call has a time limit too.

To go back to an older version by hand, run `install` from that version's folder:

```sh
<home>/versions/<version>/foundryd install
```

`install` says it went back and names the refused tag. The newer version is then refused, as after a rollback. Export every variable the service needs first, `FOUNDRY_HOME` if you use it, `FOUNDRY_GATEWAY_URL`, and any of `FOUNDRY_GATEWAY_KEYS`, `PATH`, `FOUNDRY_PORT` and `CLAUDE_CONFIG_DIR` you set: an older version's `install` may write the service from your shell alone and keep nothing from the existing service file. The refusal holds until a higher tag is installed. On Linux, run the `sudo systemctl restart foundryd` line it prints so the service starts the older version.

On a Mac, a release from before `secrets.json` reads only the keychain, which still holds the secrets as they were when foundry copied them. Before you go back to one by hand, remove `<home>/secrets.json`. The keychain is then the one store again, and the next hand install copies it afresh. Redo any change made since the copy, such as a machine joining, a revoked key or `foundryd secret set`, because the keychain never saw it. An automatic rollback never goes back past the copy, because an update installed from the UI, or by an older release's own updater, never makes one.

A rollback, automatic or by hand, runs the previous version on the same data, `<home>/store.sqlite` included, so every schema change keeps that file usable by the version before it, and by its own version again once the older one has written to it (the rule on `MIGRATIONS` in `crates/foundryd/src/store/mod.rs`).

The Director's thread is an exception for syncing. A release from before it cannot read the rows of its kinds, and one such row stops every factory record that machine has still to send to a peer. After going back to such a release, either install a release that has the thread again, or stop the daemon, delete the rows on that machine and start it:

```sh
sqlite3 <home>/store.sqlite "DELETE FROM factory_records WHERE kind IN ('director_event', 'director_message', 'director_reply', 'director_summary', 'director_saved', 'director_action')"
```

Deleting them loses that machine's copy of the thread. A run, a draft or a ruling is not touched, and a peer that already has the rows keeps them. The machine keeps the last count it gave an entry in its own table, `own_thread_count`, which the command leaves alone, so entries it writes on a later release go on from that count and never replace one a peer holds.

A release that has the thread but is from before the Director's actions has the same problem with one kind only: it cannot read a `director_action` row, and one such row stops that machine's factory records in the same way. After going back to such a release, either install a release that has the actions again, or stop the daemon, run this on that machine and start it. It keeps the thread:

```sh
sqlite3 <home>/store.sqlite "UPDATE factory_records SET record = json_remove(record, '$.body.actions', '$.body.left') WHERE kind = 'director_reply'; DELETE FROM factory_records WHERE kind = 'director_action'"
```

Run both statements. A reply that still lists its actions, with their rows gone, is read by a later release as work not yet done, and it does each action again. The command loses that machine's copy of what each reply did and how it ended, so the thread there shows those replies as text only. An action that was under way ends with no result shown: look at its run or issue. Nothing on GitHub or on a run is undone, and a peer that already has the rows keeps them.

An answer to the Director's question given on the board is another such exception. The `run_answer` records that keep it are in the factory's own records, and a release from before them cannot read one: a single such row stops every factory record that machine still has to send to a peer. Install a release that reads them again, or delete the rows with the daemon stopped, then start it:

```sh
sqlite3 <home>/store.sqlite "DELETE FROM factory_records WHERE kind = 'run_answer'"
```

Deleting them loses that machine's copy of each answer given on the board. An answer that was not posted yet is gone. One that was posted stays on the pull request, but a run not started since asks its question again. Answer either with a line on the pull request, as [Answer the Director's question](guide/factory.md#answer-the-directors-question) says. A peer that already has the rows keeps them.

The merge queue's stored buttons are the same exception. A release from before them cannot read a row of kind `queue`, and one such row stops that machine's factory records in the same way. After going back to such a release, either install a release that has the merge queue again, or stop the daemon, delete the rows on that machine and start it:

```sh
sqlite3 <home>/store.sqlite "DELETE FROM factory_records WHERE kind = 'queue'"
```

Deleting them loses that machine's copy of each `Add to queue` press, each `Merge next` mark, a `Try again` the queue has not read yet, and what stopped the queue with the `Try again` that answered it. So press again for a card that still waits, and read why the queue is stopped before you delete them: a stop the queue cannot see again by itself, such as a pull request that landed with content that was not tested, is gone. A take-out is a label on the pull request and is not lost, no run is touched, and a peer that already has the rows keeps them.

A factory session's mark, `<home>/sessions/<session>/factory`, names a project and, on a second line, the session's kind. A release from before the kind reads only the project, so a daemon that stops because such a release was put in its place cuts each project's mark to its first line. A release that reads the kind leaves an empty file, `reads-mark-kinds`, in its own `<home>/versions/<version>/` when it starts, and the daemon leaves the marks alone when the older version's folder has it. A version just installed again has not left it yet, so going back to one cuts the marks. If the daemon was killed instead of stopped, a session still running can keep a two-line mark, and a release from before the kind logs a warning and does not take it as a factory session. Cut the marks with the daemon stopped, then start it:

```sh
for mark in <home>/sessions/*/factory; do
  owner=$(head -n 1 "$mark")
  [ "$owner" = director ] || printf '%s' "$owner" > "$mark"
done
```

A mark that was cut has lost its kind, so a newer version that takes the session back does not keep its transcript.

## Uninstall

```sh
./foundryd uninstall
```

On macOS this unloads and removes the agent. On Linux it removes `<home>/foundryd.service` and prints the lines that finish the job:

```sh
sudo systemctl disable --now foundryd
sudo rm /etc/systemd/system/foundryd.service
sudo systemctl daemon-reload
```

The data directory and its versions are kept.

## Check that a restart keeps sessions

Do this once per machine after installing.

1. Open the UI and start a session.
2. Note the holder's pid: `pgrep -fl foundry-holder`.
3. Restart the service.
   - macOS: `launchctl kickstart -k gui/$(id -u)/io.github.original-solutions.foundryd`
   - Linux: `sudo systemctl restart foundryd`
4. Run `pgrep -fl foundry-holder` again. The pid is the same.
5. Reload the UI. The session is still there, shows the screen as it was, and carries on.

Plan task 19 runs this check by hand.
