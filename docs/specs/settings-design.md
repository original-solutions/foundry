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
| Skills | `skills` |
| Director | `director`, `responses-off`, `director-off`, `missing-information`, `missing-information-off` |
| Credentials | `credentials`, `credentials-token`, `credentials-saved`, `credentials-add`, `credentials-failed`, `credentials-services`, `credentials-gitlab`, `credentials-bitbucket`, `credentials-other`, `credentials-add-service` |
| Vims | `vims` |
| This browser, and When nobody is watching | `browser`, `away` |
| Labs | `labs`, `labs-on` |

Council, Council Review Gate and Review Gate are drawn in [council-decisions/](council-decisions/), and their rules are in [council-decisions.md](council-decisions.md). AI accounts keeps its own design and pixel test ([ai-accounts.md](ai-accounts.md)). Its frame on the board was redrawn as a matrix of accounts and machines. That is not approved here, and it is not exported. The top bar belongs to the whole app and [flow-board.md](flow-board.md), so it stays as it is and no test here compares it.

A frame named `mobile-<name>` is the same page at 390 wide. As in council-decisions.md, phone frames are looks only and have no pixel test: the page follows the frame's order, sizes and grouping, and the pull request shows a picture of it beside the frame.

### Preparing an export

pen.dev exports a box that has a border as `box-sizing: content-box` and leaves its padding inside its width and height, so the box renders too large. The Settings menu is 284.5px wide in a raw export and 260.5px on the board. `node docs/specs/settings-design/prepare.mjs <file>...` takes the padding off again. Run it once on each new export. It skips a file it has already prepared. The references in `council-decisions/` are prepared the same way. Those in `ai-accounts/` and for the Workflow page are not, and their tests pass against them as they are.

The script also adds a transparent layer named `Page` over the part of a frame that belongs to the page itself. On a desktop frame that is everything right of the menu and below the top bar, 1180px wide. On a phone frame it starts below the back link and ends at the tab bar. Some frames place their parts directly on the board and have no one layer that holds the page, so a screenshot of `Page` is the way to compare any of them.

A reference that is wrong is fixed in the .pen and exported again. Nobody edits one by hand to make a test pass.

## Which one wins

1. **The frame wins on looks:** sizes, spacing, type, colours, icons, the order of parts, and the words of a part that both the frame and the app have. Where two frames differ from each other, such as the heading's size on Labs and on Factory, each page follows its own.
2. **The app wins on behaviour:** what a control does, its options, its limits, how it saves and what it refuses. A spec that decides a behaviour still decides it.
3. **Nothing a person can do today is lost.** A control, message or state the frame does not draw stays. It is drawn in the frame's style, where it moves the drawn parts least, and the pixel test leaves it out.
4. **A drawn control with nothing behind it is not built.** The pixel test removes it from the reference. That covers every link to a page Foundry does not have: Fleet maintenance, Local credentials, Provider access, Run history, Find a skill, Build agent, Factory config and Run settings. A link to a page Foundry does have is built.
5. **Plugins are not built.** The menu entry and page **Workflow integrations**, **Add a reviewer**, **Connect a tracker**, the `acme-*` reviewers and a tracker's Issues panel are left over on the board from before plugins were dropped ([#2865](https://github.com/original-solutions/foundry/issues/2865)).
6. **Names and numbers in a frame are sample data.** The test's fixture holds them, and the page holds none.

## The pixel test

- One spec per page, `web/e2e/settings-<page>-visual.spec.ts`, on the shared harness in `web/e2e/settings-visual.ts`. Each compares the app's settings pane with the reference's `Page` layer, in both themes, at the threshold and the pixel limit the other visual tests use, and compares the text line by line.
- The window is sized so that the pane is as large as the `Page` layer. The size of the menu and the top bar therefore changes no page's test.
- A test lists by layer name what it removes from the reference, and by role and name what it hides in the app. Each entry falls under rule 3, 4 or 5 above, and the pull request says which. Nothing is left out because it does not match.
- A state the frames do not draw is covered by the page's component tests.
