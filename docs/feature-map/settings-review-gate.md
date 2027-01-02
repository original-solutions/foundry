# Settings: Review Gate

A user switches the personas of the built-in review on and off, edits or resets every prompt it uses, and sees the projects where the council replaced it, at `/settings/review-gate`.

Source: web/src/SettingsReviewGate.tsx, web/src/reviewGateApi.ts, crates/foundryd/src/api/review_gate_settings.rs, crates/foundryd/src/review_personas.rs

## Sub-features

- **Page**: heading `Review Gate` with `Each persona reads every pull request with its own question. All of them run at the same time.` It reads `Loading the personas…` until the first answer, and `Could not read the Review Gate settings: <reason>` with button `Try again` when the read fails.
- **Category summary**: link `Review Gate` under `Review Gates` in the settings list, such as `10 of 11 personas`.
- **Built-in review**: switch `Built-in review`, disabled with the reason under it while the daemon refuses to turn it on.
- **Replaced by Council**: region `Replaced by Council` links each project where the council decides. It is absent with none.
- **Personas**: list `Personas`, with `10 of 11 on` above it. Each row has a switch named for the persona, and a button whose name is the persona's name, its question and `Edited` when its prompt differs from the default.
- **Edit a prompt**: the row's button opens textbox `<persona> prompt` and button `Reset to default`, which is disabled while the prompt is the default.
- **Shared rules and Checker**: buttons `Shared rules` and `Checker` at the foot open textboxes `Shared rules prompt` and `Checker prompt` in the same way, each under a warning.
- **Save bar**: every change waits in region `Unsaved changes`, with `Discard` and `Save 1 change`. Save posts only what changed to `POST /api/review-gate/settings`, with null for a reset. A refusal shows in the row it names, and the text stays in the box.
- **Locked by an older coordinator**: when the acting coordinator speaks a protocol older than `REVIEW_PERSONAS_SINCE`, the switches are disabled, the boxes are read-only, and the page gives the reason.

## How to get to it (user POV)

- Link `Settings` in the top bar (role `banner`), then `Review Gate` in the settings list. On a narrow screen, press button `All settings` above the page, then `Review Gate` in the dialog.
- URL `/settings/review-gate`.

## Driving it

The steps were driven in headless Chromium on the build of the branch for #2901, after doctor showed the served path was that checkout, with the Review Gate settings at their defaults. A browser drive is owed for **Replaced by Council** with a project in it, **Locked by an older coordinator**, which needs a second machine, a failed read, an edit of the checker's prompt, and the state of `Built-in review` in step 1, which changed after that drive: on a machine alone, and with a listed machine that is too old or not heard from, which needs a second machine.

1. From `/`, click link `Settings`, then link `Review Gate`. The entry reads `10 of 11 personas`, the list has eleven rows, `Built-in review` is off and enabled on a machine alone, and no `Replaced by Council` shows. While a listed machine is too old or not heard from, `Built-in review` is disabled and the line under it names that machine.
2. Click button `Security`. Textbox `Security prompt` holds the default, and `Reset to default` is disabled.
3. Fill the box with `**fm-gate: who gets in?**` and press switch `Design system`. The bar reads `2 changes · Design system on → off · Security prompt default → edited, 25 characters`. Save answers 200.
4. Reload. The entry reads `9 of 11 personas`, and the Security row reads `fm-gate: who gets in?` and `Edited`.
5. Open `Security`, empty the box and save. It answers 422, and the row shows `This needs a prompt.` Fill it with 16385 letters and save: the row shows `A prompt can be 16 KB at most.`, and the box still holds the text.
6. Press `Reset to default` and save. It posts `{"personas":{"security":{"prompt":null}}}`, and `Edited` goes.
7. Click button `Shared rules`. The warning is over the box. Fill it and save: the button's name ends in `Edited`. Press `Reset to default` and save: the mark goes.
8. Turn every persona off and save. It answers 422 and shows `Keep at least one persona on.` Press `Discard`.
9. Turn `Design system` on and save. The entry reads `10 of 11 personas` again.
10. At 390 wide, the page does not scroll sideways. Button `All settings` opens a dialog with link `Review Gate`.

## Gotchas

- A row's switch and its button both start with the persona's name. Match by role, and match the button by prefix, since its name carries the question.
- `Reset to default` only fills the box. Nothing is sent until the save.
