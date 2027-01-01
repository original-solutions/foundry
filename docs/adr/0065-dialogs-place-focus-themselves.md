# 65. Dialogs place focus themselves

Status: accepted, 2026-12-01

## Context

Radix sends focus on close to the dialog's trigger, so a dialog opened without a `Dialog.Trigger` drops focus on body. Radix calls `onCloseAutoFocus` after the dialog has left the page. `autoFocus` loses to the dialog's own focus when Projects opens over New task.

## Decision

`useReturnFocus` returns focus to the newest still-connected element in the focus history, which is what opened the dialog. The history holds 20 elements and always keeps the last one focused on the page and in each open dialog, so a long pass through a dialog's fields and menus cannot push out what opened it, even when that is inside another dialog. When what opened it has gone and another dialog is still open around it, focus stays in that dialog: on the newest element there that is still connected, or on the dialog itself. It starts with the element focused when the page's first dialog renders, because nothing was recorded before then. `Projects` moves focus to the Add form's Name through `onOpenAutoFocus`, because by default it lands on the first Remove. `NewSession` gives autofocus to the first-prompt box, not the model field. The prompt is what the dialog is for, and a first keystroke in the model field would replace its text.

## Code

- `web/src/Modal.tsx`: `useReturnFocus`
- `web/src/Projects.tsx`: `Projects`
- `web/src/NewSession.tsx`: `NewSession`
