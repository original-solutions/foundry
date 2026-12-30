import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiError, searchIssues, type AnyRecord, type FoundIssue, type IssueSearch } from "./api";
import type { FlowBoard, FlowCard } from "./flow/place";
import { fleet, withFactory, type MachineView } from "./fleet";
import { useSettledNow } from "./FleetView";
import { JumpPalette } from "./JumpPalette";
import { settingsToFind } from "./settingSpots";
import { TerminalActions } from "./TerminalMenu";
import { factoryStatus, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

const machines = fleet(
  [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }), terminal(ME, "t2", "w1", "running")],
  settings(),
  {},
  [ME],
);

vi.mock("./api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./api")>()),
  searchIssues: vi.fn(),
}));

const searched = vi.mocked(searchIssues);

const listed = (dialog: HTMLElement) => within(within(dialog).getByRole("listbox"));

const daemon = () => fakeDaemon({ "/api/machine": () => json(200, { id: ME }) });

beforeEach(() => {
  searched.mockReset();
  searched.mockResolvedValue({ items: [], skipped: [] });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function show(current?: string, shown: MachineView[] = machines) {
  const onCreate = vi.fn();
  const onChanges = vi.fn();
  function Shown() {
    const [open, setOpen] = useState(true);
    return (
      <TerminalActions current={current} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={onChanges} onFind={vi.fn()} onNewSession={vi.fn()}>
        <JumpPalette machines={shown} open={open} onOpenChange={setOpen} onCreate={onCreate} current={current ? { terminal: current, title: "fix login / sonnet" } : undefined} />
      </TerminalActions>
    );
  }
  await renderApp(withFleet(<Shown />, { machines: shown }), current ? `/terminals/${current}` : "/");
  const dialog = await screen.findByRole("dialog", { name: "Jump to" });
  return { dialog, input: within(dialog).getByRole("combobox"), onCreate, onChanges };
}

describe("JumpPalette", () => {
  it.each([
    ["with a terminal open behind it", "t1", 1],
    ["on the board, with no terminal behind it", undefined, 0],
  ])("names ⇧↵ open beside at its foot only while a terminal is open behind it: %s", async (_, current, hints) => {
    daemon();
    await renderApp(
      withFleet(
        <TerminalActions current={current} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={vi.fn()} onBeside={vi.fn()} current={current ? { terminal: current, title: "fix login / sonnet" } : undefined} />
        </TerminalActions>,
        { machines },
      ),
      current ? `/terminals/${current}` : "/",
    );
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    expect(within(dialog).queryAllByText("⇧↵ open beside")).toHaveLength(hints);
    expect(within(dialog).getByText(/^(⌘↵|Ctrl ↵) new task$/)).toBeDefined();
  });

  it("acts on a pick from the palette: Tab lists what can be done with it, typing narrows the list and Enter does it", async () => {
    daemon();
    const { dialog, input, onChanges } = await show("t1");
    fireEvent.change(input, { target: { value: "login shell" } });
    fireEvent.keyDown(input, { key: "Tab" });

    expect(within(dialog).getByRole("listbox", { name: "Actions for fix login / shell" })).toBeDefined();
    expect(input.getAttribute("aria-label")).toBe("Actions for fix login / shell");
    expect(within(dialog).getByRole("button", { name: "Back to the list (Esc)" })).toBeDefined();
    expect((input as HTMLInputElement).value).toBe("");
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Open",
      "Open beside",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "End shell…",
      "Archive fix login…",
    ]);

    fireEvent.change(input, { target: { value: "chan" } });
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["Changes in fix login"]);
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

    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("New task “zzz nothing”")]);
    fireEvent.keyDown(input, { key: "Enter" });

    expect(onCreate).toHaveBeenCalledWith("zzz nothing");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("keeps the keyboard in the box when a row's actions button or the back button is pressed with the mouse", async () => {
    daemon();
    const { dialog } = await show();
    const input = within(dialog).getByRole("combobox");
    const dots = within(dialog).getByRole("button", { name: "Actions for fix login / sonnet" });
    expect(fireEvent.mouseDown(dots)).toBe(false);
    fireEvent.click(dots);
    const back = within(dialog).getByRole("button", { name: "Back to the list (Esc)" });
    expect(fireEvent.mouseDown(back)).toBe(false);
    fireEvent.click(back);
    expect(within(dialog).getByRole("combobox")).toBe(input);
  });

  it("opens a row's actions from its button, where a session offers its steps and ending it asks first", async () => {
    const { calls } = daemon();
    const { dialog } = await show();
    fireEvent.click(within(dialog).getByRole("button", { name: "Actions for fix login / sonnet" }));

    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([
      "Open",
      "Steps",
      "Rename",
      "Changes in fix login",
      "New session in fix login",
      "New shell in fix login",
      "End sonnet…",
      "Archive fix login…",
    ]);
    fireEvent.click(listed(dialog).getByRole("option", { name: "End sonnet…" }));

    const ask = await screen.findByRole("dialog", { name: "End sonnet?" });
    expect(ask.textContent).toMatch(/middle of a turn/);
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
    expect(calls).toEqual([]);
  });
});

describe("live terminals by what they need", () => {
  const mixed = fleet(
    [
      sample(ME, 1),
      workspace(ME, "w1", "quiet one"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "idle"),
      workspace(ME, "w2", "busy one"),
      terminal(ME, "t2", "w2", "running"),
      session(ME, "s2", "w2", "t2", "working"),
      workspace(ME, "w3", "asking one"),
      terminal(ME, "t3", "w3", "running"),
      session(ME, "s3", "w3", "t3", "waiting_for_you"),
      terminal(ME, "t4", "w3", "running"),
    ],
    settings(),
    {},
    [ME],
  );

  const heads = (dialog: HTMLElement) => Array.from(dialog.querySelectorAll("#jump-list > [role=presentation]")).map((h) => h.textContent);

  it("heads them Needs you, Working and Idle with how many pieces of work each holds, and picks the first that needs you", async () => {
    daemon();
    const { dialog, input } = await show(undefined, mixed);
    expect(heads(dialog)).toEqual(["Needs you1", "Working1", "Idle1", "New shell"]);
    expect(input.getAttribute("aria-activedescendant")).toBe("jump-t3");
  });

  it("lists a workspace's other terminals under its first, each by its own name and still an option named by its whole path", async () => {
    daemon();
    const { dialog, input } = await show(undefined, mixed);
    const options = listed(dialog).getAllByRole("option");
    expect(options.slice(0, 2).map((o) => o.id)).toEqual(["jump-t3", "jump-t4"]);
    const shell = listed(dialog).getByRole("option", { name: /^asking one \/ shell/ });
    expect(shell.querySelector("[data-under]")?.textContent).toBe("shell");
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(input.getAttribute("aria-activedescendant")).toBe("jump-t4");
  });

  it("keeps the heads once something is typed and counts only what matches", async () => {
    daemon();
    const { dialog, input } = await show(undefined, mixed);
    fireEvent.change(input, { target: { value: "one opus" } });
    expect(heads(dialog)).toEqual(["Needs you1", "Working1", "Idle1"]);
  });

  it("lists what shows the typed words first, and what only its project holds under Other matches with its count, in a quiet head", async () => {
    daemon();
    const named = fleet(
      [sample(ME, 1), workspace(ME, "w1", "asking one"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "waiting_for_you"), workspace(ME, "w2", "demo copy"), terminal(ME, "t2", "w2", "running"), session(ME, "s2", "w2", "t2", "idle")],
      settings(),
      {},
      [ME],
    );
    const { dialog, input } = await show(undefined, named);
    fireEvent.change(input, { target: { value: "demo" } });
    expect(heads(dialog)).toEqual(["Idle1", "New shell", "Other matches2"]);
    expect(listed(dialog).getAllByRole("option").map((o) => o.id)).toEqual(["jump-t2", "jump-new-shell:w2", "jump-t1", "jump-new-shell:w1", "jump-new-workspace"]);
    const other = Array.from(dialog.querySelectorAll("#jump-list > [role=presentation]")).at(-1)!;
    expect(other.className).toContain("text-neutral-500");
  });
});

describe("why a row is listed", () => {
  const marked = (option: HTMLElement) => Array.from(option.querySelectorAll("mark")).map((m) => m.textContent);

  it("marks the typed words where the row shows them, and names no tag", async () => {
    daemon();
    const { dialog, input } = await show();
    fireEvent.change(input, { target: { value: "login sonnet" } });
    const option = listed(dialog).getByRole("option", { name: /^fix login \/ sonnet/ });
    expect(marked(option)).toEqual(["login", "sonnet"]);
    expect(within(option).queryByText("project")).toBeNull();
  });

  it("names the project, branch or machine a row was found by when the row does not show the word, once per piece of work", async () => {
    daemon();
    const { dialog, input } = await show();
    fireEvent.change(input, { target: { value: "demo" } });
    const session = listed(dialog).getByRole("option", { name: /^fix login \/ sonnet/ });
    expect(session.textContent).toContain("project demo");
    expect(marked(session)).toEqual(["demo"]);
    const shell = listed(dialog).getByRole("option", { name: /^fix login \/ shell/ });
    expect(shell.querySelector("[data-under]")?.textContent).toBe("shell");
    expect(within(shell).queryByText("project")).toBeNull();
    expect(listed(dialog).getByRole("option", { name: /^New shell in fix login/ }).textContent).toContain("project demo");
  });

  it("shows rows as before while nothing is typed", async () => {
    daemon();
    const { dialog } = await show();
    expect(dialog.querySelectorAll("mark")).toHaveLength(0);
  });
});

describe("the palette's short list before anything is typed", () => {
  const many = fleet(
    [
      sample(ME, 1),
      workspace(ME, "w0", "asking one"),
      terminal(ME, "t0", "w0", "running"),
      session(ME, "s0", "w0", "t0", "waiting_for_you"),
      ...[1, 2, 3, 4, 5, 6].flatMap((n) => [workspace(ME, `w${n}`, `quiet ${n}`), terminal(ME, `t${n}`, `w${n}`, "running"), session(ME, `s${n}`, `w${n}`, `t${n}`, "idle")]),
    ],
    settings(),
    {},
    [ME],
  );
  const titles = (dialog: HTMLElement) => listed(dialog).getAllByRole("option").map((o) => o.textContent);

  it("lists three pieces of work under Idle and a row that shows the other three, counting all six in the head", async () => {
    daemon();
    const { dialog, input } = await show(undefined, many);
    expect(Array.from(dialog.querySelectorAll("#jump-list > [role=presentation]")).map((h) => h.textContent)).toEqual(["Needs you1", "Idle6", "New shell"]);
    expect(listed(dialog).getByRole("option", { name: "Show 3 more under Idle" })).toBeDefined();
    expect(listed(dialog).getByRole("option", { name: "New shell in …, pick one of 7" })).toBeDefined();
    expect(titles(dialog)).not.toContainEqual(expect.stringMatching(/^quiet 4/));
    expect(input.getAttribute("aria-activedescendant")).toBe("jump-t0");

    for (let i = 0; i < 4; i++) fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(input.getAttribute("aria-activedescendant")).toBe("jump-more:Idle");
    fireEvent.keyDown(input, { key: "Enter" });

    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
    expect(listed(dialog).queryByRole("option", { name: /^Show 3 more/ })).toBeNull();
    expect(input.getAttribute("aria-activedescendant")).toBe("jump-t4");
    expect(titles(dialog).filter((t) => t?.startsWith("quiet"))).toHaveLength(6);
  });

  it("shows a part whole on a click on its row, and lists everything that matches once something is typed", async () => {
    daemon();
    const { dialog, input } = await show(undefined, many);
    fireEvent.click(listed(dialog).getByRole("option", { name: "Show 3 more under Idle" }));
    expect(titles(dialog).filter((t) => t?.startsWith("quiet"))).toHaveLength(6);

    fireEvent.change(input, { target: { value: "quiet" } });
    expect(listed(dialog).queryByRole("option", { name: /^Show / })).toBeNull();
    expect(listed(dialog).queryByRole("option", { name: /pick one of/ })).toBeNull();
    expect(titles(dialog).filter((t) => t?.startsWith("quiet"))).toHaveLength(6);
    expect(titles(dialog).filter((t) => t?.startsWith("New shell in quiet"))).toHaveLength(6);
  });
});

describe("alike actions folded into one row before anything is typed", () => {
  const many = fleet(
    [sample(ME, 1), ...[1, 2, 3, 4].flatMap((n) => [workspace(ME, `w${n}`, `quiet ${n}`), terminal(ME, `t${n}`, `w${n}`, "running"), session(ME, `s${n}`, `w${n}`, `t${n}`, "idle")])],
    settings(),
    {},
    [ME],
  );
  const titles = (dialog: HTMLElement) => listed(dialog).getAllByRole("option").map((o) => o.textContent);

  it("lists every New shell row as one that names them, Enter lists them in place to narrow by typing, Enter opens one and Escape goes back", async () => {
    daemon();
    const { dialog, input } = await show(undefined, many);
    fireEvent.keyDown(input, { key: "5", altKey: true, code: "Digit5" });
    const folded = listed(dialog).getByRole("option", { name: "New shell in …, pick one of 4" });
    expect(folded.textContent).toContain("quiet 1, quiet 2, quiet 3, quiet 4");
    expect(titles(dialog).filter((t) => t?.startsWith("New shell in quiet"))).toHaveLength(0);

    while (input.getAttribute("aria-activedescendant") !== folded.id) fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter" });

    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
    expect(within(dialog).getByRole("listbox", { name: "New shell in …" })).toBeDefined();
    expect(input.getAttribute("aria-label")).toBe("New shell in …");
    expect(within(dialog).getByRole("button", { name: "Back to the list (Esc)" })).toBeDefined();
    expect(within(dialog).queryByRole("group", { name: "Show" })).toBeNull();
    expect(titles(dialog)).toEqual(["New shell in quiet 1", "New shell in quiet 2", "New shell in quiet 3", "New shell in quiet 4"]);
    expect(listed(dialog).getAllByRole("option").map((o) => o.querySelector("[data-family]")?.textContent)).toEqual(["New shell in", "New shell in", "New shell in", "New shell in"]);

    fireEvent.change(input, { target: { value: "3" } });
    expect(titles(dialog)).toEqual(["New shell in quiet 3"]);
    fireEvent.change(input, { target: { value: "zzz" } });
    expect(within(dialog).getByText("Nothing in New shell in … matches “zzz”. ⌫ goes back.")).toBeDefined();
    fireEvent.change(input, { target: { value: "" } });

    fireEvent.keyDown(input, { key: "Escape" });
    expect(screen.getByRole("dialog", { name: "Jump to" })).toBe(dialog);
    expect(input.getAttribute("aria-activedescendant")).toBe(folded.id);
    expect(within(dialog).getByRole("listbox", { name: "Sessions, shells, views and actions" })).toBeDefined();

    const again = listed(dialog).getByRole("option", { name: "New shell in …, pick one of 4" });
    expect(fireEvent.mouseDown(again)).toBe(false);
    fireEvent.click(again);
    fireEvent.keyDown(input, { key: "Backspace" });
    expect(within(dialog).getByRole("listbox", { name: "Sessions, shells, views and actions" })).toBeDefined();
  });

  it("starts a shell in the workspace picked from the folded row", async () => {
    const { calls } = fakeDaemon({ "/api/machine": () => json(200, { id: ME }) }, json(201, { id: "t9" }));
    const { dialog, input } = await show(undefined, many);
    fireEvent.click(listed(dialog).getByRole("option", { name: "New shell in …, pick one of 4" }));
    fireEvent.change(input, { target: { value: "quiet 2" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(calls.map((c) => [c.method, c.url])).toEqual([["POST", "/api/workspaces/w2/shells"]]));
  });

  it("lists every New shell row as before while the palette opens beside", async () => {
    daemon();
    function Beside() {
      return (
        <TerminalActions current="t1" onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <JumpPalette machines={many} open onOpenChange={() => {}} onCreate={vi.fn()} current={{ terminal: "t1", title: "quiet 1 / opus" }} besideOnly onBeside={vi.fn()} />
        </TerminalActions>
      );
    }
    await renderApp(withFleet(<Beside />, { machines: many }), "/terminals/t1");
    const dialog = await screen.findByRole("dialog", { name: "Open beside quiet 1 / opus" });
    expect(titles(dialog).filter((t) => t?.startsWith("New shell in quiet"))).toHaveLength(4);
    expect(listed(dialog).queryByRole("option", { name: /pick one of/ })).toBeNull();
  });
});

describe("a workspace with nothing open in the palette", () => {
  const quiet = fleet(
    [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), workspace(ME, "w2", "quiet one")],
    settings(),
    {},
    [ME],
  );

  it("offers Archive for it, asking first, once its name or the start of archive is typed, never with an empty query or for a workspace with a terminal row", async () => {
    daemon();
    const { dialog, input } = await show(undefined, quiet);
    expect(listed(dialog).queryByRole("option", { name: /^Archive/ })).toBeNull();

    fireEvent.change(input, { target: { value: "archive" } });
    expect(listed(dialog).getAllByRole("option", { name: /^Archive/ }).map((o) => o.textContent)).toEqual(["Archive quiet one…"]);

    fireEvent.change(input, { target: { value: "arch quiet" } });
    expect(listed(dialog).getAllByRole("option", { name: /^Archive/ }).map((o) => o.textContent)).toEqual(["Archive quiet one…"]);

    fireEvent.change(input, { target: { value: "quiet" } });
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["New shell in quiet one", "Archive quiet one…", "New task “quiet”"]);
  });

  it.each(["hive", "chive", "rc", "archived"])("offers no Archive row for %s, which only sits inside the word or runs past it", async (typed) => {
    daemon();
    const { dialog, input } = await show(undefined, quiet);
    fireEvent.change(input, { target: { value: typed } });

    expect(listed(dialog).queryByRole("option", { name: /^Archive/ })).toBeNull();
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([`New task “${typed}”`]);
  });

  it.each(["archive", "archive quiet"])("asks before it archives on Enter for %s, and posts only once Archive is pressed", async (typed) => {
    const { calls } = fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] }) }, new Response(null, { status: 204 }));
    const { dialog, input } = await show(undefined, quiet);
    fireEvent.change(input, { target: { value: typed } });
    fireEvent.keyDown(input, { key: "Enter" });

    const asked = await screen.findByRole("dialog", { name: "Archive quiet one?" });
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
    expect(dialog.isConnected).toBe(false);
    expect(calls).toEqual([]);

    fireEvent.click(within(asked).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(calls).toEqual([{ url: "/api/workspaces/w2/archive", method: "POST", body: { force: false } }]));
    expect((await screen.findByRole("status")).textContent).toMatch(/Archived quiet one.*quiet-one.*kept/);
  });

  it("offers no Archive row while it opens beside", async () => {
    daemon();
    function Beside() {
      return (
        <TerminalActions current="t1" onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <JumpPalette machines={quiet} open onOpenChange={() => {}} onCreate={vi.fn()} current={{ terminal: "t1", title: "fix login / shell" }} besideOnly onBeside={vi.fn()} />
        </TerminalActions>
      );
    }
    await renderApp(withFleet(<Beside />, { machines: quiet }), "/terminals/t1");
    const dialog = await screen.findByRole("dialog", { name: "Open beside fix login / shell" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "archive" } });

    expect(listed(dialog).queryByRole("option", { name: /^Archive/ })).toBeNull();
  });

  it("offers no Archive row where nothing can act on a workspace", async () => {
    daemon();
    await renderApp(<JumpPalette machines={quiet} open onOpenChange={() => {}} onCreate={vi.fn()} />);
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "archive" } });

    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["New task “archive”"]);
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
    expect(listed(dialog).queryByRole("option", { name: /#1285/ })).toBeNull();

    fireEvent.change(input, { target: { value: "#1285" } });
    expect(within(dialog).getByText("Issues and pull requests")).toBeDefined();
    const option = listed(dialog).getAllByRole("option")[0];
    expect(option.textContent).toContain("#1285 jump to an issue");
    expect(option.textContent).toContain("demo · Building · PR #1300");
  });

  it("reads a factory run's session by its issue and title, with its workspace and name under them, and acts on it by that name", async () => {
    daemon();
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1759-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "working")];
    const statuses = factoryStatus("p1", { o__r__1759__1: ["w1"] });
    statuses.p1.runs[0] = { ...statuses.p1.runs[0], title: "fix: the cart total drops the discount" };
    const { dialog } = await show(undefined, withFactory(fleet(records, settings(), {}, [ME]), statuses));
    const option = listed(dialog).getByRole("option", { name: /^#1759 fix: the cart total drops the discount/ });
    expect(within(option).getByText("#1759")).toBeDefined();
    expect(within(option).getByText("fac/1759-1 / opus")).toBeDefined();
    expect(within(option).getByRole("button", { name: "Actions for fac/1759-1 / opus" })).toBeDefined();
  });

  it("lists a card once, as an indented Flow card option under its work's terminals, with no Issues heading or state of its own", async () => {
    daemon();
    const at = machines[0];
    const worked = card({ key: "w1", kind: "manual", column: "merge", prUrl: "https://github.com/o/r/pull/77", title: "fix login", workspaces: [{ workspace: at.workspaces[0], machine: at }], lead: { kind: "session", terminal: "t1", session: "s1", state: "working", workspace: "w1" } });
    const onBoard: FlowBoard = { columns: { need: [], next: [], building: [], gate: [], merge: [worked] }, offBoard: [] };
    const { router } = await renderApp(<JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={vi.fn()} board={onBoard} headings={headings} projects={[{ id: "p1", name: "demo", repo: "https://github.com/o/r" }]} />, "/machines");
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    fireEvent.change(input, { target: { value: "login" } });

    const options = listed(dialog).getAllByRole("option");
    expect(options.map((o) => o.textContent?.replace(/\s+/g, " ").trim())).toEqual([
      expect.stringMatching(/^fix login \/ sonnet/),
      expect.stringMatching(/^fix login \/ shell/),
      "#77 fix login, Flow card · demo · Ready for merge",
      "New shell in fix login",
      expect.stringMatching(/^New task/),
    ]);
    expect(within(dialog).queryByText("Issues and pull requests")).toBeNull();
    expect(within(options[2]).queryByText("Working")).toBeNull();
    expect(listed(dialog).getByRole("option", { name: /^#77 fix login, Flow card/ })).toBe(options[2]);

    fireEvent.click(options[2]);
    await waitFor(() => expect(router.state.location.search).toEqual({ card: "w1" }));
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

  it("still offers a new task for words that match nothing, once GitHub has nothing either", async () => {
    daemon();
    const { dialog, input } = await showCards();
    fireEvent.change(input, { target: { value: "4242 things" } });

    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual([expect.stringContaining("New task “4242 things”")]);
    expect(await within(dialog).findByText(/Nothing matches “4242 things”/)).toBeDefined();
  });

  it("cuts a very long query short in the line that says nothing matches, and wraps that line inside the palette", async () => {
    daemon();
    const { dialog, input } = await showCards();
    fireEvent.change(input, { target: { value: "z".repeat(2000) } });

    const line = await within(dialog).findByText(/^Nothing matches/);
    expect(line.textContent).toBe(`Nothing matches “${"z".repeat(60)}…”. ↵ makes it a task for Claude.`);
    expect(line.className.split(" ")).toContain("break-words");
  });
  const shows = (dialog: HTMLElement) => within(within(dialog).getByRole("group", { name: "Show" })).getAllByRole("button");
  const pressed = (dialog: HTMLElement) => shows(dialog).filter((b) => b.getAttribute("aria-pressed") === "true").map((b) => b.textContent);

  it("narrows the list to one part from the Show row, by a click or Alt and its number, with how many each part holds", async () => {
    daemon();
    const { dialog, input } = await showCards();
    expect(shows(dialog).map((b) => b.textContent)).toEqual(["All", "Sessions 2", "Ended 0", "Issues 2", "Actions 1"]);
    expect(pressed(dialog)).toEqual(["All"]);
    expect(within(dialog).queryByRole("combobox", { name: "Project" })).toBeNull();

    fireEvent.click(within(dialog).getByRole("button", { name: "Sessions 2" }));
    expect(pressed(dialog)).toEqual(["Sessions 2"]);
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent?.split(" / ")[0])).toEqual(["fix login", "fix login"]);
    expect(input.getAttribute("aria-activedescendant")).toBe("jump-t1");

    fireEvent.keyDown(input, { key: "¢", code: "Digit4", altKey: true });
    expect(pressed(dialog)).toEqual(["Issues 2"]);
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent?.split(" ")[0])).toEqual(["#1290", "#1285"]);
    expect(within(dialog).getByRole("combobox", { name: "Project" })).toBeDefined();

    fireEvent.change(input, { target: { value: "login" } });
    expect(shows(dialog).map((b) => b.textContent)).toEqual(["All", "Sessions 2", "Ended 0", "Issues 0", "Actions 1"]);
    fireEvent.keyDown(input, { key: "¡", code: "Digit1", altKey: true });
    expect(pressed(dialog)).toEqual(["All"]);
    expect((input as HTMLInputElement).value).toBe("login");
  });

  it("leaves AltGr and a digit to type its character, such as # on a French keyboard, and picks no part", async () => {
    daemon();
    const { dialog, input } = await showCards();
    expect(fireEvent.keyDown(input, { key: "#", code: "Digit3", altKey: true, ctrlKey: true })).toBe(true);
    expect(fireEvent.keyDown(input, { key: "{", code: "Digit4", altKey: true, ctrlKey: true })).toBe(true);
    expect(fireEvent.keyDown(input, { key: "@", code: "Digit2", modifierAltGraph: true, altKey: true } as KeyboardEventInit)).toBe(true);
    expect(fireEvent.keyDown(input, { key: "3", code: "Digit3", altKey: true, metaKey: true })).toBe(true);
    expect(pressed(dialog)).toEqual(["All"]);
  });

  it("says nothing is under a part that holds no match, and Enter still makes a task of the words", async () => {
    daemon();
    const { dialog, input, onCreate } = await showCards();
    fireEvent.click(within(dialog).getByRole("button", { name: "Ended 0" }));
    expect(within(dialog).getByText("Nothing under Ended.")).toBeDefined();

    fireEvent.change(input, { target: { value: "login" } });
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["New task “login”"]);
    expect(within(dialog).getByText("Nothing under Ended matches “login”. ↵ makes it a task for Claude.")).toBeDefined();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onCreate).toHaveBeenCalledWith("login");
  });

  it("keeps no Show row while it lists a terminal's actions", async () => {
    daemon();
    const { dialog, input } = await show("t1");
    fireEvent.change(input, { target: { value: "login shell" } });
    fireEvent.keyDown(input, { key: "Tab" });
    expect(within(dialog).queryByRole("group", { name: "Show" })).toBeNull();
    fireEvent.keyDown(input, { key: "Escape" });
    expect(within(dialog).getByRole("group", { name: "Show" })).toBeDefined();
  });
});

describe("GitHub search in the palette", () => {
  const projects = [
    { id: "p1", name: "demo", repo: "https://github.com/o/r" },
    { id: "p2", name: "other", repo: "https://github.com/o/s" },
  ];
  const card: FlowCard = { key: "o__r__1285__1", kind: "run", column: "building", project: "p1", title: "jump to an issue", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, issue: 1285, issueUrl: "https://github.com/o/r/issues/1285" };
  const board: FlowBoard = { columns: { need: [], next: [], building: [card], gate: [], merge: [] }, offBoard: [] };
  const headings = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };
  const merged: FoundIssue = { project: "p1", number: 1485, title: "the palette finds merged work", url: "https://github.com/o/r/pull/1485", kind: "pull_request", state: "merged" };

  function later<T>() {
    let settle!: { answer: (value: T) => void; fail: (error: unknown) => void };
    const promise = new Promise<T>((answer, fail) => {
      settle = { answer, fail };
    });
    return { promise, ...settle };
  }

  async function palette(extra: { besideOnly?: boolean; current?: string } = {}) {
    const onCreate = vi.fn();
    const onNewTask = vi.fn();
    const setOpen: { to?: (open: boolean) => void } = {};
    function Shown() {
      const [open, set] = useState(true);
      setOpen.to = set;
      return (
        <TerminalActions current={extra.current} onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()} onNewTask={onNewTask}>
          <JumpPalette
            machines={machines}
            open={open}
            onOpenChange={set}
            onCreate={onCreate}
            onBeside={vi.fn()}
            besideOnly={extra.besideOnly}
            current={extra.current ? { terminal: extra.current, title: "fix login / sonnet" } : undefined}
            board={board}
            headings={headings}
            projects={projects}
          />
        </TerminalActions>
      );
    }
    const { router } = await renderApp(withFleet(<Shown />, { machines }), extra.current ? `/terminals/${extra.current}` : "/machines");
    const dialog = await screen.findByRole("dialog");
    await act(() => new Promise((done) => setTimeout(done, 50)));
    vi.useFakeTimers();
    const type = (value: string) => fireEvent.change(screen.getByRole("dialog").querySelector("input")!, { target: { value } });
    const wait = async (ms: number) => {
      await act(() => vi.advanceTimersByTimeAsync(ms));
      for (let tick = 0; tick < 3; tick++) await act(() => vi.advanceTimersByTimeAsync(0));
    };
    const reopen = async () => {
      act(() => setOpen.to?.(false));
      await wait(0);
      act(() => setOpen.to?.(true));
      await wait(0);
    };
    return { dialog, input: within(dialog).getByRole("combobox"), onCreate, onNewTask, router, type, wait, reopen };
  }

  const options = (dialog: HTMLElement) => listed(dialog).queryAllByRole("option").map((o) => o.textContent ?? "");

  it("calls nothing for an empty query or one character", async () => {
    daemon();
    const { dialog, type, wait } = await palette();
    await wait(1000);
    type("a");
    await wait(1000);
    type("");
    await wait(1000);
    expect(searched).not.toHaveBeenCalled();
    expect(within(dialog).queryByRole("status")).toBeNull();
  });

  it("calls nothing while it opens beside or lists a terminal's actions", async () => {
    daemon();
    const beside = await palette({ besideOnly: true, current: "t1" });
    beside.type("login");
    await beside.wait(1000);
    expect(searched).not.toHaveBeenCalled();
    expect(within(beside.dialog).queryByRole("combobox", { name: "Project" })).toBeNull();
  });

  it("calls nothing in a terminal's actions", async () => {
    daemon();
    const { dialog, input, type, wait } = await palette({ current: "t1" });
    type("login shell");
    fireEvent.keyDown(input, { key: "Tab" });
    type("ch");
    await wait(1000);
    expect(within(dialog).getByRole("listbox", { name: /^Actions for/ })).toBeDefined();
    expect(within(dialog).queryByRole("combobox", { name: "Project" })).toBeNull();
    expect(searched).not.toHaveBeenCalled();
  });

  it("calls once, 300 ms after typing stops, with the query alone", async () => {
    daemon();
    const { type, wait } = await palette();
    type("pal");
    await wait(200);
    type("palette");
    await wait(299);
    expect(searched).not.toHaveBeenCalled();
    await wait(1);
    expect(searched).toHaveBeenCalledTimes(1);
    expect(searched.mock.calls[0][0]).toEqual({ q: "palette" });
  });

  it("calls for a single digit, as it is a number", async () => {
    daemon();
    const { type, wait } = await palette();
    type("7");
    await wait(300);
    expect(searched.mock.calls.map((c) => c[0])).toEqual([{ q: "7" }]);
  });

  const showOnly = (dialog: HTMLElement, name: string) => fireEvent.click(within(within(dialog).getByRole("group", { name: "Show" })).getByRole("button", { name: new RegExp(`^${name}`) }));

  it("shows a Project and a State filter only under Issues, sends what is set there, and starts over on reopen", async () => {
    daemon();
    const { dialog, type, wait, reopen } = await palette();
    type("palette");
    expect(within(dialog).queryByRole("combobox", { name: "Project" })).toBeNull();
    expect(within(dialog).queryByRole("group", { name: "State" })).toBeNull();

    showOnly(dialog, "Issues");
    const project = within(dialog).getByRole("combobox", { name: "Project" }) as HTMLSelectElement;
    expect(within(project).getAllByRole("option").map((o) => o.textContent)).toEqual(["All projects", "demo", "other"]);
    expect(project.value).toBe("");
    const state = within(dialog).getByRole("group", { name: "State" });
    expect(within(state).getAllByRole("button").map((b) => [b.textContent, b.getAttribute("aria-pressed")])).toEqual([
      ["Any", "true"],
      ["Open", "false"],
      ["Closed", "false"],
      ["Merged", "false"],
    ]);
    expect(within(state).getByRole("button", { name: "Any" }).className).toContain("bg-neutral-800 text-neutral-50");

    fireEvent.change(project, { target: { value: "p2" } });
    fireEvent.click(within(state).getByRole("button", { name: "Closed" }));
    expect(within(state).getAllByRole("button").filter((b) => b.getAttribute("aria-pressed") === "true").map((b) => b.textContent)).toEqual(["Closed"]);
    await wait(300);
    expect(searched.mock.calls.map((c) => c[0])).toEqual([{ q: "palette", project: "p2", state: "closed" }]);

    await reopen();
    type("palette");
    const again = screen.getByRole("dialog");
    expect(within(within(again).getByRole("group", { name: "Show" })).getByRole("button", { name: "All" }).getAttribute("aria-pressed")).toBe("true");
    showOnly(again, "Issues");
    expect((within(again).getByRole("combobox", { name: "Project" }) as HTMLSelectElement).value).toBe("");
    expect(within(within(again).getByRole("group", { name: "State" })).getByRole("button", { name: "Any" }).getAttribute("aria-pressed")).toBe("true");
  });

  it("narrows card rows by the filters under Issues, and leaves them and the search alone under All", async () => {
    daemon();
    const { dialog, type, wait } = await palette();
    type("1285");
    showOnly(dialog, "Issues");
    expect(options(dialog)[0]).toContain("#1285 jump to an issue");
    fireEvent.click(within(within(dialog).getByRole("group", { name: "State" })).getByRole("button", { name: "Merged" }));
    expect(options(dialog).some((o) => o.includes("#1285 jump to an issue"))).toBe(false);
    fireEvent.click(within(within(dialog).getByRole("group", { name: "State" })).getByRole("button", { name: "Open" }));
    expect(options(dialog)[0]).toContain("#1285 jump to an issue");
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Project" }), { target: { value: "p2" } });
    expect(options(dialog).some((o) => o.includes("#1285 jump to an issue"))).toBe(false);

    type("login");
    await wait(300);
    expect(searched.mock.calls.at(-1)?.[0]).toEqual({ q: "login", project: "p2", state: "open" });

    showOnly(dialog, "All");
    type("1285");
    expect(options(dialog)[0]).toContain("#1285 jump to an issue");
    type("login");
    expect(options(dialog).some((o) => o.startsWith("fix login / sonnet"))).toBe(true);
    await wait(300);
    expect(searched.mock.calls.at(-1)?.[0]).toEqual({ q: "login" });
  });

  it("lists what GitHub found under On GitHub, an item the Flow board works on as its card, and opens a pick in a new tab", async () => {
    daemon();
    const opened = vi.fn();
    vi.stubGlobal("open", opened);
    searched.mockResolvedValue({ items: [{ ...merged, number: 1285, kind: "issue", state: "open", url: "https://github.com/o/r/issues/1285" }, merged], skipped: [] });
    const { dialog, input, type, wait, router } = await palette();
    type("palette");
    await wait(300);

    expect(within(dialog).getByText("On GitHub")).toBeDefined();
    expect(options(dialog)).toEqual([
      "#1285 jump to an issuedemo · Building",
      "#1485 the palette finds merged workdemo · Pull request · Merged",
      expect.stringContaining("New task “palette”"),
    ]);
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });

    expect(opened).toHaveBeenCalledWith("https://github.com/o/r/pull/1485", "_blank", "noopener,noreferrer");
    expect(router.state.location.pathname).toBe("/machines");
    await wait(0);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("lists what can be done with a GitHub row on Tab, a Claude session or a shell for it and its link, and goes back on Escape", async () => {
    daemon();
    const issue: FoundIssue = { project: "p1", number: 1286, title: "the palette finds an issue", url: "https://github.com/o/r/issues/1286", kind: "issue", state: "open" };
    searched.mockResolvedValue({ items: [issue, merged], skipped: [] });
    const { dialog, input, onNewTask, type, wait } = await palette();
    type("palette");
    await wait(300);
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Tab" });

    expect(within(dialog).getByRole("listbox", { name: "Actions for #1286 the palette finds an issue" })).toBeDefined();
    expect(within(dialog).getByRole("button", { name: "Back to the list (Esc)" }).textContent).toBe("#1286 the palette finds an issue");
    expect(options(dialog)).toEqual(["New Claude session for #1286", "New shell for #1286", "Open #1286 on GitHub", "Copy link to #1286"]);

    fireEvent.keyDown(input, { key: "Escape" });
    expect((input as HTMLInputElement).value).toBe("palette");
    fireEvent.click(within(dialog).getByRole("button", { name: "Actions for #1485 the palette finds merged work" }));
    expect(options(dialog)).toEqual(["Open PR #1485 on GitHub", "Copy link to PR #1485"]);

    fireEvent.keyDown(input, { key: "Escape" });
    fireEvent.keyDown(input, { key: "ArrowUp" });
    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onNewTask).toHaveBeenCalledWith({ project: "p1", task: "Issue #1286: https://github.com/o/r/issues/1286\n\n", name: "issue-1286" });
    await wait(0);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("lists what the card menu offers for a Flow card on Tab, without Stop", async () => {
    daemon();
    const { dialog, input, type } = await palette();
    type("1285");
    fireEvent.keyDown(input, { key: "Tab" });
    expect(within(dialog).getByRole("listbox", { name: "Actions for #1285 jump to an issue" })).toBeDefined();
    expect(options(dialog)).toEqual(["New Claude session for #1285", "New shell for #1285", "Open #1285 on GitHub", "Copy link to #1285"]);
  });

  it("leaves out an item a shown card has", async () => {
    daemon();
    searched.mockResolvedValue({ items: [{ ...merged, number: 1285, kind: "issue", state: "open" }, { ...merged, number: 1285, project: "p2", kind: "issue", state: "open" }], skipped: [] });
    const { dialog, type, wait } = await palette();
    type("1285");
    await wait(300);
    expect(options(dialog)).toEqual(["#1285 jump to an issuedemo · Building", "#1285 the palette finds merged workother · Issue · Open", expect.stringContaining("New task “1285”")]);
  });

  it("says it is searching while the call is out, and says why it could not", async () => {
    daemon();
    const call = later<IssueSearch>();
    searched.mockReturnValue(call.promise);
    const { dialog, type, wait } = await palette();
    type("palette");
    expect(within(dialog).getByRole("status").textContent).toBe("Searching GitHub…");
    await wait(300);
    expect(within(dialog).getByRole("status").textContent).toBe("Searching GitHub…");
    expect(within(dialog).queryByText(/Nothing matches/)).toBeNull();

    await act(async () => call.fail(new ApiError("GitHub is down")));
    await wait(0);
    expect(within(dialog).queryByRole("status")).toBeNull();
    expect(within(dialog).getByRole("alert").textContent).toBe("Could not search GitHub: GitHub is down.");
    expect(within(dialog).getByText("Nothing matches “palette”. ↵ makes it a task for Claude in demo.")).toBeDefined();
  });

  it("names the projects it did not search, in Settings order, with each reason in its title", async () => {
    daemon();
    searched.mockResolvedValue({
      items: [],
      skipped: [
        { project: "p2", reason: "no GitHub login" },
        { project: "gone", reason: "no repo" },
        { project: "p1", reason: "search limit spent" },
      ],
    });
    const { dialog, type, wait } = await palette();
    type("palette");
    await wait(300);
    const line = within(dialog).getByText("Not searched: demo, other.");
    expect(line.getAttribute("title")).toBe("demo: search limit spent\nother: no GitHub login");
  });

  it("says it searches GitHub for a bare number that matches nothing here, and offers no task while it does", async () => {
    daemon();
    searched.mockReturnValue(new Promise(() => {}));
    const { dialog, input, onCreate, router, type, wait } = await palette();
    type(" #4242 ");
    await wait(300);
    expect(options(dialog)).toEqual([]);
    expect(within(dialog).getByRole("status").textContent).toBe("Searching GitHub for #4242…");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onCreate).not.toHaveBeenCalled();
    expect(router.state.location.pathname).toBe("/machines");
    expect(screen.getByRole("dialog")).toBe(dialog);
  });

  it("says no project has a bare number GitHub did not find, or names the filtered project", async () => {
    daemon();
    const { dialog, input, onCreate, router, type, wait } = await palette();
    type("4242");
    await wait(300);
    expect(options(dialog)).toEqual([]);
    expect(within(dialog).getByText("No issue or pull request #4242 in any project.")).toBeDefined();
    showOnly(dialog, "Issues");
    fireEvent.change(within(dialog).getByRole("combobox", { name: "Project" }), { target: { value: "p2" } });
    await wait(300);
    expect(within(dialog).getByText("No issue or pull request #4242 in other.")).toBeDefined();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onCreate).not.toHaveBeenCalled();
    expect(router.state.location.pathname).toBe("/machines");
    expect(screen.getByRole("dialog")).toBe(dialog);
  });

  it("keeps the Flow board message for a bare number when no project was searched, and still names the ones it skipped", async () => {
    daemon();
    searched.mockResolvedValue({ items: [], skipped: [{ project: "p1", reason: "not a GitHub repo" }, { project: "p2", reason: "not a GitHub repo" }] });
    const { dialog, type, wait } = await palette();
    type("4242");
    await wait(300);
    expect(within(dialog).getByText("No issue or pull request #4242 is on the Flow board.")).toBeDefined();
    expect(within(dialog).queryByText(/in any project/)).toBeNull();
    expect(within(dialog).getByText("Not searched: demo, other.")).toBeDefined();
  });

  it("keeps today's Flow board message for a bare number above the alert when the call fails", async () => {
    daemon();
    searched.mockRejectedValue(new ApiError("GitHub is down"));
    const { dialog, input, onCreate, type, wait } = await palette();
    type("4242");
    await wait(300);
    expect(options(dialog)).toEqual([]);
    const board = within(dialog).getByText("No issue or pull request #4242 is on the Flow board.");
    const alert = within(dialog).getByRole("alert");
    expect(alert.textContent).toBe("Could not search GitHub: GitHub is down.");
    expect(board.compareDocumentPosition(alert) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onCreate).not.toHaveBeenCalled();
  });

  it("never shows an answer for a query that is no longer the one typed", async () => {
    daemon();
    const first = later<IssueSearch>();
    const second = later<IssueSearch>();
    searched.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const { dialog, type, wait } = await palette();
    type("palette");
    await wait(300);
    type("palette finds");
    await act(async () => first.answer({ items: [merged], skipped: [] }));
    await wait(0);
    expect(options(dialog).some((o) => o.includes("#1485"))).toBe(false);
    await wait(300);
    expect(options(dialog).some((o) => o.includes("#1485"))).toBe(false);
    await act(async () => second.answer({ items: [{ ...merged, number: 1489, title: "the second answer" }], skipped: [] }));
    await wait(0);
    expect(options(dialog)[0]).toBe("#1489 the second answerdemo · Pull request · Merged");
  });

  describe("a late answer and the highlighted row", () => {
    const highlighted = (dialog: HTMLElement) => listed(dialog).getAllByRole("option").find((o) => o.getAttribute("aria-selected") === "true")?.textContent ?? "";

    it("keeps New task highlighted when GitHub rows arrive above it, so Enter still creates the task", async () => {
      daemon();
      const opened = vi.fn();
      vi.stubGlobal("open", opened);
      const call = later<IssueSearch>();
      searched.mockReturnValue(call.promise);
      const { dialog, input, onCreate, type, wait } = await palette();
      type("palette");
      await wait(300);
      expect(highlighted(dialog)).toContain("New task “palette”");

      await act(async () => call.answer({ items: [merged], skipped: [] }));
      await wait(0);
      expect(options(dialog)[0]).toContain("#1485");
      expect(highlighted(dialog)).toContain("New task “palette”");
      fireEvent.keyDown(input, { key: "Enter" });

      expect(onCreate).toHaveBeenCalledWith("palette", "p1");
      expect(opened).not.toHaveBeenCalled();
    });

    it("keeps the row the user moved to when a GitHub row lands at its index", async () => {
      daemon();
      const call = later<IssueSearch>();
      searched.mockReturnValue(call.promise);
      const { dialog, input, onCreate, type, wait } = await palette();
      type("1285");
      fireEvent.keyDown(input, { key: "ArrowDown" });
      await wait(300);
      expect(highlighted(dialog)).toContain("New task “1285”");

      await act(async () => call.answer({ items: [{ ...merged, number: 1285, project: "p2", kind: "issue", state: "open" }], skipped: [] }));
      await wait(0);
      expect(options(dialog)[1]).toContain("other · Issue · Open");
      expect(highlighted(dialog)).toContain("New task “1285”");
      fireEvent.keyDown(input, { key: "Enter" });
      expect(onCreate).toHaveBeenCalledWith("1285", "p1");
    });

    it("starts again at the first row when the query changes", async () => {
      daemon();
      searched.mockResolvedValue({ items: [merged], skipped: [] });
      const { dialog, input, type, wait } = await palette();
      type("palette");
      await wait(300);
      fireEvent.keyDown(input, { key: "ArrowUp" });
      expect(highlighted(dialog)).toContain("#1485");
      type("1285");
      expect(highlighted(dialog)).toContain("#1285 jump to an issue");
    });
  });

  describe("the search route's 200-character limit", () => {
    it("calls nothing and shows no line for a query over 200 characters after trimming", async () => {
      daemon();
      const { dialog, type, wait } = await palette();
      type(`  ${"a".repeat(201)}  `);
      await wait(1000);
      expect(searched).not.toHaveBeenCalled();
      expect(within(dialog).queryByRole("status")).toBeNull();
      expect(within(dialog).queryByRole("alert")).toBeNull();
      expect(options(dialog)).toEqual([expect.stringContaining("New task")]);
    });

    it("calls for 200 characters, counting each character once as the route does", async () => {
      daemon();
      const { type, wait } = await palette();
      type(`  ${"😀".repeat(200)}  `);
      await wait(300);
      expect(searched.mock.calls.map((c) => c[0])).toEqual([{ q: "😀".repeat(200) }]);
    });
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

  it("lists an ended session after the live ones with an empty query and on a search, by its name with its workspace and model below and its age apart, never as Failed", async () => {
    daemon();
    const { dialog, input } = await palette(view(records()));
    const options = listed(dialog).getAllByRole("option");
    expect(options[0].textContent).toMatch(/^fix login \/ sonnet/);
    expect(options[1].textContent).toBe("auth spikefix login · opus2d ago");
    expect(within(options[1]).getByText("2d ago").className).toMatch(/tabular-nums/);
    expect(options[2].textContent).toBe("New shell in fix login");
    expect(within(dialog).queryByText(/Failed/)).toBeNull();

    fireEvent.change(input, { target: { value: "auth" } });
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["auth spikefix login · opus2d ago", "New task “auth”"]);
  });

  it("heads the ended sessions with how many there are", async () => {
    daemon();
    const { dialog } = await palette(view(records()));
    expect(Array.from(dialog.querySelectorAll("#jump-list > [role=presentation]")).map((h) => h.textContent)).toContain("Ended sessions1");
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
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).not.toContainEqual(expect.stringMatching(/auth spike/));
  });

  it("says an ended session's owner is unreachable", async () => {
    daemon();
    const { dialog } = await palette(view(records(), []));
    expect(listed(dialog).getByRole("option", { name: /auth spike/ }).textContent).toBe("auth spikeUnreachable · fix login · opus2d ago");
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
    expect(listed(dialog).getByRole("option", { name: /auth spike/ })).toBeDefined();
    await waitFor(() => expect(listed(dialog).queryByRole("option", { name: /auth spike/ })).toBeNull(), { timeout: 2000 });
  });
});

describe("an ended session's actions in the palette", () => {
  const DAY = 24 * 60 * 60 * 1000;
  const records = (): AnyRecord[] => {
    const r = session(ME, "s5", "w1", "t5", "failed", { since: Date.now() - 2 * DAY, name: "auth spike" });
    return [
      sample(ME, 1),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "working", { model: "sonnet" }),
      terminal(ME, "t5", "w1", "exited", { deleted: true }),
      { ...r, body: { ...r.body, conversation: "c-s5" } } as AnyRecord,
    ];
  };
  const ended = fleet(records(), settings(), {}, [ME], undefined, { now: Date.now() });

  async function palette() {
    const onOpen = vi.fn();
    function Shown() {
      const [open, setOpen] = useState(true);
      return (
        <TerminalActions onOpen={onOpen} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <JumpPalette machines={ended} open={open} onOpenChange={setOpen} onCreate={vi.fn()} />
        </TerminalActions>
      );
    }
    await renderApp(withFleet(<Shown />, { machines: ended }));
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    fireEvent.change(input, { target: { value: "auth" } });
    return { dialog, input, onOpen };
  }

  it("lists Resume first on Tab, and Enter on it resumes the session and opens its new terminal", async () => {
    const { reads } = fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/sessions/:id/unsettle": () => json(200, { terminal: "t9" }) });
    const { dialog, input, onOpen } = await palette();
    fireEvent.keyDown(input, { key: "Tab" });

    expect(within(dialog).getByRole("listbox", { name: "Actions for fix login / auth spike" })).toBeDefined();
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["Resume", "Open its page", "Changes in fix login", "New session in fix login", "New shell in fix login", "Archive fix login…"]);
    const peek = within(dialog).getByRole("region", { name: "Preview of auth spike" });
    expect(within(peek).getByText("Ended 2d ago")).toBeDefined();
    expect(within(peek).getByText(/^An opus session\. You can resume it until .+\.$/)).toBeDefined();
    fireEvent.keyDown(input, { key: "Enter" });

    await waitFor(() => expect(onOpen).toHaveBeenCalledWith("t9"));
    expect(reads.filter((r) => r.method === "POST")).toEqual([{ url: "/api/sessions/s5/unsettle", method: "POST", body: undefined }]);
    expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull();
  });

  it("says why when the owner refuses to resume it", async () => {
    fakeDaemon({ "/api/machine": () => json(200, { id: ME }), "POST /api/sessions/:id/unsettle": () => json(409, { error: "its branch is gone" }) });
    const { input, onOpen } = await palette();
    fireEvent.keyDown(input, { key: "Tab" });
    fireEvent.keyDown(input, { key: "Enter" });

    expect((await screen.findByRole("alert")).textContent).toContain("Could not resume auth spike: its branch is gone.");
    expect(onOpen).not.toHaveBeenCalled();
  });

  it("names the row's actions button by the ended session's workspace and name", async () => {
    daemon();
    const { dialog } = await palette();
    fireEvent.click(within(dialog).getByRole("button", { name: "Actions for fix login / auth spike" }));
    expect(listed(dialog).getAllByRole("option")[0].textContent).toBe("Resume");
  });
});

describe("settings in the palette", () => {
  const found = settingsToFind({
    factory: { paused: false, poll_seconds: 45, feedback_seconds: 900, max_runs: 4, max_gates: 3, model: "sonnet", effort: "medium" },
    machines: [],
    notify: { cards: true, desktop: false, away: true },
    desktop: "ask",
    theme: "dark",
  });

  async function showSettings() {
    function Shown() {
      const [open, setOpen] = useState(true);
      return <JumpPalette machines={machines} open={open} onOpenChange={setOpen} onCreate={vi.fn()} settings={found} />;
    }
    const { router } = await renderApp(<Shown />, "/");
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    return { dialog, input: within(dialog).getByRole("combobox"), router };
  }

  it("lists a setting under Settings with its page and its value once its words are typed", async () => {
    daemon();
    const { dialog, input } = await showSettings();
    expect(listed(dialog).queryByRole("option", { name: /Look for issues every/ })).toBeNull();
    fireEvent.change(input, { target: { value: "look for issues" } });
    const option = listed(dialog).getByRole("option", { name: /Look for issues every/ });
    expect(option.textContent).toContain("Factory");
    expect(option.textContent).toContain("45 s");
    expect(within(dialog).getByText("Settings", { selector: "[role=presentation]" })).toBeDefined();
  });

  it("heads the settings found only by their page or help More settings, so Settings heads one block", async () => {
    daemon();
    const { dialog, input } = await showSettings();
    fireEvent.change(input, { target: { value: "runs" } });
    const heads = Array.from(dialog.querySelectorAll("[role=presentation]")).map((h) => h.textContent);
    expect(heads.filter((h) => h === "Settings")).toHaveLength(1);
    expect(heads.filter((h) => h === "More settings")).toHaveLength(1);
    const rows = Array.from(dialog.querySelectorAll("#jump-list > *"));
    const under = (head: string) => rows[rows.findIndex((r) => r.textContent === head) + 1].textContent;
    expect(under("Settings")).toContain("Runs at once");
    expect(under("More settings")).toContain("Claim new issues");
  });

  it("heads a setting found by a number in its value More settings", async () => {
    daemon();
    const { dialog, input } = await showSettings();
    fireEvent.change(input, { target: { value: "45" } });
    const rows = Array.from(dialog.querySelectorAll("#jump-list > *"));
    const heads = rows.filter((r) => r.getAttribute("role") === "presentation").map((h) => h.textContent);
    expect(heads).toContain("More settings");
    expect(heads).not.toContain("Settings");
    expect(rows[rows.findIndex((r) => r.textContent === "More settings") + 1].textContent).toContain("Look for issues every");
  });

  it("opens the setting's page at its field on Enter, and closes", async () => {
    daemon();
    const { dialog, input, router } = await showSettings();
    fireEvent.change(input, { target: { value: "catch-up" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(router.state.location.pathname).toBe("/settings/notifications"));
    expect(router.state.location.hash).toBe("away");
    await waitFor(() => expect(dialog.isConnected).toBe(false));
  });
});

describe("one bar above the list", () => {
  const view = (key: string, title: string, hint?: string) => ({ key, title, group: "Go to" as const, about: `${title} view`, ...(hint && { hint }), run: vi.fn() });
  const views = [view("board", "Flow", "Here"), view("machines", "Machines"), view("settings", "Settings")];

  async function showViews() {
    function Shown() {
      const [open, setOpen] = useState(true);
      return <JumpPalette machines={machines} open={open} onOpenChange={setOpen} onCreate={vi.fn()} commands={views} />;
    }
    await renderApp(withFleet(<Shown />, { machines }), "/");
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    return { dialog, input: within(dialog).getByRole("combobox") };
  }

  it("puts the views in the Show row, not a strip of their own, and keeps them only until something is typed", async () => {
    daemon();
    const { dialog, input } = await showViews();
    const show = within(dialog).getByRole("group", { name: "Show" });
    const nav = within(dialog).getByRole("navigation", { name: "Views" });
    expect(show.parentElement?.contains(nav)).toBe(true);
    expect(within(nav).getAllByRole("button").map((b) => b.textContent)).toEqual(["Flow", "Machines", "Settings"]);
    expect(within(nav).getByRole("button", { name: "Flow" }).getAttribute("aria-current")).toBe("page");

    fireEvent.change(input, { target: { value: "mach" } });
    expect(within(dialog).queryByRole("navigation", { name: "Views" })).toBeNull();
    expect(listed(dialog).getAllByRole("option")[0].textContent).toMatch(/^Machines/);
  });

  it("closes from a Close button that every width shows", async () => {
    daemon();
    const { dialog } = await showViews();
    const close = within(dialog).getByRole("button", { name: "Close" });
    expect(close.className).not.toMatch(/(^|\s)hidden(\s|$)/);
    fireEvent.click(close);
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Jump to" })).toBeNull());
  });

  it("names Esc among the keys at the foot and leaves the count of terminals to the Show row", async () => {
    daemon();
    const { dialog } = await showViews();
    expect(within(dialog).getByText("esc close")).toBeDefined();
    expect(within(dialog).queryByText(/^\d+ terminals?$/)).toBeNull();
    expect(within(within(dialog).getByRole("group", { name: "Show" })).getByRole("button", { name: /^Sessions/ }).textContent).toBe("Sessions 2");
  });
});

describe("Tab on every kind of row", () => {
  const quiet = fleet(
    [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "running"), workspace(ME, "w2", "quiet one"), ...[3, 4].flatMap((n) => [workspace(ME, `w${n}`, `idle ${n}`), terminal(ME, `t${n}`, `w${n}`, "running")])],
    settings(),
    {},
    [ME],
  );
  const foot = (dialog: HTMLElement) => within(dialog).queryByText("⇥ actions");

  it("lists a workspace's menu on a New shell row, and the foot offers it", async () => {
    daemon();
    const { dialog, input } = await show(undefined, quiet);
    fireEvent.change(input, { target: { value: "quiet" } });
    expect(input.getAttribute("aria-activedescendant")).toBe("jump-new-shell:w2");
    expect(foot(dialog)).not.toBeNull();
    expect(listed(dialog).getByRole("button", { name: "Actions for New shell in quiet one" })).toBeDefined();

    expect(fireEvent.keyDown(input, { key: "Tab" })).toBe(false);
    expect(within(dialog).getByRole("listbox", { name: "Actions for New shell in quiet one" })).toBeDefined();
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["Changes in quiet one", "New session in quiet one", "New shell in quiet one", "Archive quiet one"]);
  });

  it("lists nothing on an Archive row, whose Enter asks first, and keeps the cursor in the box", async () => {
    daemon();
    const { dialog, input } = await show(undefined, quiet);
    fireEvent.change(input, { target: { value: "arch quiet" } });
    expect(foot(dialog)).toBeNull();
    expect(fireEvent.keyDown(input, { key: "Tab" })).toBe(false);
    expect(within(dialog).getByRole("listbox", { name: "Sessions, shells, views and actions" })).toBeDefined();
  });

  it("lists a folded row's members, as Enter does", async () => {
    daemon();
    const { dialog, input } = await show(undefined, quiet);
    fireEvent.keyDown(input, { key: "5", altKey: true, code: "Digit5" });
    const folded = listed(dialog).getByRole("option", { name: "New shell in …, pick one of 4" });
    while (input.getAttribute("aria-activedescendant") !== folded.id) fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(foot(dialog)).not.toBeNull();

    expect(fireEvent.keyDown(input, { key: "Tab" })).toBe(false);
    expect(within(dialog).getByRole("listbox", { name: "New shell in …" })).toBeDefined();
    expect(listed(dialog).getAllByRole("option")).toHaveLength(4);
  });

  it("keeps the cursor in the box on a row with nothing under it, and the foot does not offer Tab there", async () => {
    daemon();
    const { dialog, input } = await show(undefined, quiet);
    fireEvent.change(input, { target: { value: "zzz" } });
    expect(listed(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["New task “zzz”"]);
    expect(foot(dialog)).toBeNull();

    expect(fireEvent.keyDown(input, { key: "Tab" })).toBe(false);
    expect(within(dialog).getByRole("listbox", { name: "Sessions, shells, views and actions" })).toBeDefined();
    expect((input as HTMLInputElement).value).toBe("zzz");
  });
});
