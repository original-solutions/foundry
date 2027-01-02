# 116. Every Settings page shares one frame

Status: accepted, 2026-12-16

## Context

The AI accounts page was built to a design under a pixel test: a left-aligned page at the shell's inset, a 22px heading with one sentence under it, the add button at the top right, and sections under small headings with a rule beneath, all in the `--set-*` palette and the Inter face. Every other page sat in a narrower centred column with an older heading, its own intro paragraph style, its add button wherever it was put, and neutral greys. Moving between categories, the heading jumped sideways and each page looked built at a different time.

## Decision

- `Page` draws the accounts page's head for every other page but Factory, Vims, a project's Workflow page, This browser and When nobody is watching: the name, an `intro` sentence that also describes the page's region, and an `action` slot at the top right. A page's add button goes in that slot with the `pageAction` look, and the accounts page's own Add account button takes its classes from `pageAction` too, so the look is written once. Credentials is the exception, because its frames draw a larger head: it takes `Page`'s `large` look, its `Add account` button takes `largePageAction`, and its other buttons take `largeLinkButton` and `largeFilledLinkButton`. Each large look sits beside the small one it is a size of. On a phone the heading of the `plain` look is 26px and regular weight, as the phone frames draw it. `accentButton` in `AddAccount.tsx` stays the dialogs' button, which has no icon.
- `BrowserPage` draws the head of This browser and of When nobody is watching, each at the sizes its own frames draw. A change to `Page`'s head does not reach them. Nor does a change to `Section`'s head reach their parts: `BrowserSection` draws the heads of Notifications, Theme and Keyboard on This browser, and the cards on When nobody is watching, which are Webhook destinations, Morning digest and Send to the webhook, keep their own.
- `Section` draws a page part's head the same way as the accounts page's section heads: the title, an optional line under it that describes the region, an optional action, and a rule. A page part with a heading uses it rather than its own `h3`, unless one of the reasons below holds. A change to `Section`'s head reaches only the files that import it, which `grep -rlE '\bSection\b.*from "./SettingsRow"' web/src` lists. The parts named under each reason are those known when this was last edited, not a full list.
  - Its own design draws another head: the parts of This browser and When nobody is watching, as above; the Vims page's cards; the parts of a project's Workflow page; the Model gateway section on a machine's page; the Council page's voting members, its example vote and its Review Gate line, with the page's head still `Page`'s; the Council Review Gate page's shadow review, seats, lenses and pending changes, with the page's head still `Page`'s; the experiment cards on Labs; on Review Gate the Personas heading, with its count, and the Built-in review, Replaced by Council, Shared rules and Checker cards; the Today card, the task groups and New sessions on Schedules; every part of Factory but Status; and, on a phone, the parts of Machines and of a machine's page whose head is `PhoneHeading`, and, on a narrow page, All projects, Project overrides and Using defaults on Projects and an open project's groups.
  - It is a card: the GitHub accounts, the chosen account and the token form on Credentials; The week on Schedules; and On this machine on a machine's page.
  - It heads a whole list, or other `Section`s: the project count on Projects, which also heads the default login; the machine count on Machines; and the Library heading on Skills, which shows only on a narrow page, on one line with the find field.
  - It is the header of one open item, or a block inside that item's card: on Projects the open project's header, which holds its name, its override count, Reset all to defaults and its menu, and the Vims, Merge queue, In effect and Factory config blocks under it; and on a machine's page the machine's header, which holds its name, Take new work and Reset to fleet defaults, and its AI accounts part.
- The Vims page draws its own head, cards and rows, since it is drawn to its own pixel design: the heading is 24px, and Pool capacity, Host settings and Tokens by machine are cards. Its settings are marked as changed by the shared `changeMark`.
- `Row` draws its label, help and rule in the `--set-*` palette at the accounts page's sizes. Factory draws its own rows, to its pixel design.
- `SettingsPage` sets each page but AI accounts in a left-aligned column at the accounts page's inset, in the Inter face. Factory, Projects and Machines fill the settings pane, since their cards and tables use the width. The others are no wider than the settings main area at the pixel test's size. AI accounts keeps its own frame, so the pixel test is untouched. A project's Workflow page fills the pane as Projects does and draws its own head, the project's name with a trail under it and a link back, since it is drawn to its own pixel design.
- The menu is 260.5px wide, its border included, and overlaps the page by half a pixel, so that at 1440 the page is the 1180px its design frames draw. `web/e2e/settings-visual.ts` compares a page at that size.
- Below 720px the menu is hidden and `SettingsBack` is a row that stays above the scrolling page. On a category's page it opens the list of all settings. On a machine's page, an open project, its Workflow page and When nobody is watching it goes to the parent, and the sliders icon beside it, named All settings, opens the list, so every category stays within two presses. A page part that takes the whole page on a phone puts its own way back in that row, in place of the page's: the token form on Credentials goes back to the accounts. `headless` hides `Page`'s head then, and the page reads `SETTINGS_MENU`, the same 720px, to know that the row is there.
- Labs keeps `Page`'s head and sets that head's heading and sentence at its own frame's sizes, 26px and 15px, from `SettingsLabs.tsx`. The heading is bold at every width, also on a phone, where `Page`'s own heading is regular weight. Its phone frame draws the sentence at 14px. Its switch takes the `experiment` tone of `Switch`, green while on, which keeps its drawn size on a phone, as `solid` and `status` do, where the `accent` tone grows.

## Code

- `web/src/SettingsRow.tsx`: `Page`, `Section`, `pageAction`, `largePageAction`, `Row`
- `web/src/SettingsBrowserParts.tsx`: `BrowserPage`, `BrowserSection`
- `web/src/SettingsAway.tsx`: `SettingsAway`
- `web/src/Modal.tsx`: `largeLinkButton`, `largeFilledLinkButton`
- `web/src/media.ts`: `SETTINGS_MENU`
- `web/src/SettingsPage.tsx`: `SettingsPage`
- `web/src/SettingsMap.tsx`: `SettingsBack`, `BackTo`
- `web/src/SettingsFactory.tsx`: `SettingsFactory`
- `web/src/MachinePhone.tsx`: `PhoneHeading`
- `web/src/SettingsCredentials.tsx`: `SettingsCredentials`
- `web/src/SettingsLabs.tsx`: `SettingsLabs`
- `web/src/Switch.tsx`: `SwitchTrack`
- `web/src/SkillFinder.tsx`: `FindSkill`
- `web/src/SettingsReviewGate.tsx`: `SettingsReviewGate`
- `web/src/CouncilMembers.tsx`: `CouncilMembers`
- `web/src/SettingsCouncilGate.tsx`: `CouncilGatePage`
- `web/src/ProjectWorkflow.tsx`: `Frame`
- `web/src/SettingsIntegrations.tsx`: `SettingsIntegrations`
