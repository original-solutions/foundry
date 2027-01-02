import { fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { KeySheet, keyGroups } from "./KeySheet";
import { useHelpKey } from "./shortcut";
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
    expect(sheet.textContent).not.toContain("A peek's steps");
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

  it("says ? opens every key only while the keyboard is not in a field or a terminal, since there ? is typed", () => {
    const anywhere = keyGroups.find((g) => g.where === "Anywhere")!;
    expect(anywhere.keys.find(([keys]) => keys[0] === "?")?.[1]).toBe("Every key, while the keyboard is not in a field or a terminal");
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

  it("lists A for what needs you, S for the slots and W for what holds work back under the Flow board, which need no card selected", () => {
    expect(keyGroups.find((g) => g.where === "The Flow board")?.keys).toEqual([
      [["A"], "Go through what needs you, one card at a time"],
      [["S"], "Show or hide what each slot is doing"],
      [["W"], "What holds work back: the issues others wait on, the most held back first"],
    ]);
  });

  it("lists ⌘, for Settings under Anywhere", () => {
    const anywhere = keyGroups.find((g) => g.where === "Anywhere")!;
    expect(anywhere.keys.find(([, what]) => what === "Settings, while the keyboard is not in a field or a terminal")?.[0].slice(1)).toEqual([","]);
  });
});

describe("keyGroups for a terminal", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.resetModules();
  });

  async function groupsOn(platform: string) {
    vi.spyOn(navigator, "platform", "get").mockReturnValue(platform);
    vi.resetModules();
    return (await import("./KeySheet")).keyGroups;
  }

  it("holds a group A terminal right after Anywhere, whose one row says Tab goes to the program and ⌘K takes the keyboard out on a Mac", async () => {
    const groups = await groupsOn("MacIntel");
    const at = groups.findIndex((g) => g.where === "A terminal");
    expect(at).toBe(groups.findIndex((g) => g.where === "Anywhere") + 1);
    expect(groups[at].keys).toEqual([[["Tab"], "Goes to the program, as every key does in a terminal but the ⌘ ones above; ⌘K takes the keyboard out"]]);
  });

  it("says off a Mac that Tab goes to the program, Ctrl keys included", async () => {
    const groups = await groupsOn("Linux x86_64");
    expect(groups.find((g) => g.where === "A terminal")?.keys).toEqual([[["Tab"], "Goes to the program, as every key does in a terminal, Ctrl ones included"]]);
  });

  it("shows the group in the ? sheet", () => {
    render(<Harness />);
    fireEvent.keyDown(document.body, { key: "?" });
    expect(screen.getByRole("heading", { name: "A terminal" })).toBeDefined();
  });
});

describe("SettingsKeyboard", () => {
  it("lists the keys of the group Anywhere, and of no other group", () => {
    render(<SettingsKeyboard {...pageProps()} />);
    const section = within(screen.getByRole("region", { name: "Keyboard" }));
    expect(section.getByText("Anywhere in Foundry. Press ? for every key, grouped by where it works.")).toBeDefined();
    const anywhere = keyGroups.find((g) => g.where === "Anywhere")!;
    const caps = (keys: readonly string[]) => keys.join(" ");
    const shown = section.getAllByRole("term").map((t) => caps([...t.querySelectorAll("kbd")].map((cap) => cap.textContent!)));
    expect([...shown].sort()).toEqual(anywhere.keys.map(([keys]) => caps(keys)).sort());
    expect(section.getAllByRole("definition").map((d) => d.textContent)).toEqual([
      "Jump to anything, or give Claude a new task",
      "Next terminal that needs you",
      "Open a terminal beside this one",
      "Find in the open terminal",
      "Settings",
      "Close what's on top",
      "Every key, in a sheet",
    ]);
  });

  it("sets the keys in two columns, and in one below 720px", () => {
    render(<SettingsKeyboard {...pageProps()} />);
    const list = screen.getAllByRole("definition")[0].closest("dl")!;
    expect(list.className.split(" ")).toContain("min-[720px]:grid-cols-2");
    expect(list.className.split(" ")).not.toContain("grid-cols-2");
  });

  it("opens the sheet that ? opens from All shortcuts, which a phone shows beside the heading", () => {
    vi.stubGlobal("matchMedia", (media: string) => ({ matches: false, media, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    const onKeys = vi.fn();
    render(<SettingsKeyboard {...pageProps({ onKeys })} />);
    fireEvent.click(screen.getByRole("button", { name: "All shortcuts →" }));
    expect(onKeys).toHaveBeenCalledTimes(1);
    vi.unstubAllGlobals();
  });
});


describe("the Settings key's row says it is off in a field or a terminal", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    vi.resetModules();
  });

  async function anywhereOn(platform: string) {
    vi.spyOn(navigator, "platform", "get").mockReturnValue(platform);
    vi.resetModules();
    return (await import("./KeySheet")).keyGroups.find((g) => g.where === "Anywhere")!;
  }

  it.each([
    ["MacIntel", "⌘"],
    ["Linux x86_64", "Ctrl"],
  ])("on %s, the Anywhere row for %s , reads Settings, while the keyboard is not in a field or a terminal", async (platform, mod) => {
    const anywhere = await anywhereOn(platform);
    const row = anywhere.keys.find(([keys]) => keys.length === 2 && keys[0] === mod && keys[1] === ",");
    expect(row?.[1]).toBe("Settings, while the keyboard is not in a field or a terminal");
  });

  it("has every key that works anywhere on Settings › This browser too", () => {
    render(<Harness />);
    fireEvent.keyDown(document.body, { key: "?" });
    expect(screen.getByRole("dialog", { name: "Keyboard" }).textContent).toContain("Settings, while the keyboard is not in a field or a terminal");
    const { container } = render(<SettingsKeyboard {...pageProps()} />);
    const caps = (keys: readonly string[]) => keys.join(" ");
    const shown = [...container.querySelectorAll("dt")].map((keys) => caps([...keys.querySelectorAll("kbd")].map((cap) => cap.textContent!)));
    expect(shown.sort()).toEqual(keyGroups.find((group) => group.where === "Anywhere")!.keys.map(([keys]) => caps(keys)).sort());
    for (const words of container.querySelectorAll("dd")) expect(words.textContent).not.toBe("");
  });
});
