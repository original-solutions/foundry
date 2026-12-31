# Credential rotation

Status: outline, drafted with [scoped-session-credentials.md](../specs/scoped-session-credentials.md) on 2026-12-05 and not drilled yet. Fill in each "Record" line on the first drill.

What a machine's sessions hold decides which part applies, and a session keeps the kind of key it started with until it ends, whatever the machine is set to since:

- Issued keys: [The drill](#the-drill-revoke-every-key). Sessions and review rounds take them on a machine whose `FOUNDRY_GATEWAY_KEYS` is `issued` or `issued-or-static`. Its daemon log names the mode at start on the line `gateway key mode`.
- The static key: [A machine on the static key](#a-machine-on-the-static-key). Sessions take it on `static`, the default. A machine on another mode that shows **Sessions use the static gateway key** has such sessions too.
- Both, on `issued-or-static`, and on a machine whose mode changed while sessions ran, in either direction. If you are not sure, do both.
- A provider's API key, or an endpoint's key, that a person added in **Settings → AI accounts**: [A provider key or an endpoint](#a-provider-key-or-an-endpoint). These never go through the gateway, so neither part above stops them.
- A Claude or Codex sign-in on a machine: [A Claude or Codex sign-in](#a-claude-or-codex-sign-in). Neither part above stops it either.
- A Grok sign-in on a machine: [A Grok sign-in](#a-grok-sign-in). Neither part above stops it.
- The Antigravity sign-in of a machine: [The Antigravity sign-in](#the-antigravity-sign-in). Neither part above stops it.

`foundryd keys show` prints the `<machine id> <public key>` line the gateway's operator enrolls, and `foundryd secret clear` clears `gateway` and `gateway-management`, as does the machine's page: click **Replace** on the key's row, then **Clear**, and confirm.

Run the drill once a quarter, and at once after any suspected leak. The goal is to revoke every key the gateway issued to the fleet in minutes, without stopping a running session or needing a person at any machine.

## Before you start

1. Open **Settings → Machines** and each machine's page. Under "Kept on this machine", every online machine should say **Session keys: issued by the gateway** with the same epoch. Note the epoch.
   - A machine that says **static key**, or **issued or static**: do "A machine on the static key" for it as well. Moving it to `issued` first replaces that only once every session it started on the static key has ended.
   - A machine that says **refused**: fix that first. Its reason says what to do.
   - An offline machine: it shows the new epoch at its first pool read when it comes back. Note it, and check it later.
2. On the board, note the running sessions: how many, on which machines, and at least one manual and one factory session to watch.
3. Check the gateway's own refusal count by machine for the last hour. It is the baseline for step 4 of the drill.

Record: date, epoch before, machines and their modes, sessions running.

## The drill: revoke every key

1. **Raise the epoch on the gateway.** This is the gateway's own operation. Every key issued under the old epoch stops working at once.
   Record: the time.
2. **Watch the machines move.** Each machine on `issued` or `issued-or-static` reads the pool every 10 seconds (the spec bounds it at 60), sees the new epoch and drops the keys it holds. Its page shows the epoch of that read, so a machine with no sessions moves too. A machine on `static` does not read the pool, so do not wait for it: a session there that started on an issued key, before the machine moved to `static`, takes a new one within the 10 minutes in step 3. Sessions on the other machines take keys under the new epoch at their next helper call (step 3).
   Record: the time the last online machine that reads the pool showed the new epoch. Target: under 2 minutes from step 1.
3. **Watch the sessions.** Open the manual and factory sessions you noted. Each that started on an issued key should keep working, and one on the static key is not touched by the raise. Model calls between the raise and the session's next helper call are refused, for at most the time its machine takes to see the new epoch (up to 60 seconds) plus the helper's 5 minutes; a machine that cannot read the pool, or is on `static` and does not, takes up to 10 minutes. A review round running during the raise ends as could-not-run, which spends no review round (P2b R10); to avoid that, raise the epoch with no round running. Claude Code reports each refusal, and the call after the next helper run carries the new key.
   Record: any session that stopped, or needed a person, and why.
4. **Check the gateway's refusals.** Compare the refusal count by machine with the baseline. A spike should end within the helper's 5 minutes of each machine's move.
   Record: refusals per machine during the drill.
5. **Done** when every online machine that reads the pool shows the new epoch, no session stopped, and refusals are back at the baseline.
   Record: total time from step 1. Target: under 10 minutes.

## A machine on the static key

The static key is one value, shared by every machine on `static` or `issued-or-static`, and by any machine on `issued` that still stores it or still runs a session that started on it. Rotating it is a fleet step, never one machine's:

1. Make a new client key on the gateway.
2. On the Settings page of every machine that holds the `gateway` secret, replace it: under **Kept on this machine**, click **Replace** on the **Gateway key** row, type the new key and click **Save**. A machine on `issued` needs no new key: click **Replace** on that row, then **Clear**, and confirm. The row cannot tell you whether it holds one, because it goes on showing `set, not used` after a clear.
3. Only once every machine on `static` or `issued-or-static` holds the new key, remove the old key on the gateway.
4. Every session on any machine, whatever its mode, that started with the old key now fails its model calls. Restart each one.

Record: how long it took, and how many sessions had to be restarted across all those machines. This is the cost the issued mode removes. Keep timing it until no machine needs it.

## One machine is suspected of a leak

1. While the machine is still listed, write down everything it holds. Its page goes and the account rows stop naming it once it is removed, and removing it does not delete anything stored on it. When you cannot tell whether it holds something, write it down as held.
   - **Settings → Machines**, the machine's page, under **Kept on this machine**: each of the **GitHub logins**, and whether **Gateway key**, **Gateway management key**, **Vims token** and **Notification webhook** are `set`. An offline machine shows what it last reported. A machine on `issued` goes on showing both gateway keys as `set, not used` after a clear.
   - A GitHub App key, which that page does not list. It is stored on the coordinator and on every machine that can be coordinator ([A GitHub App key](../install.md#a-github-app-key)). If this machine is one of them, write down each App the factory uses.
   - **Settings → AI accounts**: every Claude and Codex sign-in, key and endpoint whose row names the machine.
   - Every Grok account whose row on the same page names the machine, under **Grok**.
   - The rows under **Disabled** on the same page. They name no machine, and a disabled sign-in or key is still stored on each machine it was added to. Write down every disabled sign-in, key and endpoint, unless you know this machine never had it. Do not press **Enable** to find out: that lets new starts, the factory's included, use it.
   - Accounts removed from Foundry earlier, which no page lists. **Remove** leaves a sign-in's login on the machine's disk, and an offline machine keeps a removed key until it next joins. Write down each one the machine had, unless it was already ended or revoked with its vendor.
   - Grok accounts removed earlier, which no page lists either. Each one's folder and sign-in stay on the machine. Write down each one the machine had, unless its login was already ended with xAI.
   - An API key or another sign-in command that someone put in the `config.toml` of a Grok account's folder, a removed account's included, or of `~/.grok`. Foundry does not show it. The account folders are under `accounts` in the machine's Foundry data directory. If you no longer trust what the machine shows you, ask whoever set the account up.
   - Whether the machine is signed in to Antigravity: its row under **Antigravity** on the same page. If it says **Not known yet**, or the machine is offline, write it down as signed in.
   - Logins the machine's own user has outside Foundry, which Foundry may not list: Claude Code's default login, `~/.codex`, `~/.grok`, `gh` and SSH keys. Look for them on the machine if you still trust what it shows you, and otherwise write down each one you know was set up there.
2. Remove the machine from the fleet (**Settings → Machines**). Foundry closes its peer links and, on every machine on `issued` or `issued or static`, raises "Removed machine not revoked at the gateway". A machine on the static key raises nothing, so on a fleet with none reading the pool, don't wait for the item.
3. Revoke the machine on the gateway. Only the operator can: no fleet machine can revoke another. The item clears at the next pool reading, which no longer lists the machine as enrolled.
4. If your list has the **Vims token**, rotate that token in Vims and on every machine that holds it. Removal does not touch it (see "The Vims path" in the spec).
5. For each GitHub login and GitHub App key on your list, rotate it on GitHub and on every machine that holds it.
   If your list has the **Gateway management key**, make a new one on the gateway, **Replace** it on the page of every machine that uses it, and remove the old one on the gateway. The drill does not touch it.
   If your list has the **Notification webhook**, make a new address at the service that receives it, **Replace** it on every machine that holds it, and delete the old one there. Anyone who has the old address can post to it.
6. Do [A provider key or an endpoint](#a-provider-key-or-an-endpoint) for each key and endpoint on your list, the disabled and removed ones included.
   Do [A Claude or Codex sign-in](#a-claude-or-codex-sign-in) for each Claude and Codex sign-in on your list, the disabled and removed ones included, and for the user's own Claude Code and Codex logins.
   Do [A Grok sign-in](#a-grok-sign-in) for each Grok account on your list, the removed ones included, and for the user's own login in `~/.grok`. Its step 1 also covers each key or sign-in command you found in a `config.toml`.
   Do [The Antigravity sign-in](#the-antigravity-sign-in) if the machine is on your list as signed in to Antigravity.
   Revoke any other login of that user, such as `gh` or an SSH key, with the service it opens.
7. Run the drill above, so keys the machine may have copied from other machines' sessions stop too.
   If your list has the **Gateway key**, or the machine ran any session that started on the static key, whatever its mode, it held the static key itself, and revoking the machine on the gateway does not stop that key: also run "A machine on the static key". If you are not sure, run it.
8. To bring the machine back: on a Mac, first delete the old keychain copies, which Foundry copies back into a missing secrets file: `security delete-generic-password -s foundry -a <name>` for `machine`, `machine-keys`, `gateway` and `gateway-management` (a name that is not there is fine). Then wipe its Foundry data directory, join it again (it gets a new id and key), and enroll the new key on the gateway.

## A provider key or an endpoint

A person adds these in **Settings → AI accounts**, for Claude or Codex, and each machine they ticked keeps its own copy ([agent-providers.md](../specs/agent-providers.md), AP19 and AP22). Foundry cannot revoke one: only its vendor can, or whoever runs the endpoint. A key is never changed in place. For each one:

1. **Revoke it with its vendor**, or with whoever runs the endpoint. This is the step that stops it. A session already running on the key keeps it until the session ends, and its next model call is refused.
   Record: the time.
2. **Remove the account.** On its row press **Remove**, then **Remove** in the dialog. Each machine that has the key deletes it. An offline machine deletes it when it next joins, and until then its copy is worthless only because of step 1.
   Record: any machine that was offline.
3. **Make a new key at the vendor** and set its spending limit there.
4. **Add the new key as a new account** with **Add account**, on each machine that needs it. It starts at the end of the list, after every sign-in, so drag it to where the old one stood. A Claude key also needs one session started with **Try again** on each machine before the factory uses it ([AI accounts](../guide/settings.md#ai-accounts)).
5. End each session that was running on the old key, and start a new one. It cannot be resumed: its account is gone.

Record: how many keys, how many machines, and the time from step 1 to step 4.

## A Claude or Codex sign-in

A sign-in is a login its vendor's own command made, and it stays in a folder on each machine it was made on ([ai-accounts.md](../specs/ai-accounts.md), A1 and A14). Foundry cannot end it. **Disable** and **Remove** only stop Foundry using it: whoever copied the folder can still use the login. For each one:

1. **End the login with its vendor**, signed in there as that account: Anthropic for Claude, OpenAI for Codex. This is the step that stops it. If you cannot tell the suspect machine's login from the others, end all of that account's logins. Sessions on it on other machines may then stop until step 4.
   Record: the time.
2. **Remove the account** if its logins on the other machines ended too, or if nothing should use it any more. On its row press **Remove**, then **Remove** in the dialog. This takes it off every online machine. An offline machine takes it off when it next joins, and only if the account is still removed then, so bring every healthy offline machine that has it back online before step 4. A row can go on saying **Ready** after its login was ended, so do not wait for it to change.
   Record: any machine that stayed offline.
3. **Log out Claude Code's default login**, for a Claude account you removed in step 2, on every healthy machine with no gateway where that login is this account. Do it before you sign in again anywhere: once the account is signed in again on one machine, a machine whose default login is still the ended one lists it again by itself within about 5 minutes, and a new sign-in there is discarded. Foundry does not show which machines these are. On each, as the user `foundryd` runs as, and with the service's `CLAUDE_CONFIG_DIR` if it sets one, run `claude auth status --json`. If it names this account, run `claude auth logout`. Unless sessions there start on another account, the machine then shows **Claude Code logged out**, which you can leave ([When something needs you](../guide/board.md#when-something-needs-you)).
4. **Sign in again** on each healthy machine that needs the account: **Add account → Sign-in**, with the same Claude account, or the same **Label** for Codex. It comes back with its folder and its conversations. The exception is an account that was Claude Code's default login on that machine: it comes back in a new Foundry folder, and its earlier conversations stay in the default location, usually `~/.claude`. Drag the account to where it stood in the order.
5. **If a machine still lists the account on the ended login**, it was offline until after step 4, or step 3 was missed there. For Codex, sign in there with the same **Label**: the new login replaces the old one. For Claude, with that machine online:
   - Run `claude auth status --json` there, as step 3 says. If it names this account, run `claude auth logout`. If it answers `"loggedIn": false`, there is nothing to log out.
   - Press **Add account → Sign-in** there with the same account. If the account was that machine's default login, the new login takes its place, and no other machine needs a new sign-in.
   - If the dialog says the new sign-in was discarded, the machine holds the account in a folder of Foundry's own. Press **Remove** again, then do step 4 again on every machine that needs the account.

Record: how many sign-ins, how many machines, and the time from step 1 to the last sign-in.

## A Grok sign-in

A Grok sign-in is a login that `grok login` made, and it stays in the account's folder on its machine ([grok.md](../specs/grok.md), GK1 and GK10). Foundry cannot end it. A Grok account belongs to one machine and has no **Disable**, so no other machine needs a step for it. The same plan on another machine is a separate account there, with its own row. For each one:

1. **End the login with xAI**, signed in there as that account. This is the step that stops it. If you cannot tell the suspect machine's login from the others, end all of that account's logins. Any other machine signed in to the same plan then needs step 4 for its own account.
   Ending the login does not stop an API key, or what another sign-in command uses, in the `config.toml` of the account's folder ([Grok](../guide/settings.md#grok)). If the file has one, revoke that credential too, with whoever issued it, and take it out of the file before step 4.
   Record: the time.
2. **End the sessions running on the account.** A running Grok goes on answering after its sign-in is gone. If you already removed the machine from the fleet, end them on the machine itself.
   Record: how many sessions.
3. **Remove the account.** On its row press **Remove**, then **Remove** in the dialog. This only stops Foundry using it: the folder stays on the machine, with its sign-in in it. An account you removed earlier, or one on a machine you removed from the fleet, has no row, so there is nothing to press.
4. **Sign in again** on that machine, if it still needs the account: **Add account**, **Grok**, with the same **Label**. The account comes back with its folder and its conversations. If you wiped the machine's Foundry data directory, the folder went with it, and this makes a new account.

For the user's own login in `~/.grok`, do step 1, the check of its `config.toml` included, then end any `grok` that user has running. Foundry does not use that login, so it has no row and no sessions in Foundry. To use it again, run `grok login --oauth` there as that user, or `grok login --device-auth` if the machine's browser is not yours. A bare `grok login` can open Cursor's page instead.

Record: how many sign-ins, and the time from step 1 to the last sign-in.

## The Antigravity sign-in

A machine has one Antigravity login: the Google account that `agy` is signed in to there, for the user `foundryd` runs as. That user's own use of `agy` shares it ([antigravity.md](../specs/antigravity.md), AG1 and AG3). Foundry keeps no account record of it and offers no **Disable** or **Remove**, and it cannot end the login.

1. **End the login with Google**, signed in there as that account. This is the step that stops it.
   Record: the time.
2. **Log out on the machine.** Type `/logout` in an Antigravity session there, or in `agy` run there as the user `foundryd` runs as. On Linux without a keyring, start it as `SSH_CONNECTION=1 agy`: without that variable `agy` does not read its sign-in, so `/logout` has nothing to end.
3. **Check that it is signed out.** As that same user, run `agy login --status`. Exit code 1 is signed out, 0 is signed in, and any other code does not tell you. The command prints the account's email address, so do not paste its output anywhere public.
   On Linux run it a second time as `SSH_CONNECTION=1 agy login --status`: without a keyring, `agy` reads its sign-in only with that variable set, so the machine is signed out only when both exit with 1. If you are on the machine over SSH, the variable is already set, so make the first run `env -u SSH_CONNECTION agy login --status`.
   If a run exits with 0, do step 2 again with `agy` started the way that run was, with or without the variable, and then check again.
   The machine's status under **Settings → AI accounts → Antigravity** follows within about 5 minutes. A machine you removed from the fleet has no row there, so go by the exit codes.
   Record: the exit code of each run.
4. **Sign in again** there, if the machine still needs it: press **Sign in** on its row ([Antigravity](../guide/settings.md#antigravity)). A machine you removed from the fleet has a row again once it has joined again. This is also the login that user's own `agy` then uses.

Record: how many machines, and the time from step 1 to the last sign-in.

## Retiring the old secrets

Once every machine is on `issued`, the first drill passed, and no machine shows **Sessions use the static gateway key** (a session started on the static key before its machine moved keeps that key until it ends; restart any such session first):

1. On each machine, clear `gateway` and `gateway-management`: `foundryd secret clear gateway` and `foundryd secret clear gateway-management`, or, on the machine's page, click **Replace** on each key's row, then **Clear**, and confirm. On a Mac, also delete the keychain copies a keychain-era release left: `security delete-generic-password -s foundry -a gateway` and the same for `gateway-management`.
2. Check each clear by what the command or the page says when it is done. The rows cannot confirm it: a machine on `issued` goes on showing both as `set, not used` after a clear. Then check that "Gateway unhealthy" and the Factory view's pool line still work on each.
3. On the gateway, remove the old static client key and rotate the management key, so any copy of either left on a disk or in a backup is worthless.

## Not covered here

- The OAuth credentials of the subscription accounts the gateway itself holds: the gateway's runbook. The sign-ins in **Settings → AI accounts** are not among them: see [A Claude or Codex sign-in](#a-claude-or-codex-sign-in), [A Grok sign-in](#a-grok-sign-in) and [The Antigravity sign-in](#the-antigravity-sign-in).
- Rotating a machine's Ed25519 key in place: Foundry has none. Rejoin, as under "One machine is suspected of a leak".
