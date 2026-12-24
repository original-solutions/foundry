import { focusManager, onlineManager } from "@tanstack/react-query";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery, type AnyRecord, type Briefs, type Changes, type FoundIssue, type Mark } from "./api";
import { fleet, withFactory, type MachineView } from "./fleet";
import type { FlowBoard, FlowCard } from "./flow/place";
import { useState } from "react";
import { JumpPalette } from "./JumpPalette";
import { PEEK_REST } from "./Peek";
import { settingsToFind } from "./settingSpots";
import { factoryStatus, ME, onCommit, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { TerminalActions } from "./TerminalMenu";
import { json, renderApp, withFleet } from "./test-utils";

const records = [
  workspace(ME, "w1", "fix login"),
  terminal(ME, "t1", "w1"),
  session(ME, "s1", "w1", "t1", "idle"),
  terminal(ME, "t2", "w1", "exited", { exit_code: 1 }),
  workspace(ME, "w2", "tidy docs"),
  terminal(ME, "t3", "w2"),
  session(ME, "s3", "w2", "t3", "working"),
  workspace(OTHER, "w9", "far away"),
  terminal(OTHER, "t9", "w9"),
  session(OTHER, "s9", "w9", "t9", "idle"),
];
const briefs: Briefs = {
  s1: { title: "Fix the login redirect", now: null, said: "Fixed it.\nThe redirect now keeps the query string." },
  s3: { title: "Tidy the docs", now: { kind: "tool", tool: "Read", text: "README.md" } },
};
const twoMachines = settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "laptop", address: "b", key: "" }] });
const machines = fleet(records, twoMachines, briefs);
const now = Date.now();
const trail: Mark[] = [
  { kind: "prompt", text: "Fix the login redirect", at: now - 60_000 },
  { kind: "tool", tool: "Bash", text: "$ npm test", at: now - 50_000 },
  { kind: "tool", tool: "Edit", text: "src/login.ts", at: now - 40_000 },
  { kind: "done", text: "", at: now - 30_000 },
  { kind: "ask", text: "Claude is waiting for your input", at: now - 20_000 },
];
const changes: Changes = {
  base: "main",
  commits: [{ hash: "abc1234", subject: "fix: keep the query string on redirect" }],
  files: [{ path: "src/login.ts", from: null, status: "modified", added: 3, removed: 1, uncommitted: false, patch: null }],
};

let urls: string[];
let wide: boolean;
let onGithub: FoundIssue[];

beforeEach(() => {
  urls = [];
  wide = true;
  onGithub = [];
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(min-width: 768px)" && wide,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      urls.push(url);
      if (url === "/api/sessions/s1/trail") return json(200, { steps: trail });
      if (url === "/api/sessions/s3/trail") return json(200, { steps: [] });
      if (url === "/api/sessions/s9/trail") return json(200, { steps: trail });
      if (url.endsWith("/changes")) return json(200, changes);
      if (url === "/api/issues/search") return json(200, { items: onGithub, skipped: [] });
      throw new Error(`unexpected ${url}`);
    }),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const toLogin = (input: HTMLElement) => {
  fireEvent.keyDown(input, { key: "ArrowDown" });
};

async function open(fleetNow: MachineView[] = machines) {
  const view = await renderApp(<JumpPalette machines={fleetNow} open onOpenChange={() => {}} onCreate={() => {}} />);
  view.client.setQueryData(machineQuery.queryKey, ME);
  const dialog = await screen.findByRole("dialog", { name: "Jump to" });
  return { dialog, input: within(dialog).getByRole("combobox") };
}

describe("the jump palette's preview", () => {
  it("keeps a very long new task inside the preview", async () => {
    const { dialog, input } = await open();
    const long = "x".repeat(400);
    fireEvent.change(input, { target: { value: long } });
    const peek = await within(dialog).findByRole("region", { name: /^Preview of New task/ });
    expect(within(peek).getByText(/x{400}/).className).toMatch(/line-clamp-4.*break-words/);
  });

  it("names a command's key as a shortcut, with no promise that it works from a terminal", async () => {
    await renderApp(<JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} commands={[{ key: "keys", title: "Keyboard shortcuts", group: "Do", about: "Every key Foundry answers, by where it works.", keys: "?", icon: null, run: () => {} }]} />);
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    const input = within(dialog).getByRole("combobox");
    fireEvent.change(input, { target: { value: "Keyboard shortcuts" } });
    const peek = await within(dialog).findByRole("region", { name: "Preview of Keyboard shortcuts" });
    expect(peek.textContent).toContain("Shortcut: ?");
    expect(peek.textContent).not.toContain("From anywhere");
  });

  it("previews a setting with where it lives, what it does and what it is now", async () => {
    const found = settingsToFind({ machines: [], notify: { cards: true, desktop: false, away: true }, desktop: "ask", theme: "dark" });
    await renderApp(<JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} settings={found} />);
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "catch-up" } });
    const peek = await within(dialog).findByRole("region", { name: "Preview of Catch-up when you come back" });
    expect(peek.textContent).toContain("Settings › Notifications");
    expect(peek.textContent).toContain("After two minutes away: what each session did meanwhile.");
    expect(peek.textContent).toContain("Now: On");
    expect(peek.textContent).not.toContain("task box");
  });

  it("counts one terminal once, under Sessions in the Show row, and not again in its footer", async () => {
    const one = fleet([sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle")], settings());
    const { dialog } = await open(one);
    expect(within(within(dialog).getByRole("group", { name: "Show" })).getByRole("button", { name: /^Sessions/ }).textContent).toBe("Sessions 1");
    expect(within(dialog).queryByText(/^1 terminal$/)).toBeNull();
  });

  it("shows the highlighted session's state, what it was asked, what Claude said, its last turn and its workspace's changes", async () => {
    const { dialog, input } = await open();
    toLogin(input);
    const peek = within(dialog).getByRole("region", { name: "Preview of fix login / opus" });
    expect(within(peek).getByText("Ready")).toBeDefined();
    expect(within(peek).getByText("“Fix the login redirect”")).toBeDefined();
    expect(within(peek).getByText(/The redirect now keeps the query string/)).toBeDefined();
    expect(await within(peek).findByText("1 command · 1 edit")).toBeDefined();
    expect(within(peek).getByText("npm test")).toBeDefined();
    expect(within(peek).getByText("Last turn")).toBeDefined();
    expect(within(peek).queryByText("Claude is waiting for your input")).toBeNull();
    expect(await within(peek).findByText("+3")).toBeDefined();
    expect(within(peek).getByText("fix: keep the query string on redirect")).toBeDefined();
    expect(urls).toEqual(expect.arrayContaining(["/api/sessions/s1/trail", "/api/workspaces/w1/changes"]));
  });

  it("follows the highlight, and reads only the row it rests on", async () => {
    const { dialog, input } = await open();
    toLogin(input);
    await within(dialog).findByText("1 command · 1 edit");
    urls.length = 0;
    fireEvent.keyDown(input, { key: "ArrowDown" });
    const peek = within(dialog).getByRole("region", { name: "Preview of tidy docs / opus" });
    expect(within(peek).getByText("Working")).toBeDefined();
    expect(within(peek).getByText("README.md")).toBeDefined();
    await waitFor(() => expect(urls).toContain("/api/sessions/s3/trail"));
    expect(urls.filter((u) => u.includes("w1") || u.includes("s1"))).toEqual([]);
  });

  describe("when a session's state changes", () => {
    const stuck = fleet(
      records.map((r) => (r.kind === "session" && r.body.id === "s1" ? { ...r, body: { ...r.body, state: "stuck" as const } } : r)),
      settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "laptop", address: "b", key: "" }] }),
      briefs,
    );
    function Moving() {
      const [now, setNow] = useState(machines);
      return (
        <>
          <button type="button" onClick={() => setNow(stuck)}>
            change state
          </button>
          <JumpPalette machines={now} open onOpenChange={() => {}} onCreate={() => {}} />
        </>
      );
    }
    async function shown() {
      const view = await renderApp(<Moving />);
      view.client.setQueryData(machineQuery.queryKey, ME);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      toLogin(within(dialog).getByRole("combobox"));
      await within(dialog).findByText("1 command · 1 edit");
      return { input: within(dialog).getByRole("combobox"), change: () => fireEvent.click(screen.getByRole("button", { name: "change state", hidden: true })) };
    }
    const trailReads = () => urls.filter((u) => u === "/api/sessions/s1/trail").length;

    it("reads the shown session's trail again", async () => {
      const { change } = await shown();
      const before = trailReads();
      change();
      await waitFor(() => expect(trailReads()).toBe(before + 1));
      await new Promise((r) => setTimeout(r, PEEK_REST + 100));
      expect(trailReads()).toBe(before + 1);
    });

    it("reads a session's trail once when the highlight comes back to it after its state changed", async () => {
      const { input, change } = await shown();
      const before = trailReads();
      fireEvent.keyDown(input, { key: "ArrowDown" });
      await waitFor(() => expect(urls).toContain("/api/sessions/s3/trail"));
      change();
      fireEvent.keyDown(input, { key: "ArrowUp" });
      fireEvent.keyDown(input, { key: "ArrowUp" });
      await waitFor(() => expect(trailReads()).toBe(before + 1));
      await new Promise((r) => setTimeout(r, PEEK_REST + 100));
      expect(trailReads()).toBe(before + 1);
    });
  });

  describe("on a trail whose owner is gone", () => {
    function Moving() {
      const [now, setNow] = useState(machines);
      const stuck = fleet(
        records.map((r) => (r.kind === "session" && r.body.id === "s1" ? { ...r, body: { ...r.body, state: "stuck" as const } } : r)),
        settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "laptop", address: "b", key: "" }] }),
        briefs,
      );
      return (
        <>
          <button type="button" onClick={() => setNow(stuck)}>
            change state
          </button>
          <JumpPalette machines={now} open onOpenChange={() => {}} onCreate={() => {}} />
        </>
      );
    }
    const trailReads = () => urls.filter((u) => u === "/api/sessions/s1/trail").length;
    const rest = () => act(() => new Promise((r) => setTimeout(r, PEEK_REST + 100)));

    afterEach(() => focusManager.setFocused(undefined));

    it.each([
      [404, "no session here"],
      [400, "unknown route"],
    ])("reads a session whose owner answers %i again only when its state changes, not when the preview shows it again, the window takes focus or the network comes back", async (status, message) => {
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string) => {
          urls.push(url);
          if (url === "/api/sessions/s1/trail") return json(status, { error: message });
          if (url === "/api/sessions/s3/trail") return json(200, { steps: [] });
          if (url.endsWith("/changes")) return json(200, changes);
          throw new Error(`unexpected ${url}`);
        }),
      );
      const view = await renderApp(<Moving />);
      view.client.setQueryData(machineQuery.queryKey, ME);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      const input = within(dialog).getByRole("combobox");
      toLogin(input);
      await waitFor(() => expect(trailReads()).toBe(1));
      fireEvent.keyDown(input, { key: "ArrowDown" });
      await waitFor(() => expect(urls).toContain("/api/sessions/s3/trail"));
      fireEvent.keyDown(input, { key: "ArrowUp" });
      await rest();
      act(() => {
        focusManager.setFocused(false);
        focusManager.setFocused(true);
        onlineManager.setOnline(false);
        onlineManager.setOnline(true);
      });
      await rest();
      expect(within(dialog).getByRole("region", { name: "Preview of fix login / opus" })).toBeDefined();
      expect(trailReads()).toBe(1);
      fireEvent.click(screen.getByRole("button", { name: "change state", hidden: true }));
      await waitFor(() => expect(trailReads()).toBe(2));
    });
  });

  it("says a shell has no steps, and shows how it ended", async () => {
    const { dialog } = await open();
    const peek = within(dialog).getByRole("region", { name: "Preview of fix login / shell" });
    expect(within(peek).getByText("Failed · exit 1")).toBeDefined();
    expect(within(peek).getByText(/A shell has no steps/)).toBeDefined();
  });

  it("reads another machine's session through that machine: its last turn and its workspace's changes", async () => {
    const { dialog, input } = await open(fleet(records, twoMachines, briefs, [ME, OTHER]));
    fireEvent.change(input, { target: { value: "far away" } });
    const peek = within(dialog).getByRole("region", { name: "Preview of far away / opus" });
    expect(await within(peek).findByText("1 command · 1 edit")).toBeDefined();
    expect(await within(peek).findByText("+3")).toBeDefined();
    expect(urls).toEqual(expect.arrayContaining(["/api/sessions/s9/trail", "/api/workspaces/w9/changes"]));
    expect(peek.textContent).not.toMatch(/runs on laptop|unreachable/);
  });

  it("says an unreachable machine's session cannot be read until it is back, and asks it nothing", async () => {
    const { dialog, input } = await open(fleet(records, twoMachines, briefs, [ME]));
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      fireEvent.change(input, { target: { value: "far away" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of far away / opus" });
      expect(within(peek).getByText("Its machine, laptop, is unreachable, so its steps and changes can't be read until it is back.")).toBeDefined();
      await act(() => vi.advanceTimersByTimeAsync(2 * PEEK_REST));
      expect(urls.filter((u) => u.includes("w9") || u.includes("s9"))).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("says how long a session has been in its state, and gives no time to one whose machine is unreachable", async () => {
    const waiting = (state: "waiting_for_you" | "unreachable", online: string[]) =>
      fleet(
        [workspace(OTHER, "w9", "far away"), terminal(OTHER, "t9", "w9"), session(OTHER, "s9", "w9", "t9", state, { since: Date.now() - (2 * 60 + 17) * 60_000 })],
        twoMachines,
        {},
        online,
      );
    const first = await open(waiting("waiting_for_you", [ME, OTHER]));
    fireEvent.change(first.input, { target: { value: "far away" } });
    const head = within(within(first.dialog).getByRole("region", { name: "Preview of far away / opus" })).getByText("Needs you").closest("p")!;
    expect(head.textContent).toBe("Needs you for 2h 17m");
    cleanup();
    const second = await open(waiting("unreachable", [ME]));
    fireEvent.change(second.input, { target: { value: "far away" } });
    const away = within(within(second.dialog).getByRole("region", { name: "Preview of far away / opus" })).getByText("Unreachable").closest("p")!;
    expect(away.textContent).toBe("Unreachable");
  });

  it("previews a new shell on another machine with its workspace's changes, read through that machine", async () => {
    const { dialog, input } = await open(fleet(records, twoMachines, briefs, [ME, OTHER]));
    fireEvent.change(input, { target: { value: "new shell far" } });
    const peek = within(dialog).getByRole("region", { name: "Preview of far away" });
    expect(await within(peek).findByText("+3")).toBeDefined();
    expect(urls).toContain("/api/workspaces/w9/changes");
  });

  it("says a new shell on an unreachable machine has its changes unread, and asks that machine nothing", async () => {
    const { dialog, input } = await open(fleet(records, twoMachines, briefs, [ME]));
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      fireEvent.change(input, { target: { value: "new shell far" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of far away" });
      expect(within(peek).getByText("Its machine, laptop, is unreachable, so its steps and changes can't be read until it is back.")).toBeDefined();
      await act(() => vi.advanceTimersByTimeAsync(2 * PEEK_REST));
      expect(urls.filter((u) => u.includes("w9"))).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("previews an Archive row as an archive that asks first, never as a new task", async () => {
    const quiet = fleet([...records, workspace(ME, "w5", "quiet one")], settings(), briefs);
    await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <JumpPalette machines={quiet} open onOpenChange={() => {}} onCreate={() => {}} />
        </TerminalActions>,
        { machines: quiet },
      ),
    );
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "archive" } });

    const peek = within(dialog).getByRole("region", { name: "Preview of Archive quiet one…" });
    expect(peek.textContent).toContain("Asks first, then archives quiet one: its worktree is removed and branch quiet-one stays.");
    expect(peek.textContent).not.toContain("Opens the task box");
  });

  it("previews a new shell's workspace with its terminals", async () => {
    const { dialog, input } = await open();
    fireEvent.change(input, { target: { value: "new shell tidy" } });
    const peek = within(dialog).getByRole("region", { name: "Preview of tidy docs" });
    expect(within(peek).getByText("Working")).toBeDefined();
    expect(within(peek).getByText(/Starts a shell in tidy docs/)).toBeDefined();
  });

  it("says a live factory run's stuck session is quiet, and a workspace on a commit by its commit", async () => {
    const at = [onCommit(OTHER, "w9", "far away"), terminal(OTHER, "t9", "w9"), session(OTHER, "s9", "w9", "t9", "stuck")];
    const run = withFactory(fleet(at, twoMachines), factoryStatus("p1", { "original-solutions__foundry__162__1": ["w9"] }));
    const { dialog, input } = await open(run);
    fireEvent.change(input, { target: { value: "far away" } });
    const peek = within(dialog).getByRole("region", { name: "Preview of far away / opus" });
    expect(within(peek).getByText("Quiet 10+ min")).toBeDefined();
    expect(within(peek).getByText("demo · fedcba9 · laptop")).toBeDefined();
    fireEvent.change(input, { target: { value: "new shell far" } });
    expect(within(within(dialog).getByRole("region", { name: "Preview of far away" })).getByText(/in its worktree on fedcba9\./)).toBeDefined();
  });

  it("heads a factory run's session with its issue and title, and its workspace and name under them", async () => {
    const at = [workspace(OTHER, "w9", "fac/1759-1"), terminal(OTHER, "t9", "w9"), session(OTHER, "s9", "w9", "t9", "working")];
    const statuses = factoryStatus("p1", { o__r__1759__1: ["w9"] });
    statuses.p1.runs[0] = { ...statuses.p1.runs[0], title: "fix: the cart total drops the discount" };
    const { dialog, input } = await open(withFactory(fleet(at, twoMachines), statuses));
    fireEvent.change(input, { target: { value: "cart" } });
    const peek = within(dialog).getByRole("region", { name: "Preview of fac/1759-1 / opus" });
    expect(within(peek).getByRole("heading", { level: 3 }).textContent).toBe("#1759 fix: the cart total drops the discount");
    expect(within(peek).getByText("fac/1759-1 / opus")).toBeDefined();
  });

  it("says a held-up run's stage on its ended session, with the whole reason on hover", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const at = [workspace(OTHER, "w9", "fac/1027-2"), terminal(OTHER, "t9", "w9"), session(OTHER, "s9", "w9", "t9", "finished")];
    const run = withFactory(fleet(at, twoMachines), factoryStatus("p1", {}, { "o__r__1027__2": { kind: "stuck", workspaces: ["w9"], reason } }));
    const { dialog, input } = await open(run);
    const option = within(dialog).getByRole("option", { name: /^fac\/1027-2 \/ opus/ });
    expect(within(option).getByText("Stuck · gate red: make check…").getAttribute("title")).toBe(`Stuck · ${reason}`);
    expect(within(option).queryByText("Ended")).toBeNull();
    const peek = within(dialog).getByRole("region", { name: "Preview of fac/1027-2 / opus" });
    expect(within(peek).getByText("Stuck · gate red: make check…").getAttribute("title")).toBe(`Stuck · ${reason}`);
    fireEvent.change(input, { target: { value: "new shell fac" } });
    const shell = within(dialog).getByRole("region", { name: "Preview of fac/1027-2" });
    expect(within(shell).getByText("Stuck · gate red: make check…").getAttribute("title")).toBe(`Stuck · ${reason}`);
  });

  describe("of an issue or pull request", () => {
    const card = (extra: Partial<FlowCard>): FlowCard => ({ key: "o__r__1285__1", kind: "run", column: "building", project: "p1", title: "jump to an issue", workspaces: [], terminals: [], items: [], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false, ...extra });
    const run = card({ issue: 1285, prUrl: "https://github.com/o/r/pull/1300" });
    const ready = card({ key: "p1#1290", kind: "ready", column: "next", issue: 1290, issueUrl: "https://github.com/o/r/issues/1290", title: "a ready issue" });
    const board: FlowBoard = { columns: { need: [], next: [ready], building: [run], gate: [], merge: [] }, offBoard: [] };
    const headings = { need: "Need you", next: "Up next", building: "Building", gate: "Gate", merge: "Ready for merge" };

    async function showCards() {
      const view = await renderApp(<JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} board={board} headings={headings} projects={[{ id: "p1", name: "demo", repo: "https://github.com/o/r" }]} />);
      view.client.setQueryData(machineQuery.queryKey, ME);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      return { dialog, input: within(dialog).getByRole("combobox") };
    }

    it("says a run card opens the Flow board with it selected", async () => {
      const { dialog, input } = await showCards();
      fireEvent.change(input, { target: { value: "#1285" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of #1285 jump to an issue" });
      expect(within(peek).getByText("demo · Building · PR #1300")).toBeDefined();
      expect(within(peek).getByText("Opens the Flow board with this card selected.")).toBeDefined();
    });

    async function showActable() {
      const view = await renderApp(
        withFleet(
          <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()} onNewTask={vi.fn()}>
            <JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} board={board} headings={headings} projects={[{ id: "p1", name: "demo", repo: "https://github.com/o/r" }]} />
          </TerminalActions>,
          { machines },
        ),
      );
      view.client.setQueryData(machineQuery.queryKey, ME);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      return { dialog, input: within(dialog).getByRole("combobox") };
    }

    it("previews what GitHub found: its project, kind and state, its title and address, and what Enter and Tab do", async () => {
      onGithub = [{ project: "p1", number: 1760, title: "Cart badge shows 0 after a page reload", url: "https://github.com/o/r/issues/1760", kind: "issue", state: "open" }];
      const { dialog, input } = await showActable();
      fireEvent.change(input, { target: { value: "cart badge" } });
      await within(dialog).findByRole("option", { name: /^#1760/ }, { timeout: 2000 });
      fireEvent.keyDown(input, { key: "ArrowDown" });
      const peek = within(dialog).getByRole("region", { name: "Preview of #1760 Cart badge shows 0 after a page reload" });
      expect(within(peek).getByText("demo · Issue · Open")).toBeDefined();
      expect(within(peek).getByRole("heading", { name: "#1760 Cart badge shows 0 after a page reload" })).toBeDefined();
      expect(within(peek).getByText("github.com/o/r/issues/1760")).toBeDefined();
      expect(within(peek).getByText("Opens it on GitHub in a new tab.")).toBeDefined();
      expect(within(within(peek).getByRole("list", { name: "Tab lists" })).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
        "New Claude session for #1760",
        "New shell for #1760",
        "Open #1760 on GitHub",
        "Copy link to #1760",
      ]);
    });

    it("lists the terminals under way on a card, by workspace, and says when no terminal works on one", async () => {
      const at = machines.find((m) => m.name === "studio")!;
      const working = card({ key: "w1", kind: "manual", prUrl: "https://github.com/o/r/pull/77", title: "fix login", workspaces: [{ workspace: at.workspaces[0], machine: at }], lead: { kind: "session", terminal: "t1", session: "s1", state: "idle", workspace: "w1" } });
      const view = await renderApp(
        <JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} board={{ ...board, columns: { ...board.columns, merge: [working] } }} headings={headings} projects={[{ id: "p1", name: "demo", repo: "https://github.com/o/r" }]} />,
      );
      view.client.setQueryData(machineQuery.queryKey, ME);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      const input = within(dialog).getByRole("combobox");
      fireEvent.change(input, { target: { value: "#77" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of #77 fix login" });
      const under = within(peek).getByRole("list", { name: "Under way" });
      expect(within(under).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["opus Fix the login redirectReady", "shellFailed · exit 1"]);
      expect(within(peek).getByText("fix login · studio")).toBeDefined();

      fireEvent.change(input, { target: { value: "#1285" } });
      const idle = within(dialog).getByRole("region", { name: "Preview of #1285 jump to an issue" });
      expect(within(idle).queryByRole("list", { name: "Under way" })).toBeNull();
      expect(within(idle).getByText("No terminal works on it now.")).toBeDefined();
    });

    it("says nothing on the Flow board works on an open GitHub result, and says nothing of the kind for a closed one", async () => {
      onGithub = [
        { project: "p1", number: 1760, title: "Cart badge shows 0 after a page reload", url: "https://github.com/o/r/issues/1760", kind: "issue", state: "open" },
        { project: "p1", number: 1717, title: "Cart total rounds wrong", url: "https://github.com/o/r/issues/1717", kind: "issue", state: "closed" },
      ];
      const { dialog, input } = await showActable();
      fireEvent.change(input, { target: { value: "cart" } });
      await within(dialog).findByRole("option", { name: /^#1760/ }, { timeout: 2000 });
      fireEvent.keyDown(input, { key: "ArrowDown" });
      const open = within(dialog).getByRole("region", { name: "Preview of #1760 Cart badge shows 0 after a page reload" });
      expect(within(open).getByText("Nothing on the Flow board works on it yet.")).toBeDefined();
      fireEvent.keyDown(input, { key: "ArrowDown" });
      const closed = within(dialog).getByRole("region", { name: "Preview of #1717 Cart total rounds wrong" });
      expect(within(closed).queryByText(/Nothing on the Flow board/)).toBeNull();
    });

    it("names what Tab lists for a card", async () => {
      const { dialog, input } = await showActable();
      fireEvent.change(input, { target: { value: "#1290" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of #1290 a ready issue" });
      expect(within(within(peek).getByRole("list", { name: "Tab lists" })).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["New Claude session for #1290", "New shell for #1290"]);
    });

    it("names what Tab lists for a New shell row: its workspace's menu", async () => {
      const { dialog, input } = await showActable();
      fireEvent.change(input, { target: { value: "new shell tidy" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of tidy docs" });
      expect(within(within(peek).getByRole("list", { name: "Tab lists" })).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Changes in tidy docs", "New session in tidy docs", "New shell in tidy docs", "Archive tidy docs…"]);
    });

    it("says a ready issue opens on GitHub in a new tab", async () => {
      const { dialog, input } = await showCards();
      fireEvent.change(input, { target: { value: "#1290" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of #1290 a ready issue" });
      expect(within(peek).getByText("Opens the issue on GitHub in a new tab.")).toBeDefined();
    });
  });

  describe("on an ended session", () => {
    const DAY = 24 * 60 * 60 * 1000;
    const talked = (owner: string, id: string, w: string, t: string, extra: { name?: string; version?: number } = {}): AnyRecord => {
      const r = session(owner, id, w, t, "failed", { since: Date.now() - 2 * DAY, ...extra });
      return { ...r, body: { ...r.body, conversation: `c-${id}` } } as AnyRecord;
    };
    const ended: AnyRecord[] = [
      sample(ME, 1),
      ...records,
      terminal(ME, "t5", "w1", "exited", { deleted: true }),
      talked(ME, "s5", "w1", "t5", { name: "auth spike", version: 4 }),
      workspace(ME, "w6", "old copy", { deleted: true }),
      terminal(ME, "t6", "w6", "exited", { deleted: true }),
      talked(ME, "s6", "w6", "t6", { version: 3 }),
      terminal(OTHER, "t8", "w9", "exited", { deleted: true }),
      talked(OTHER, "s8", "w9", "t8", { name: "far spike" }),
    ];
    const two = settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "laptop", address: "b", key: "" }] });

    it("says when it ended, until when it can be resumed, its workspace's terminals and changes, and what opening it does", async () => {
      const { dialog, input } = await open(fleet(ended, two, briefs));
      fireEvent.change(input, { target: { value: "auth spike" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of auth spike" });
      expect(within(peek).getByText("Ended 2d ago")).toBeDefined();
      expect(within(peek).getByRole("heading", { name: "fix login / auth spike" })).toBeDefined();
      expect(within(peek).getByText("demo · fix-login · studio")).toBeDefined();
      expect(within(peek).getByText(/^An opus session\. You can resume it until .+\.$/)).toBeDefined();
      expect(within(peek).getByText("Its workspace now")).toBeDefined();
      expect(within(peek).getByText("Ready")).toBeDefined();
      expect(await within(peek).findByText("+3")).toBeDefined();
      expect(within(peek).getByText("Opens its page. Resume picks up its last conversation in a new terminal.")).toBeDefined();
      expect(urls).toContain("/api/workspaces/w1/changes");
      expect(urls.filter((u) => u.includes("s5"))).toEqual([]);
    });

    it("names the model version the session ran", async () => {
      const ran = ended.map((r) => (r.kind === "session" && r.body.id === "s5" ? { ...r, body: { ...r.body, ran_model: "claude-opus-5-6" } } : r));
      const { dialog, input } = await open(fleet(ran, two, briefs));
      fireEvent.change(input, { target: { value: "auth spike" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of auth spike" });
      expect(within(peek).getByText(/^An opus 5\.6 session\. You can resume it until .+\.$/)).toBeDefined();
    });

    it("names what Tab lists for it, Resume first", async () => {
      const shown = fleet(ended, two, briefs);
      const view = await renderApp(
        withFleet(
          <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
            <JumpPalette machines={shown} open onOpenChange={() => {}} onCreate={() => {}} />
          </TerminalActions>,
          { machines: shown },
        ),
      );
      view.client.setQueryData(machineQuery.queryKey, ME);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "old copy" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of old copy" });
      expect(within(within(peek).getByRole("list", { name: "Tab lists" })).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Resume", "Open its page"]);
    });

    it("says its workspace was archived, and reads nothing for it", async () => {
      const { dialog, input } = await open(fleet(ended, two, briefs));
      fireEvent.change(input, { target: { value: "old copy" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of old copy" });
      expect(within(peek).getByText("Its workspace was archived. Its branch stays.")).toBeDefined();
      expect(within(peek).queryByText("Its workspace now")).toBeNull();
      await act(() => new Promise((done) => setTimeout(done, 2 * PEEK_REST)));
      expect(urls.filter((u) => u.includes("/changes") || u.includes("/trail"))).toEqual([]);
    });

    it("says its machine is unreachable in place of when it can be resumed", async () => {
      const { dialog, input } = await open(fleet(ended, two, briefs, [ME]));
      fireEvent.change(input, { target: { value: "far spike" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of far spike" });
      expect(within(peek).getByText("An opus session. Its machine, laptop, is unreachable.")).toBeDefined();
      expect(within(peek).queryByText(/resume it until/)).toBeNull();
    });

    it("asks its unreachable machine nothing about its workspace", async () => {
      const { dialog, input } = await open(fleet(ended, two, briefs, [ME]));
      vi.useFakeTimers({ shouldAdvanceTime: true });
      try {
        fireEvent.change(input, { target: { value: "far spike" } });
        expect(within(dialog).getByRole("region", { name: "Preview of far spike" })).toBeDefined();
        await act(() => vi.advanceTimersByTimeAsync(2 * PEEK_REST));
        expect(urls.filter((u) => u.includes("w9"))).toEqual([]);
      } finally {
        vi.useRealTimers();
      }
    });

    it("reads its workspace's changes through its machine when that machine is reachable", async () => {
      const { dialog, input } = await open(fleet(ended, two, briefs, [ME, OTHER]));
      fireEvent.change(input, { target: { value: "far spike" } });
      expect(await within(within(dialog).getByRole("region", { name: "Preview of far spike" })).findByText("+3")).toBeDefined();
      expect(urls).toContain("/api/workspaces/w9/changes");
    });
  });

  describe("factory build session", () => {
    const RUN = "o__r__12__1";
    const built = (): AnyRecord => {
      const r = session(ME, "s7", "w7", "t7", "failed", { since: Date.now() - 60_000 });
      return { ...r, body: { ...r.body, conversation: "c-s7", run: RUN } } as AnyRecord;
    };
    const stuck = [sample(ME, 1), workspace(ME, "w7", "fac/12-1", { deleted: true }), terminal(ME, "t7", "w7", "exited", { deleted: true }), built()];

    it.each([
      ["Resume and Retry", { sessions: ["s7"], retryable: true, approved_at: "2026-12-01T00:00:00Z" }, "Stuck. Resume it, or retry for a fresh run."],
      ["Resume alone, as it has no recorded stop", { sessions: ["s7"], approved_at: "2026-12-01T00:00:00Z" }, "Stuck. Resume it."],
      ["neither, as its approval is not recorded", { sessions: ["s7"], retryable: true }, "Stuck. Set factory:ready to start a fresh run."],
      ["Retry alone", { retryable: true, approved_at: "2026-12-01T00:00:00Z" }, "Stuck. Retry for a fresh run."],
      ["neither, as its issue's text changed", { sessions: ["s7"], code: "text-changed-during-build", approved_at: "2026-12-01T00:00:00Z" }, "Stuck. Set factory:ready to start a fresh run."],
    ])("says a stuck run's ended build session is stuck and what can be done, with no resume date, when the run offers %s", async (_, offers, says) => {
      const { dialog, input } = await open(withFactory(fleet(stuck, settings()), factoryStatus("p1", {}, { [RUN]: { kind: "stuck", ...offers } })));
      fireEvent.change(input, { target: { value: "fac/12-1" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of fac/12-1" });
      expect(within(peek).getByText(`An opus session. ${says}`)).toBeDefined();
      expect(within(peek).queryByText(/resume it until/i)).toBeNull();
      expect(within(peek).getByText("Opens its page.")).toBeDefined();
    });

    it.each([
      ["no factory status has arrived", undefined],
      ["its project's status has not arrived", factoryStatus("p2", {})],
    ])("lists a build session whose run's status is unknown without saying it is stuck: %s", async (_, statuses) => {
      const { dialog, input } = await open(withFactory(fleet(stuck, settings()), statuses));
      fireEvent.change(input, { target: { value: "fac/12-1" } });
      const peek = within(dialog).getByRole("region", { name: "Preview of fac/12-1" });
      expect(within(peek).getByText("An opus session. Ended. It resumes through its run.")).toBeDefined();
      expect(within(peek).queryByText(/Stuck|factory:ready/)).toBeNull();
      expect(within(dialog).queryByRole("button", { name: /^Resume/ })).toBeNull();
    });

    it("lists no build session of a run that is not stuck", async () => {
      const { dialog, input } = await open(withFactory(fleet(stuck, settings()), factoryStatus("p1", { [RUN]: [] })));
      fireEvent.change(input, { target: { value: "fac/12-1" } });
      expect(within(dialog).queryByRole("region", { name: "Preview of fac/12-1" })).toBeNull();
    });
  });

  it("has no preview on a narrow screen, and reads nothing for one", async () => {
    wide = false;
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      const { dialog } = await open();
      await act(() => vi.advanceTimersByTimeAsync(2 * PEEK_REST));
      expect(within(dialog).queryByRole("region", { name: /Preview/ })).toBeNull();
      expect(urls.filter((u) => u.includes("/trail") || u.includes("/changes"))).toEqual([]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("heads a renamed session by its name, with its workspace and model under it, and does not quote the name as what it was asked", async () => {
    const renamed = fleet(
      records.map((r) => (r.kind === "session" && r.body.id === "s1" ? { ...r, body: { ...r.body, name: "login fix" } } : r)),
      twoMachines,
      briefs,
    );
    const { dialog, input } = await open(renamed);
    toLogin(input);
    const peek = within(dialog).getByRole("region", { name: "Preview of fix login / opus" });
    expect(within(peek).getByRole("heading", { level: 3 }).textContent).toBe("login fix");
    expect(within(peek).getByText("fix login / opus")).toBeDefined();
    expect(within(peek).queryByText("Asked")).toBeNull();
    expect(within(peek).queryByText("“login fix”")).toBeNull();
    expect(await within(peek).findByText("“Fix the login redirect”")).toBeDefined();
  });

  describe("on a phone, beside a row's actions", () => {
    beforeEach(() => {
      wide = false;
    });

    async function actable(shown: MachineView[]) {
      const view = await renderApp(
        withFleet(
          <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
            <JumpPalette machines={shown} open onOpenChange={() => {}} onCreate={() => {}} />
          </TerminalActions>,
          { machines: shown },
        ),
      );
      view.client.setQueryData(machineQuery.queryKey, ME);
      const dialog = await screen.findByRole("dialog", { name: "Jump to" });
      return { dialog, input: within(dialog).getByRole("combobox") };
    }

    it("shows a session's preview above its actions, with what Claude said, its last turn and its workspace's changes, and drops it on going back", async () => {
      const { dialog, input } = await actable(machines);
      fireEvent.click(within(dialog).getByRole("button", { name: "Actions for fix login / opus" }));
      const peek = within(dialog).getByRole("region", { name: "Preview of fix login / opus" });
      const list = within(dialog).getByRole("listbox", { name: "Actions for fix login / opus" });
      expect(peek.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(within(peek).getByText("Ready")).toBeDefined();
      expect(within(peek).getByText(/The redirect now keeps the query string/)).toBeDefined();
      expect(await within(peek).findByText("1 command · 1 edit")).toBeDefined();
      expect(await within(peek).findByText("+3")).toBeDefined();
      expect(within(list).getAllByRole("option")[0].textContent).toBe("Open");

      fireEvent.keyDown(input, { key: "Backspace" });
      expect(within(dialog).queryByRole("region", { name: /Preview/ })).toBeNull();
    });

    it("shows an ended session's preview above Resume, with when it ended and until when it can be resumed, and not what Enter on its row does", async () => {
      const DAY = 24 * 60 * 60 * 1000;
      const r = session(ME, "s5", "w1", "t5", "failed", { since: Date.now() - 2 * DAY, name: "auth spike" });
      const shown = fleet([sample(ME, 1), ...records, terminal(ME, "t5", "w1", "exited", { deleted: true }), { ...r, body: { ...r.body, conversation: "c-s5" } } as AnyRecord], twoMachines, briefs);
      const { dialog, input } = await actable(shown);
      fireEvent.change(input, { target: { value: "auth spike" } });
      fireEvent.keyDown(input, { key: "Tab" });
      const peek = within(dialog).getByRole("region", { name: "Preview of auth spike" });
      expect(within(peek).getByText("Ended 2d ago")).toBeDefined();
      expect(within(peek).getByText(/^An opus session\. You can resume it until .+\.$/)).toBeDefined();
      expect(within(peek).queryByText(/Opens its page/)).toBeNull();
      expect(within(peek).queryByRole("list", { name: "Tab lists" })).toBeNull();
      expect(within(within(dialog).getByRole("listbox", { name: "Actions for fix login / auth spike" })).getAllByRole("option")[0].textContent).toBe("Resume");
    });
  });
});
