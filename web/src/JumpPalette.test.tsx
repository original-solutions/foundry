import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Changes } from "./api";
import { fleet } from "./fleet";
import { JumpPalette } from "./JumpPalette";
import { TerminalActions } from "./TerminalMenu";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp } from "./test-utils";

const machines = fleet(
  [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }), terminal(ME, "t2", "w1", "running")],
  settings(),
  {},
  [ME],
);

const daemon = () =>
  fakeDaemon({
    "/api/machine": () => json(200, { id: ME }),
    "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes),
  });

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => vi.unstubAllGlobals());

async function show(current?: string) {
  const onCreate = vi.fn();
  const onChanges = vi.fn();
  function Shown() {
    const [open, setOpen] = useState(true);
    return (
      <TerminalActions machines={machines} stale={false} current={current} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={onChanges} onFind={vi.fn()} onNewSession={vi.fn()}>
        <JumpPalette machines={machines} open={open} onOpenChange={setOpen} onCreate={onCreate} current={current ? { terminal: current, title: "fix login / sonnet" } : undefined} />
      </TerminalActions>
    );
  }
  await renderApp(<Shown />, current ? `/terminals/${current}` : "/");
  const dialog = await screen.findByRole("dialog", { name: "Jump to" });
  return { dialog, input: within(dialog).getByRole("combobox"), onCreate, onChanges };
}

describe("JumpPalette", () => {
  it("acts on a pick from the palette: Tab lists what can be done with it, typing narrows the list and Enter does it", async () => {
    daemon();
    const { dialog, input, onChanges } = await show("t1");
    fireEvent.change(input, { target: { value: "login shell" } });
    fireEvent.keyDown(input, { key: "Tab" });

    expect(within(dialog).getByRole("listbox", { name: "Actions for fix login / shell" })).toBeDefined();
    expect(input.getAttribute("aria-label")).toBe("Actions for fix login / shell");
    expect((input as HTMLInputElement).value).toBe("");
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Open",
      "Open beside",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "End shell…",
      "Archive fix login…",
    ]);

    fireEvent.change(input, { target: { value: "chan" } });
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["Changes in fix login"]);
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onChanges).toHaveBeenCalledWith("w1");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("goes back from a pick's actions to the list as it was on Escape or on Backspace in an empty box", async () => {
    daemon();
    const { dialog, input } = await show("t1");
    fireEvent.change(input, { target: { value: "login" } });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    const picked = input.getAttribute("aria-activedescendant");

    fireEvent.keyDown(input, { key: "Tab" });
    expect(within(dialog).getByRole("listbox", { name: /^Actions for/ })).toBeDefined();
    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
    expect((input as HTMLInputElement).value).toBe("login");
    expect(input.getAttribute("aria-activedescendant")).toBe(picked);

    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Backspace" });
    expect(within(dialog).getByRole("listbox", { name: "Sessions, shells, views and actions" })).toBeDefined();

    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("offers a new task of what you typed in the palette", async () => {
    daemon();
    const { dialog, input, onCreate } = await show();
    fireEvent.change(input, { target: { value: "zzz nothing" } });

    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("New task “zzz nothing”")]);
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onCreate).toHaveBeenCalledWith("zzz nothing");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("opens a row's actions from its button, where a session offers its steps and ending it asks first", async () => {
    const { calls } = daemon();
    const { dialog } = await show();
    fireEvent.click(within(dialog).getByRole("button", { name: "Actions for fix login / sonnet" }));

    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Open",
      "Steps",
      "Rename",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "End sonnet…",
      "Archive fix login…",
    ]);
    fireEvent.click(within(dialog).getByRole("option", { name: "End sonnet…" }));

    const ask = await screen.findByRole("dialog", { name: "End sonnet?" });
    expect(ask.textContent).toMatch(/middle of a turn/);
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
    expect(calls).toEqual([]);
  });
});
