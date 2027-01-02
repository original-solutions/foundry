# Settings: Council

A user sets who votes on a question put to the council, and sees what is missing before it can answer, at `/settings/council`.

Source: web/src/CouncilMembers.tsx, web/src/CouncilPastVotes.tsx, web/src/councilVote.ts, web/src/memberFields.ts, web/src/settingSpots.ts, crates/foundryd/src/api/council_settings.rs, crates/foundryd/src/factory/council/ready.rs

## Sub-features

- **Page**: heading `Council` with `Members vote independently on each question sent to Council. The decision goes back to whoever asked.` and button `Add member`.
- **Voting members**: list `Voting members`, one numbered row per member, each with selects `Agent & account` and `Effort`, `Model` and button `Remove <member>`. `Model` is a button on a Claude row, and a select on a Codex or Grok row, or a text field when no machine reports a model for it. It starts as `No voting members yet.` A change posts the whole list as `members` to `POST /api/council/settings` at once, not through the save bar. A Codex or Grok row that lacks a model or an effort posts nothing and shows `Choose a Codex model and an effort for this member.` or `Choose a Grok model and an effort for this member.` Changing the agent clears the model and effort, and so does changing to an account whose machines do not report the model.
- **Add member**: dialog `Add member` with `Agent & connected account`, `Model on <agent or account>`, `Effort`, link `AI accounts`, `Cancel` and `Add member`. Claude offers the models Foundry knows and `Custom model…`, whatever the account. Codex and Grok offer the models the machines report, narrowed to the machines of a named account, and a typed model when none is reported. When the members change while the dialog is open, `Add member` posts nothing and it shows `The members changed since you opened this. Close it and check the list.` A refusal shows in the dialog, which stays open.
- **What is missing**: the line under the page's head comes from `GET /api/council/members`, such as `The council cannot answer questions: it needs at least two members on different models.`, and names the account or agent that is not ready. It reads so only while no member can run, or the members are on one model. While some can run and others cannot, a notice reads `3 of 4 members can run now. Grok: no machine is signed in.` under `Ready for questions`. With nothing missing it reads `Ready for questions` alone. It reads `Checking the members…` until the first answer, and `Foundry could not check the members.` when the read fails.
- **Example vote**: shows while no question has been asked. After a member is added or changed, `<member> will vote on the next question sent to Council.` stands in its place until a member is removed or the page is opened again.
- **Newest decision**: stands in place of the example vote once a question has been asked. It shows the newest question the council decided, or the newest asked when it has decided none, with each member's model, choice and reason. When some members did not run, a line such as `3 of 4 members ran. Grok: not signed in.` stands with it.
- **Past votes**: section `Past votes`, under the newest decision, lists every question at least one member voted on, the newest first, from `GET /api/council/votes`. Each entry shows the day and time the question was asked in the viewer's time zone, such as `2 Jan 2027, 11:04`, the question, and one line per member with its agent, its model as it was at the vote, and the text of its choice, or `The person`. It shows no reasons. With no votes the section does not show. When the read fails it reads `Foundry could not read the past votes.`
- **Council Review Gate**: says whether the gate is off, advises or decides. When a project's own value differs, it reads `Council Review Gate is off by default` and names the project, such as `On shop it advises.` On a phone it is under heading `Shadow review` and reads `Off`, `Advises` or `Decides`, with `by default` after it in the same case. Link `Shadow review settings` opens [the gate's own page](settings-council-gate.md), where it is set.
- **On a phone**: each member is one button, `Edit <member>`, that opens `Edit member` over the whole screen, with `Remove member`, `Cancel` and `Save member`. When the members change while it is open, both post nothing and it shows `This member changed elsewhere. Close this and open it again.`, or, when the change was to another member, the words `Add member` shows.
- **Members locked by an older coordinator**: when the acting coordinator speaks a protocol older than `COUNCIL_MEMBERS_SINCE`, the members are disabled with `A council member can be edited once the acting coordinator speaks protocol <n>`.
- **Category summary**: the `Council` entry, after `Director` in the settings list, reads `1 voting member` or `2 voting members`, and `Setup required` with none.

## How to get to it (user POV)

- Link `Settings` in the top bar, then `Council` in the settings list.
- URL `/settings/council`.

## Driving it

These have a browser drive: **Page**, **Voting members**, **Add member**, **Example vote** and **On a phone**. The other sub-features come from the code and its tests. A browser drive is owed for each: a refusal from the daemon shown in its row, **Members locked by an older coordinator**, which needs a second machine, a member on a named account, `Ready for questions`, the `can run now` notice, the `members ran` line, the line that stands where the example vote was after a member is added (step 2, whose words changed since it was driven), **Newest decision**, **Past votes**, a **Council Review Gate** that is not off or that a project differs from, and members changed while `Add member` is open.

The voting members were driven in headless Chromium on the build of the branch for #2786, after doctor showed the served path was that checkout, with the council settings at their defaults.

1. From `/`, click link `Settings`, then link `Council`. The page reads `The council cannot answer questions: it needs at least two members on different models.`, shows the example vote, and reads `Council Review Gate is off`.
2. Click `Add member`. In the dialog, `Agent & connected account` offers `Claude`, `Codex` and `Grok`. Click `Model on Claude`, pick `opus` and click `Add member`. It posts `{"members":[{"account":"","model":"opus"}]}`. `Claude will vote on the next question sent to Council.` stands where the example vote was, and the `Council` entry reads `1 voting member`.
3. Click `Add member`, choose `Codex` and click `Add member`. Nothing is posted, and the dialog shows `Choose a Codex model and an effort for this member.` Click `Cancel`.
4. Add a second Claude member on `sonnet`, then set `Effort` in its row to `low`. Each posts at once, and no save bar shows. On a machine that cannot start the sandbox the page now reads `The council cannot answer questions: the sandbox cannot start on this machine: it needs bwrap, socat and user namespaces.`
5. Reload. Both members are there, the second at `low`, and the example vote is back.
6. In the second row, set `Agent & account` to `Grok`. Nothing is posted, and the row shows `Choose a Grok model and an effort for this member.` Reload: the row is back on Claude.
7. At 390 wide, click the second `Edit Claude`. `Edit member` covers the screen. Click `Remove member`. The page reads again that it needs at least two members on different models.
8. At 1440 wide, click `Remove Claude`. It posts `{"members":[]}`, and the `Council` entry reads `Setup required`.

Link `Shadow review settings` was driven the same way on the branch for #2787: it opens `/settings/council-gate`, and the `Council` entry read `2 voting members`.

## Gotchas

- `Add member` is also the name of the button in its dialog. Look inside the dialog.
