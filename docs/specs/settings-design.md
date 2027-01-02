# Settings design

Product: Foundry. How the Settings pages are built to Tom's drawings of 2027-01-01, and which drawing wins when a page, a spec and a frame disagree.

Status: approved by Tom on 2027-01-01 in chat ("the final foundry work must be pixel-perfect with the design where appropriate"). See [docs/specs/README.md](README.md) for build status.

## Goal

Each page in the table below matches its frame under a pixel test, at 1440 wide, in light and dark, and still does everything it did before.

## The references

The frames are in `~/Documents/foundry-board.pen`. Each is exported to [settings-design/](settings-design/) as a PNG, for people, and as pen.dev's `html-css`, for the tests, named `<name>-light` and `<name>-dark`. The HTML holds the layer names as `data-pencil-name`.

| Page | Frames |
|------|--------|
| The menu and the page frame | every desktop frame |
| Factory | `factory`, `factory-off` |
| Projects | `projects`, `project` |
| Schedules | `schedules` |
| Machines | `machines`, `machine` |
| AI accounts, Account access, and the dialogs that add an account | `accounts`, `account-access`, `add-account`, `sign-in-codex`, `sign-in-grok` |
| Skills | `skills` |
| Director | `director`, `responses-off`, `director-off`, `missing-information`, `missing-information-off` |
| Credentials | `credentials`, `credentials-token`, `credentials-saved`, `credentials-add`, `credentials-failed`, `credentials-services`, `credentials-gitlab`, `credentials-bitbucket`, `credentials-other`, `credentials-add-service` |
| Vims | `vims` |
| This browser, and When nobody is watching | `browser`, `away` |
| Labs | `labs`, `labs-on` (they draw the first experiment only; a later one has a card of the same look below it) |

The Output page's frames and prototype are in [settings-output/](settings-output/README.md).

Council and Council Review Gate are drawn in [council-decisions/](council-decisions/), and their rules are in [council-decisions.md](council-decisions.md). Review Gate is drawn in [review-gate/](review-gate/), with its rules in [review-gate.md](review-gate.md). AI accounts is redrawn as a matrix of accounts and machines, which Tom approved on 2027-01-01. [AI accounts](#ai-accounts) below says how it is built. The top bar belongs to the whole app and [flow-board.md](flow-board.md), so it stays as it is and no test here compares it.

A frame named `mobile-<name>` is the same page at 390 wide. As in council-decisions.md, phone frames are looks only and have no pixel test: the page follows the frame's order, sizes and grouping, and the pull request shows a picture of it beside the frame. Projects also has an ordinary test, in `web/e2e/settings-projects-layout-visual.spec.ts`, that compares the place of each text, card and icon in `mobile-projects` and `mobile-project` with the page's, to 1px, and each card's size. It names what the app adds, leaves out or words differently, mypick's status line among them.

### Preparing an export

pen.dev exports a box that has a border as `box-sizing: content-box` and leaves its padding inside its width and height, so the box renders too large. The Settings menu is 284.5px wide in a raw export and 260.5px on the board. `node docs/specs/settings-design/prepare.mjs <file>...` takes the padding off again. Run it once on each new export. It skips a file it has already prepared. The references in `council-decisions/` are prepared the same way. Those in `ai-accounts/` and for the Workflow page are not, and their tests pass against them as they are.

The script also adds a transparent layer named `Page` over the part of a frame that belongs to the page itself. On a desktop frame that is everything right of the menu and below the top bar, 1180px wide. On a phone frame it starts below the back link and ends at the tab bar. On a desktop frame with no Settings menu, such as a Flow frame, it is everything below the top bar. Some frames place their parts directly on the board and have no one layer that holds the page, so a screenshot of `Page` is the way to compare any of them.

A reference that is wrong is fixed in the .pen and exported again. Nobody edits one by hand to make a test pass.

## Which one wins

1. **The frame wins on looks:** sizes, spacing, type, colours, icons, the order of parts, and the words of a part that both the frame and the app have. Where two frames differ from each other, such as the heading's size on Labs and on Factory, each page follows its own.
2. **The app wins on behaviour:** what a control does, its options, its limits, how it saves and what it refuses. A spec that decides a behaviour still decides it.
3. **Nothing a person can do today is lost.** A control, message or state the frame does not draw stays. It is drawn in the frame's style, where it moves the drawn parts least, and the pixel test leaves it out.
4. **A drawn control with nothing behind it is not built.** The pixel test removes it from the reference. That covers every link to a page Foundry does not have: Fleet maintenance, Local credentials, Run history, Find a skill, Build agent, Factory config and Run settings. A link to a page Foundry does have is built.
5. **Plugins are not built.** The menu entry and page **Workflow integrations**, **Add a reviewer**, **Connect a tracker**, the `acme-*` reviewers and a tracker's Issues panel are left over on the board from before plugins were dropped ([#2865](https://github.com/original-solutions/foundry/issues/2865)).
6. **Names and numbers in a frame are sample data.** The test's fixture holds them, and the page holds none.

## The pixel test

- One spec per page, `web/e2e/settings-<page>-visual.spec.ts`, on the shared harness in `web/e2e/settings-visual.ts`. Each compares the app's settings pane with the reference's `Page` layer, in both themes, at the threshold and the pixel limit the other visual tests use, and compares the text line by line.
- The window is sized so that the pane is as large as the `Page` layer. The size of the menu and the top bar therefore changes no page's test.
- A test lists by layer name what it removes from the reference, and by role and name what it hides in the app. A layer name the frame holds more than once is given as `name#n of m`, the nth of its m. A layer inside another match of the same name is not counted: the pair is one layer, given by its bare name. Each entry falls under rule 3, 4 or 5 above, and the pull request says which. Nothing is left out because it does not match.
- A frame that draws one layer in a colour, or with words, a rule of the app forbids is a drawing error. Only an instructor's answer on the page's issue allows it. The test then names a layer in a forbidden colour under `uncolour`, which draws the layer and the app's part in the same fixed colours, so its place, size and letters are still compared. A component or unit test covers its real colour. The only such layers are four chips and one status line on Projects, in `projects` and `project` ([#2874](https://github.com/original-solutions/foundry/issues/2874)). Foundry's chip is drawn in the wrong colour. The chips of `replymate`, `tc-llm-bridge` and `mesoprep` are drawn as grey `··` placeholders, so the test leaves out their letters too, with `unlabel`, and still compares their place and size. `web/src/projectTone.test.ts` covers the colours and `web/src/face.test.ts` the letters. Mypick's status line is drawn as `building the schema · 25 issues`, which is not a wording [P3-settings](P3-settings.md) lists, so the test hides the words with `blank`. An ordinary test in `web/e2e/settings-projects-visual.spec.ts` compares where the line starts and its size of type and colour, and `web/src/projectStatus.test.ts` covers the app's wording.
- A state the frames do not draw is covered by the page's component tests.
- A frame that draws a row under the pointer, or a run in progress, is matched with the harness's `hover` and `events`.

## AI accounts

The frames replace the page and the Add account dialog that [ai-accounts.md](ai-accounts.md) draws under "Targets". Its New session, Start refused and Machine gateway references stay. So do its decisions: these rules say where each thing the page shows today goes, and change none of what it does.

### The page, `/settings/accounts`

- **An account's name** is what Foundry knows it by: the email of a Claude sign-in, and the label of a Codex sign-in, a key or an endpoint. `Work`, `Personal` and `Team` are sample data. The plan, and the kind of a key or an endpoint, stand in a small second line under the name when there is one, as in `Max` or `API key`. The row keeps its height. A long name is cut with an ellipsis, and its full text is in its title and accessible name.
- **A row** is an enabled account, in the order that dragging or the arrow keys set. A disabled account is not in the matrix. While there is one, a line under the table says `<n> disabled` and links to Account access.
- **A column** is a listed machine, in coordinator order. With more machines than fit, the table scrolls sideways inside its card, and Provider and Account stay in place. An offline machine's name is dimmed, and its cells show the last report and do nothing.
- **A cell** is a button that names its account, machine and state. Its states are:

| State | Looks | When | Pressing it |
|---|---|---|---|
| First choice | as drawn | Ready, and the first enabled account in the order that was added on the machine | opens its menu |
| Not in use | the drawn Backup cell | Ready, and below the first choice | opens its menu |
| Sign in | as drawn | never added on the machine | opens the dialog with the provider, account and machine filled in |
| Signed out | the drawn Sign in cell, in the warning colour | added, and signed out | the same |
| At limit | the drawn round cell with a clock, in the warning colour | at its limit | opens its menu, with `Try again` while today's page offers it |
| Failed | the drawn round cell with a cross, in the error colour | a key or an endpoint that failed | opens its menu, with `Try again` |
| Not known yet | the drawn round cell, empty and dimmed | no status yet | nothing |
| Not installed | as drawn | the CLI is not on the machine and Foundry cannot install it | nothing |

- **A machine never moves past a problem.** The first enabled account that was added on a machine is the one a start uses there, also when it is signed out, at its limit or failed, and the start is then refused (A6). So no account below it is shown as the first choice. Foundry never switches account because one hit its limit: the vendors prohibit getting around a limit that way ([ai-accounts.md](ai-accounts.md), "Terms this rests on"). The drawn word `Backup` suggests that it does, so the legend and the cells say `Not in use`, and no text on the page calls an account a backup or a fallback. The drawn line `Each machine uses the first signed-in account in the list.` says otherwise, and reads here `Each machine uses the first account in the list that was added there.`
- **Problems are said in words too.** Under the table, one line for each account that is signed out, at its limit or failed on a machine, with the words and the action of today's row. With no problem there is no line.
- **The legend** shows the drawn states that exist here, and adds Signed out, At limit and Failed while one is on the page.
- **A row's `…` menu** holds Disable, Remove and `Sign in on another machine`, as they work today.
- **A machine in gateway mode** uses no account of the list for Claude. Its Claude cells are dimmed and say so in their titles.
- **Every provider can have any number of accounts on a machine**, and the page sets no limit. Claude, Codex and Grok work that way today.
- **Antigravity** is drawn with a row for each account, and that is where it is going. Today Foundry runs `agy` only on the one sign-in of the machine's own user ([antigravity.md](antigravity.md), AG1). That is a choice Foundry made, not a limit of Antigravity. Until Foundry keeps Antigravity accounts of its own, the section has one row, `Google account`, with a cell for each machine, and no `Add account`. The change that adds them gives each account its row, as drawn. `Switch login` is not built: with a folder for each account, nothing has to be switched.
- **Grok** is on Account access, as drawn.
- The rows for the session defaults keep every model and effort they offer today. An unknown stored effort keeps its words.

### Account access, `/settings/accounts/access`

`Provider access →` on the page opens it, and `Account priority →` goes back. Its two cards for Grok and Antigravity and the card for Claude and Codex are as drawn. The buttons in the frame are samples, one kind on each row. Each real row has all that apply:

- a Grok account: `Sign in` or `Sign in again`, and `Remove`. The drawn third row, which shows only `Remove`, is not a row of its own;
- a machine under Antigravity: nothing when it is signed in, `Sign in` when it is signed out or Foundry can install the CLI, and `Machine settings →` otherwise. `Account details` is not built;
- a Claude or Codex account: `Sign in elsewhere`, `Remove`, and the switch that enables or disables it. A disabled account is listed after the enabled ones of its provider, and cannot be dragged.

The pixel test leaves the buttons and switches of these rows out, and compares the rest of the page.

### The dialogs

`add-account`, `sign-in-codex` and `sign-in-grok` draw the form for an endpoint, a Codex sign-in and a Grok sign-in. The other kinds use the same fields in the same places. Each dialog follows `Modal backdrop` in its reference.

- `Machine` takes several machines for a key or an endpoint, as today. With one chosen it shows that machine's name, as drawn, and with more `<n> machines`. A picked machine that can no longer be used says why in the closed field, such as `<machine> · Offline`, or `<n> machines · <n> offline`. An offline machine picked for a key can still be unticked.
- The words about a provider's terms, the terminal, the check after it, the result for each machine, a refusal and an account that is already signed in stay, in the drawn dialog's style.
- The key field is emptied after it is sent, and no text shows a key.
