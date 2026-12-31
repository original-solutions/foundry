import { useLayoutEffect, useRef } from "react";
import { Modal } from "./Modal";
import { onMac, typing } from "./shortcut";

const mac = onMac();
const mod = mac ? "⌘" : "Ctrl";
const alt = mac ? "⌥" : "Alt";

export const keyGroups: { where: string; keys: [string[], string][] }[] = [
  {
    where: "Anywhere",
    keys: [
      [[mod, "K"], "Jump to a terminal, a view or an action, or give Claude a new task"],
      [[mod, "J"], "Go to the next terminal that needs you"],
      [[mod, "F"], "Find in the open terminal"],
      [[mod, "\\"], "Open a terminal beside this one, or close the split"],
      [[mod, ","], "Settings, while the keyboard is not in a field or a terminal"],
      [["Esc"], "Close what is on top: a dialog, sheet or card"],
      [["?"], "This list, while the keyboard is not in a field or a terminal"],
    ],
  },
  {
    where: "A terminal",
    keys: [[["Tab"], mac ? "Goes to the program, as every key does in a terminal but the ⌘ ones above; ⌘K takes the keyboard out" : "Goes to the program, as every key does in a terminal, Ctrl ones included"]],
  },
  {
    where: "The Flow board, with a card selected",
    keys: [
      [["Space"], "Open or close the card's peek"],
      [["Enter"], "Open the card's lead terminal"],
      [["J"], "Select the next card, in column order"],
      [["K"], "Select the card before"],
    ],
  },
  {
    where: "A peek's steps, with the keyboard on them",
    keys: [
      [["←", "→"], "The step before or after"],
      [["Home", "End"], "The first step, or the latest"],
    ],
  },
  {
    where: "The Flow board",
    keys: [
      [["A"], "Go through what needs you, one card at a time"],
      [["S"], "Show or hide what each slot is doing"],
      [["W"], "What holds work back: the issues others wait on, the most held back first"],
    ],
  },
  {
    where: "What holds work back",
    keys: [
      [["J", "K"], "The next issue others wait on, or the one before"],
      [["Enter"], "Go to its card"],
      [["W", "Esc"], "Back to the board"],
    ],
  },
  {
    where: "Going through what needs you",
    keys: [
      [["J", "K"], "The next card, or the one before; → and ← do the same"],
      [["Esc"], "Back to the board, with that card selected"],
    ],
  },
  {
    where: "The Flow board, when something changed since you looked",
    keys: [
      [["N"], "Go to the next card that changed"],
      [["C"], "Show or hide the list of changes"],
    ],
  },
  {
    where: "The task box",
    keys: [
      [[mod, "Enter"], "Start the task"],
      [["Esc"], "Leave the board's empty task line"],
    ],
  },
  {
    where: "The jump palette",
    keys: [
      [["Enter"], "Open"],
      [["Shift", "Enter"], "Open beside the open terminal"],
      [[mod, "Enter"], "Make what you typed a new task, whichever row is picked"],
      [["↑", "↓"], "Move through the list"],
      [["Tab"], "What can be done with the picked terminal, ended session, New shell row, card or GitHub row, or what a folded row holds"],
      [["Shift", "Tab"], "Back from what can be done to the list"],
      [["⌫"], "Back to the list too, from an empty box"],
      [[alt, "1–5"], "Show all, or only sessions, ended sessions, issues or actions"],
    ],
  },
  {
    where: "Find in a terminal",
    keys: [
      [["Enter"], "The older match"],
      [["Shift", "Enter"], "The newer match"],
      [["Esc"], "Close find"],
    ],
  },
  {
    where: "A workspace's changes",
    keys: [
      [["j"], "Next file"],
      [["k"], "Previous file"],
      [["v"], "Mark the file viewed, and go to the next one not viewed"],
      [["[", "]"], "Earlier or later commit; before the first, all changes"],
      [[mod, "Enter"], "Add the comment on a line"],
      [["Esc"], "Drop the comment being written"],
    ],
  },
  {
    where: "A name being edited, a machine's or a session's",
    keys: [
      [["Enter"], "Save the name; an empty one clears a session's"],
      [["Esc"], "Put the name back"],
    ],
  },
  {
    where: "A reply box, on a card or a toast",
    keys: [
      [["Enter"], "Send the reply"],
      [["Esc"], "Close the reply box; on a toast, dismiss the toast"],
    ],
  },
];

export function useHelpKey(run: () => void) {
  const latest = useRef(run);
  useLayoutEffect(() => {
    latest.current = run;
  });
  useLayoutEffect(() => {
    const listener = (event: KeyboardEvent) => {
      if (event.key !== "?" || event.metaKey || event.ctrlKey || event.altKey || typing(event.target)) return;
      event.preventDefault();
      latest.current();
    };
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, []);
}

export function KeyRows({ keys, className }: { keys: [string[], string][]; className: string }) {
  return (
    <dl className={className}>
      {keys.map(([pressed, what]) => (
        <div key={what} className="flex items-baseline gap-3">
          <dt className="flex w-24 shrink-0 gap-1">
            {pressed.map((key) => (
              <kbd key={key} className="min-w-5 rounded border border-neutral-700 bg-neutral-800 px-1.5 py-px text-center font-sans text-xs text-neutral-200 shadow-[0_1px_0] shadow-neutral-700">
                {key}
              </kbd>
            ))}
          </dt>
          <dd className="text-neutral-300">{what}</dd>
        </div>
      ))}
    </dl>
  );
}

export function KeyList() {
  return (
    <>
      {keyGroups.map((group) => (
        <section key={group.where}>
          <h3 className="mb-1.5 text-[11px] font-semibold tracking-wider text-neutral-500 uppercase">{group.where}</h3>
          <KeyRows keys={group.keys} className="space-y-1" />
        </section>
      ))}
    </>
  );
}

export function KeySheet({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  return (
    <Modal open={open} onOpenChange={onOpenChange} wide title="Keyboard" description="Every key Foundry answers, by where it works. Esc closes this.">
      <div className="mt-4 max-h-[70dvh] space-y-4 overflow-y-auto">
        <KeyList />
      </div>
    </Modal>
  );
}
