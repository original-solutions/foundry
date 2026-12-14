import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "./api";
import type { FlowBoard, FlowCard } from "./flow/place";
import { fleet, type MachineView } from "./fleet";
import { useSettledNow } from "./FleetView";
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

const daemon = () => fakeDaemon({ "/api/machine": () => json(200, { id: ME }) });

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

describe("issues and pull requests in the palette", () => {
  const card = (extra: Partial<FlowCard>): FlowCard => ({ key: "o__r__1285__1", kind: "run", column: "building", project: "p1", title: "jump to an issue", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
  const run = card({ issue: 1285, prUrl: "https://github.com/o/r/pull/1300" });
  const ready = card({ key: "p1#1290", kind: "ready", column: "next", issue: 1290, issueUrl: "https://github.com/o/r/issues/1290", title: "a ready issue" });
  const board: FlowBoard = { columns: { need: [], next: [ready], building: [run], gate: [], merge: [] }, offBoard: [] };
  const headings = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };

  async function showCards(path = "/machines") {
    const onCreate = vi.fn();
    function Shown() {
      const [open, setOpen] = useState(true);
      return <JumpPalette machines={machines} open={open} onOpenChange={setOpen} onCreate={onCreate} board={board} headings={headings} projects={[{ id: "p1", name: "demo", repo: "https://github.com/o/r" }]} />;
    }
    const { router } = await renderApp(<Shown />, path);
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    return { dialog, input: within(dialog).getByRole("combobox"), onCreate, router };
  }

  it("lists a card under Issues and pull requests once a number is typed, and none before", async () => {
    daemon();
    const { dialog, input } = await showCards();
    expect(within(dialog).queryByText("Issues and pull requests")).toBeNull();
    expect(within(dialog).queryByRole("option", { name: /#1285/ })).toBeNull();

    fireEvent.change(input, { target: { value: "#1285" } });
    expect(within(dialog).getByText("Issues and pull requests")).toBeDefined();
    const option = within(dialog).getAllByRole("option")[0];
    expect(option.textContent).toContain("#1285 jump to an issue");
    expect(option.textContent).toContain("demo · Building · PR #1300");
  });

  it("opens a run card on the Flow board with its key in the search", async () => {
    daemon();
    const { input, router } = await showCards();
    fireEvent.change(input, { target: { value: "1285" } });
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });

    await waitFor(() => expect(router.state.location.pathname).toBe("/"));
    expect(router.state.location.search).toEqual({ card: "o__r__1285__1" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("opens a ready card's issue in a new tab and stays where it is", async () => {
    daemon();
    const opened = vi.fn();
    vi.stubGlobal("open", opened);
    const { input, router } = await showCards();
    fireEvent.change(input, { target: { value: "#1290" } });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(opened).toHaveBeenCalledWith("https://github.com/o/r/issues/1290", "_blank", "noopener,noreferrer");
    expect(router.state.location.pathname).toBe("/machines");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("does not make a task of a bare number that matches nothing", async () => {
    daemon();
    const { dialog, input, onCreate, router } = await showCards();
    fireEvent.change(input, { target: { value: " #4242 " } });

    expect(within(dialog).queryAllByRole("option")).toEqual([]);
    expect(within(dialog).getByText("No issue or pull request #4242 is on the Flow board.")).toBeDefined();
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onCreate).not.toHaveBeenCalled();
    expect(router.state.location.pathname).toBe("/machines");
    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
  });

  it("still offers a new task for words that match nothing", async () => {
    daemon();
    const { dialog, input } = await showCards();
    fireEvent.change(input, { target: { value: "4242 things" } });

    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("New task “4242 things”")]);
    expect(within(dialog).getByText(/Nothing matches “4242 things”/)).toBeDefined();
  });
});

describe("settled sessions in the palette", () => {
  const DAY = 24 * 60 * 60 * 1000;
  const talked = (owner: string, id: string, t: string, state: "idle" | "failed", since: number, extra: { name?: string; version?: number } = {}): AnyRecord => {
    const r = session(owner, id, "w1", t, state, { since, name: extra.name, version: extra.version });
    return { ...r, body: { ...r.body, conversation: `c-${id}` } } as AnyRecord;
  };
  const records = (since = Date.now() - 2 * DAY): AnyRecord[] => [
    sample(ME, 1),
    workspace(ME, "w1", "fix login"),
    terminal(ME, "t1", "w1", "running"),
    session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }),
    terminal(ME, "t5", "w1", "exited", { deleted: true }),
    talked(ME, "s5", "t5", "failed", since, { name: "auth spike" }),
  ];
  const view = (all: AnyRecord[], online = [ME], now = Date.now()) => fleet(all, settings(), {}, online, undefined, { now });

  async function palette(of: MachineView[], extra: { besideOnly?: boolean; current?: string } = {}) {
    const onBeside = vi.fn();
    const shown = await renderApp(
      <JumpPalette
        machines={of}
        open
        onOpenChange={vi.fn()}
        onCreate={vi.fn()}
        onBeside={onBeside}
        besideOnly={extra.besideOnly}
        current={extra.current ? { terminal: extra.current, title: "fix login / sonnet" } : undefined}
      />,
      extra.current ? `/terminals/${extra.current}` : "/",
    );
    const dialog = await screen.findByRole("dialog");
    return { ...shown, dialog, input: within(dialog).getByRole("combobox"), onBeside };
  }

  it("lists an ended session after the live ones with an empty query and on a search, by its name, model and age, never as Failed", async () => {
    daemon();
    const { dialog, input } = await palette(view(records()));
    const options = within(dialog).getAllByRole("option").map((o) => o.textContent ?? "");
    expect(options[0]).toMatch(/^fix login \/ sonnet/);
    expect(options[1]).toBe("auth spike · opus · ended 2d ago");
    expect(options[2]).toBe("New shell in fix login");
    expect(within(dialog).queryByText(/Failed/)).toBeNull();

    fireEvent.change(input, { target: { value: "auth" } });
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["auth spike · opus · ended 2d ago", "New task “auth”"]);
  });

  it("opens an ended session's page on Enter, and on Shift Enter too, without resuming it or opening it beside", async () => {
    const calls = daemon();
    const { router, input, onBeside } = await palette(view(records()), { current: "t1" });
    fireEvent.change(input, { target: { value: "auth" } });
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });

    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t5"));
    expect(onBeside).not.toHaveBeenCalled();
    expect(calls.reads.filter((r) => r.method === "POST")).toEqual([]);
  });

  it("offers no ended session for Open beside", async () => {
    daemon();
    const { dialog } = await palette(view(records()), { besideOnly: true, current: "t1" });
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).not.toContainEqual(expect.stringMatching(/auth spike/));
  });

  it("says an ended session's owner is unreachable", async () => {
    daemon();
    const { dialog } = await palette(view(records(), []));
    expect(within(dialog).getByRole("option", { name: /auth spike/ }).textContent).toBe("auth spike · opus · ended 2d agoUnreachable");
  });

  it("drops an ended session from a palette left open across its 7-day deadline, with no other event", async () => {
    daemon();
    const all = records(Date.now() - 7 * DAY + 300);
    function Open() {
      const now = useSettledNow(all);
      return <JumpPalette machines={view(all, [ME], now)} open onOpenChange={vi.fn()} onCreate={vi.fn()} />;
    }
    await renderApp(<Open />);
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("option", { name: /auth spike/ })).toBeDefined();
    await waitFor(() => expect(within(dialog).queryByRole("option", { name: /auth spike/ })).toBeNull(), { timeout: 2000 });
  });
});
