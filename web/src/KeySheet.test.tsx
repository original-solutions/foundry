import { fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { KeySheet, keyGroups, useHelpKey } from "./KeySheet";
import { SettingsKeyboard } from "./SettingsKeyboard";
import { pageProps } from "./test-utils";

function Harness() {
  const [open, setOpen] = useState(false);
  useHelpKey(() => setOpen(true));
  return (
    <>
      <input aria-label="Task" />
      <div className="xterm">
        <textarea aria-label="Terminal input" />
      </div>
      <KeySheet open={open} onOpenChange={setOpen} />
    </>
  );
}

describe("KeySheet", () => {
  it("opens on ? and lists the keys, grouped by where they work", () => {
    render(<Harness />);

    fireEvent.keyDown(document.body, { key: "?" });

    const sheet = screen.getByRole("dialog", { name: "Keyboard" });
    for (const what of ["Jump to a terminal, a view or an action, or give Claude a new task", "Go to the next terminal that needs you", "Find in the open terminal", "Next file"]) {
      expect(sheet.textContent).toContain(what);
    }
    expect(screen.queryByRole("heading", { name: "The Sessions list" })).toBeNull();
    expect(sheet.textContent).not.toContain("Sessions list");
  });

  it("lists the keys of the task box, the palette's actions, find, a commit, a comment, and a reply", () => {
    render(<Harness />);
    fireEvent.keyDown(document.body, { key: "?" });

    const sheet = screen.getByRole("dialog", { name: "Keyboard" });
    for (const what of [
      "Start the task",
      "Leave the board's empty task line",
      "Back from what can be done to the list",
      "The older match",
      "The newer match",
      "Earlier or later commit; before the first, all changes",
      "Add the comment on a line",
      "Drop the comment being written",
      "Send the reply",
      "Close the reply box",
      "Close what is on top: a dialog, sheet or card",
    ]) {
      expect(sheet.textContent).toContain(what);
    }
  });

  it("leaves ? alone while typing, in a field or in a terminal", () => {
    render(<Harness />);

    fireEvent.keyDown(screen.getByLabelText("Task"), { key: "?" });
    fireEvent.keyDown(screen.getByLabelText("Terminal input"), { key: "?" });

    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("keyGroups", () => {
  it("keeps no ⌘B row and no key of the sidebar's tree", () => {
    const anywhere = keyGroups.find((g) => g.where === "Anywhere")!;
    expect(anywhere.keys.find(([keys]) => keys.at(-1) === "B")).toBeUndefined();
    expect(keyGroups.some((g) => g.where === "The Sessions list")).toBe(false);
    const text = keyGroups.flatMap((g) => g.keys.map(([, what]) => what)).join("\n");
    for (const gone of ["rail", "drawer", "Unfold", "fold the workspace", "workspaces list", "Collapse"]) expect(text).not.toContain(gone);
    expect(keyGroups.some((g) => g.where === "The workspaces list")).toBe(false);
  });

  it("says ? opens this list only while the keyboard is not in a field or a terminal, since there ? is typed", () => {
    const anywhere = keyGroups.find((g) => g.where === "Anywhere")!;
    expect(anywhere.keys.find(([keys]) => keys[0] === "?")?.[1]).toBe("This list, while the keyboard is not in a field or a terminal");
  });

  it("lists the Flow board's keys that the peek's footer names: space, enter, J and K", () => {
    const board = keyGroups.find((g) => g.where === "The Flow board, with a card selected")!;
    expect(board.keys).toEqual([
      [["Space"], "Open or close the card's peek"],
      [["Enter"], "Open the card's lead terminal"],
      [["J"], "Select the next card, in column order"],
      [["K"], "Select the card before"],
    ]);
  });

  it("lists ⌘, for Settings under Anywhere", () => {
    const anywhere = keyGroups.find((g) => g.where === "Anywhere")!;
    expect(anywhere.keys.find(([, what]) => what === "Settings")?.[0].slice(1)).toEqual([","]);
  });
});

describe("SettingsKeyboard", () => {
  it("renders every group of keyGroups, read-only", () => {
    render(<SettingsKeyboard {...pageProps()} />);
    for (const group of keyGroups) expect(screen.getByRole("heading", { name: group.where })).toBeDefined();
    expect(screen.getByText("Settings")).toBeDefined();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("says the keys cannot be changed here, so nobody hunts for an edit control", () => {
    render(<SettingsKeyboard {...pageProps()} />);
    expect(screen.getByText(/You cannot change them here\./)).toBeDefined();
  });
});

