import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Changes, HeldUp, LiveRun, Project, SessionState, TerminalState } from "../api";
import type { AttentionItem } from "../attention/attention";
import type { MachineView, WorkspaceView } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { heldUp, liveRun, ME } from "../test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "../test-utils";
import { FlowCard } from "./FlowCard";
import { FlowPeek } from "./FlowPeek";
import type { Column, FlowCard as Placed, FlowTerminal } from "./place";

const panes = vi.hoisted(() => ({ seen: [] as Record<string, unknown>[] }));

vi.mock("../TerminalPane", () => ({
  TerminalPane: (props: Record<string, unknown>) => {
    panes.seen.push(props);
    return <div data-testid="pane" data-terminal={String(props.id)} data-look={String(props.look)} />;
  },
}));

const MIN = 60_000;
const CLAIMED = new Date(2026, 11, 12, 9, 5).getTime();
const BUILT = CLAIMED + 47 * MIN;
const GATED = BUILT + 13 * MIN;

const projects: Project[] = [{ id: "p0", name: "alpha", repo: "https://github.com/o/r" }];

const studio: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };
const elsewhere: MachineView = { id: "m2", name: "foundry-mini", listed: true, status: "online", sample: null, workspaces: [] };

function view(extra: Partial<WorkspaceView> = {}): WorkspaceView {
  return { id: "w1", name: "login-fix", branch: "login-fix", base: "main", project: "alpha", projectId: "p0", sessions: [], shells: [], ...extra };
}

const sessionRow = (state: SessionState, extra: Partial<Extract<FlowTerminal, { kind: "session" }>> = {}): FlowTerminal => ({
  kind: "session",
  terminal: "t1",
  session: "s1",
  state,
  model: "opus",
  machine: studio,
  workspace: "w1",
  ...extra,
});

const shellRow = (state: TerminalState): FlowTerminal => ({ kind: "shell", terminal: "t2", state, exitCode: null, machine: studio, workspace: "w1" });

function placed(extra: Partial<Placed> = {}): Placed {
  const lead = sessionRow("working");
  return {
    key: "k",
    kind: "manual",
    column: "building",
    project: "p0",
    title: "login-fix",
    workspaces: [{ workspace: view(), machine: studio }],
    terminals: [lead, shellRow("running")],
    lead,
    items: [],
    feedbackWaiting: false,
    dead: false,
    waitsForGateSlot: false,
    blocked: false,
    ...extra,
  };
}

function runCard(item: Partial<LiveRun>, column: Column, extra: Partial<Placed> = {}): Placed {
  const run = liveRun({ run: "o__r__42__1", title: "Fix the login", claimed_at: CLAIMED, built_at: BUILT, gate_at: GATED, ...item });
  return placed({ key: run.run, kind: "run", column, issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: run.title, run: { item: run }, ...extra });
}

const noShell: ShellValue = {
  openJump: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

async function peek(card: Placed, opts: { connected?: boolean; here?: string; onClose?: (held: boolean) => void; shell?: Partial<ShellValue> } = {}) {
  const onClose = opts.onClose ?? vi.fn();
  const shown = await renderApp(
    withFleet(
      <Shell.Provider value={{ ...noShell, ...opts.shell }}>
        <FlowPeek card={card} projects={projects} here={"here" in opts ? opts.here : ME} onClose={onClose} />
      </Shell.Provider>,
      { connected: opts.connected ?? true },
    ),
    "/",
  );
  return { ...shown, drawer: screen.getByRole("complementary"), onClose };
}

const clock = (ms: number) => {
  const at = new Date(ms);
  return `${String(at.getHours()).padStart(2, "0")}:${String(at.getMinutes()).padStart(2, "0")}`;
};

const stage = (name: string) => document.querySelector(`[data-stage="${name}"]`) as HTMLElement;
const stageDot = (name: string) => stage(name).querySelector("[data-dot]") as HTMLElement;
const stageTime = (name: string) => stage(name).querySelector("[data-time]")?.textContent ?? null;
const stageLine = (name: string) => stage(name).querySelector("[data-line]") as HTMLElement | null;
const rows = () => within(screen.getByRole("list", { name: "Terminals" })).queryAllByRole("listitem");

beforeEach(() => {
  panes.seen = [];
  fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) });
});

afterEach(() => vi.unstubAllGlobals());

describe("flow peek drawer", () => {
  it("is a 540 px drawer on the right over the page with a flow-border left edge and the flow-shadow shadow", async () => {
    const { drawer } = await peek(placed());
    for (const c of ["absolute", "right-0", "w-[540px]", "border-l", "border-(--flow-border)", "shadow-[-12px_0_40px_var(--flow-shadow)]"]) expect(drawer.className).toContain(c);
  });
});

describe("flow peek header", () => {
  it("shows the chip, the issue and PR links, esc, a close button and the title in Inter 20 semibold", async () => {
    const onClose = vi.fn();
    const { drawer } = await peek(runCard({ step: "pr-open", pr_url: "https://github.com/o/r/pull/7" }, "merge", { prUrl: "https://github.com/o/r/pull/7" }), { onClose });
    expect(within(drawer).getByText("AL")).toBeDefined();
    expect(within(drawer).getByRole("link", { name: "#42" }).getAttribute("href")).toBe("https://github.com/o/r/issues/42");
    expect(within(drawer).getByRole("link", { name: "PR #7" }).getAttribute("href")).toBe("https://github.com/o/r/pull/7");
    expect(within(drawer).getByText("esc")).toBeDefined();
    const title = within(drawer).getByRole("heading", { name: "Fix the login" });
    for (const c of ["font-flow", "text-[20px]", "font-semibold"]) expect(title.className).toContain(c);
    fireEvent.click(within(drawer).getByRole("button", { name: "Close peek" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("says on close whether the keyboard was inside it, so the board knows whether to take the keyboard back", async () => {
    const onClose = vi.fn();
    const { drawer } = await peek(placed(), { onClose });
    const close = within(drawer).getByRole("button", { name: "Close peek" });
    close.focus();
    fireEvent.click(close);
    expect(onClose).toHaveBeenLastCalledWith(true);
    const outside = document.body.appendChild(document.createElement("button"));
    outside.focus();
    fireEvent.click(close);
    expect(onClose).toHaveBeenLastCalledWith(false);
    outside.remove();
  });

  it("closes on Esc pressed inside it and keeps the key from the terminal", async () => {
    const onClose = vi.fn();
    await peek(placed(), { onClose });
    const reached = vi.fn();
    const pane = screen.getByTestId("pane");
    pane.addEventListener("keydown", reached);
    const pressed = fireEvent.keyDown(pane, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(pressed).toBe(false);
    expect(reached).not.toHaveBeenCalled();
  });

  it("leaves Esc to a text box outside it", async () => {
    const onClose = vi.fn();
    await peek(placed(), { onClose });
    const box = document.createElement("input");
    document.body.append(box);
    fireEvent.keyDown(box, { key: "Escape" });
    box.remove();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("leaves Esc to the Stop confirm it opened", async () => {
    const onClose = vi.fn();
    const { drawer } = await peek(runCard({ step: "building" }, "building"), { onClose });
    fireEvent.click(within(drawer).getByRole("button", { name: "Stop" }));
    const confirm = await screen.findByRole("dialog");
    fireEvent.keyDown(confirm, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
  });

  it("closes on Esc pressed on the board", async () => {
    const onClose = vi.fn();
    await peek(placed(), { onClose });
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("stays open on an Esc something on the board already handled", async () => {
    const onClose = vi.fn();
    await peek(placed(), { onClose });
    const handled = (event: KeyboardEvent) => event.preventDefault();
    document.body.addEventListener("keydown", handled);
    fireEvent.keyDown(document.body, { key: "Escape" });
    document.body.removeEventListener("keydown", handled);
    expect(onClose).not.toHaveBeenCalled();
  });
});

describe("flow peek stage track", () => {
  const cases: [string, boolean, Column, string][] = [
    ["claimed", false, "building", "Claimed"],
    ["triage", false, "building", "Claimed"],
    ["building", false, "building", "Built"],
    ["building", false, "gate", "Gate"],
    ["pr-open", true, "gate", "Gate"],
    ["pr-open", false, "merge", "Merge"],
    ["pr-open", false, "need", "Merge"],
    ["pr-open", true, "need", "Gate"],
    ["building", false, "need", "Built"],
    ["claimed", false, "need", "Claimed"],
  ];

  it.each(cases)("for step %s gating %s in the %s column current is %s", async (step, gating, column, current) => {
    await peek(runCard({ step, gating }, column));
    const order = ["Claimed", "Built", "Gate", "Merge"];
    const at = order.indexOf(current);
    order.forEach((name, i) => {
      const dot = stageDot(name);
      if (i < at) {
        expect(dot.className).toContain("bg-(--flow-ok)");
        expect(stage(name).dataset.state).toBe("done");
      } else if (i === at) {
        expect(dot.className).toContain("bg-(--flow-warn)");
        expect(stage(name).dataset.state).toBe("current");
      } else {
        expect(dot.className).not.toMatch(/bg-\(--flow-(ok|warn)\)/);
        expect(dot.className).toContain("outline-(--flow-dim)");
        expect(stage(name).dataset.state).toBe("todo");
        expect(stageTime(name)).toBeNull();
      }
    });
    expect(stageLine("Claimed")).toBeNull();
    order.slice(1).forEach((name, i) => {
      const line = stageLine(name)?.className ?? "";
      if (i === at) {
        expect(line).toContain("border-dashed");
        expect(line).toContain("border-t-2");
        expect(line).toContain("border-(--flow-warn)");
      } else {
        expect(line).not.toContain("border-dashed");
        expect(line).not.toContain("flow-warn");
        expect(line).toContain("h-px");
        expect(line).toContain("bg-(--flow-border)");
      }
    });
  });

  it("reads Claimed → Built → Gate → Merge with HH:MM times in the browser's zone", async () => {
    await peek(runCard({ step: "pr-open" }, "merge"));
    expect(["Claimed", "Built", "Gate", "Merge"].map((name) => within(stage(name)).getByText(name))).toHaveLength(4);
    expect(stageTime("Claimed")).toBe(clock(CLAIMED));
    expect(stageTime("Built")).toBe(clock(BUILT));
    expect(stageTime("Gate")).toBe(clock(GATED));
    expect(stageTime("Merge")).toBeNull();
    expect(stageTime("Claimed")).toMatch(/^\d\d:\d\d$/);
  });

  it("reads now for the current Gate stage", async () => {
    await peek(runCard({ step: "pr-open", gating: true }, "gate"));
    expect(stageTime("Gate")).toBe("now");
    expect(stageTime("Built")).toBe(clock(BUILT));
  });

  it("shows a reached stage's dot with no time when its time is missing", async () => {
    await peek(runCard({ step: "pr-open", claimed_at: undefined, built_at: undefined }, "gate"));
    expect(stageDot("Claimed").className).toContain("bg-(--flow-ok)");
    expect(stageTime("Claimed")).toBeNull();
    expect(stageDot("Built").className).toContain("bg-(--flow-ok)");
    expect(stageTime("Built")).toBeNull();
    expect(stageTime("Gate")).toBe("now");
  });

  it("has no stage track for a manual workspace", async () => {
    await peek(placed());
    expect(screen.queryByRole("list", { name: "Stages" })).toBeNull();
  });
});

describe("flow peek workspace", () => {
  it("counts every terminal row, shells included, with the machine and the branch, and shows live while connected", async () => {
    const { drawer } = await peek(placed());
    expect(within(drawer).getByText("Workspace")).toBeDefined();
    expect(within(drawer).getByText("2 sessions · foundry-studio · login-fix")).toBeDefined();
    const live = within(drawer).getByText("live");
    expect((live.parentElement?.querySelector("[data-dot]") as HTMLElement).className).toContain("bg-(--flow-ok)");
  });

  it("says 1 session for a workspace with one terminal", async () => {
    const lead = sessionRow("working");
    const { drawer } = await peek(placed({ terminals: [lead], lead }));
    expect(within(drawer).getByText("1 session · foundry-studio · login-fix")).toBeDefined();
  });

  it("leaves the machine out of the workspace line when it is not known", async () => {
    const { drawer } = await peek(placed({ workspaces: [{ workspace: view(), machine: undefined }] }));
    expect(within(drawer).getByText("2 sessions · login-fix")).toBeDefined();
  });

  it("drops live while the event stream is not connected", async () => {
    const { drawer } = await peek(placed(), { connected: false });
    expect(within(drawer).queryByText("live")).toBeNull();
  });

  it("shows a session row with claude, its model and its state, and a shell row with shell and its state and no model", async () => {
    await peek(placed());
    const [session, shell] = rows();
    expect(within(session).getByText("claude")).toBeDefined();
    expect(within(session).getByText("opus")).toBeDefined();
    expect(within(session).getByText("Working")).toBeDefined();
    expect(session.querySelector("[data-icon=loader]")).not.toBeNull();
    expect(within(shell).getByText("shell")).toBeDefined();
    expect(within(shell).getByText("Open")).toBeDefined();
    expect(within(shell).queryByText("opus")).toBeNull();
    expect(shell.querySelector("[data-icon=square-terminal]")).not.toBeNull();
  });

  it("draws every row's name in flow-text, a shell's included, with no state dot, as the export's peek does", async () => {
    await peek(placed());
    const [session, shell] = rows();
    expect(within(session).getByText("claude").className).toContain("text-(--flow-text)");
    expect(within(shell).getByText("shell").className).toContain("text-(--flow-text)");
    expect(within(shell).getByText("shell").className).not.toContain("text-(--flow-muted)");
    expect(shell.querySelector("[data-dot]")).toBeNull();
  });

  it("starts with the most urgent row expanded on the live terminal in Flow type, with Attach", async () => {
    const waiting = sessionRow("waiting_for_you", { terminal: "t3", session: "s3" });
    await peek(placed({ terminals: [sessionRow("working"), shellRow("running"), waiting], lead: waiting }));
    const panesShown = screen.getAllByTestId("pane");
    expect(panesShown).toHaveLength(1);
    expect(panesShown[0].dataset.terminal).toBe("t3");
    expect(panesShown[0].dataset.look).toBe("flow");
    expect(panes.seen.at(-1)).toMatchObject({ id: "t3", here: true, workspace: "w1", changesOf: "w1" });
    expect(screen.getByRole("link", { name: "Attach" }).getAttribute("href")).toBe("/terminals/t3");
    expect(screen.getByRole("link", { name: "Attach" }).querySelector("[data-icon=terminal]")).not.toBeNull();
  });

  it("treats a relay session as on another machine, so its terminal takes no files and links no changes, as the terminal page does", async () => {
    const relay = sessionRow("working", { terminal: "t9", session: "s9", relay: true });
    await peek(placed({ terminals: [relay], lead: relay }));
    expect(panes.seen.at(-1)).toMatchObject({ id: "t9", here: false, workspace: undefined, changesOf: undefined });
  });

  it("does not take a terminal of no known machine for this one while this machine is not known yet", async () => {
    const unplaced = sessionRow("working", { machine: undefined });
    await peek(placed({ terminals: [unplaced], lead: unplaced }), { here: undefined });
    expect(panes.seen.at(-1)).toMatchObject({ here: false });
  });

  it("draws the loader icon on a session row whatever its state", async () => {
    const idle = sessionRow("idle");
    await peek(placed({ terminals: [idle, shellRow("running")], lead: idle }));
    expect(rows()[0].querySelector("[data-icon=loader]")).not.toBeNull();
  });

  it("expands another row when it is clicked", async () => {
    await peek(placed());
    expect(screen.getByTestId("pane").dataset.terminal).toBe("t1");
    fireEvent.click(within(rows()[1]).getByRole("button"));
    const shown = screen.getAllByTestId("pane");
    expect(shown).toHaveLength(1);
    expect(shown[0].dataset.terminal).toBe("t2");
    expect(panes.seen.at(-1)).toMatchObject({ id: "t2", command: true });
    expect(screen.getByRole("link", { name: "Attach" }).getAttribute("href")).toBe("/terminals/t2");
  });

  it("draws every session row's loader still, busy or idle", async () => {
    const idle = sessionRow("idle", { terminal: "t3", session: "s3" });
    await peek(placed({ terminals: [sessionRow("working"), sessionRow("starting", { terminal: "t4", session: "s4" }), idle], lead: idle }));
    const loaders = rows().map((row) => row.querySelector("[data-icon=loader] svg"));
    expect(loaders).toHaveLength(3);
    for (const svg of loaders) {
      expect(svg).not.toBeNull();
      expect(svg?.getAttribute("class") ?? "").not.toContain("flow-activity-spin");
      expect(svg?.getAttribute("class") ?? "").not.toContain("animate-spin");
    }
  });

  it("follows the card's terminals: a row that appears expands, and a row that leaves gives way to the most urgent", async () => {
    let swap: (card: Placed) => void = () => {};
    function Moving({ first }: { first: Placed }) {
      const [card, setCard] = useState(first);
      swap = setCard;
      return <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />;
    }
    const claimed = runCard({ step: "building" }, "building", { terminals: [], lead: undefined });
    await renderApp(withFleet(<Shell.Provider value={noShell}><Moving first={claimed} /></Shell.Provider>), "/");
    expect(screen.queryByTestId("pane")).toBeNull();
    const lead = sessionRow("working");
    act(() => swap({ ...claimed, terminals: [lead, shellRow("running")], lead }));
    expect(screen.getByTestId("pane").dataset.terminal).toBe("t1");
    fireEvent.click(within(rows()[1]).getByRole("button"));
    expect(screen.getByTestId("pane").dataset.terminal).toBe("t2");
    act(() => swap({ ...claimed, terminals: [lead], lead }));
    expect(screen.getByTestId("pane").dataset.terminal).toBe("t1");
  });

  it("says read-only while the gate runs", async () => {
    await peek(runCard({ step: "pr-open", gating: true, holds_gate: true }, "gate"));
    expect(screen.getByText("read-only while the gate runs")).toBeDefined();
    expect(panes.seen.at(-1)).toMatchObject({ readOnly: true });
  });

  it("does not say read-only before the run gates", async () => {
    await peek(runCard({ step: "building" }, "building"));
    expect(screen.queryByText("read-only while the gate runs")).toBeNull();
    expect(panes.seen.at(-1)).toMatchObject({ readOnly: false });
  });

  it("says No workspace on this fleet with no rows for a run with no workspace here", async () => {
    await peek(runCard({ step: "building" }, "building", { workspaces: [], terminals: [], lead: undefined }));
    expect(screen.getByText("No workspace on this fleet")).toBeDefined();
    expect(screen.queryByRole("list", { name: "Terminals" })).toBeNull();
    expect(screen.queryByTestId("pane")).toBeNull();
  });
});

describe("flow peek manual pull request and empty workspace", () => {
  it("links a manual card's pull request in its header", async () => {
    const { drawer } = await peek(placed({ column: "merge", workspaces: [{ workspace: view({ branch: "fac/1270-1" }), machine: studio }], prUrl: "https://github.com/o/r/pull/1441" }));
    const pr = within(drawer).getByRole("link", { name: "PR #1441" });
    expect(pr.getAttribute("href")).toBe("https://github.com/o/r/pull/1441");
    expect(pr.className).toContain("text-(--flow-ok)");
  });

  it("says No terminals in this workspace, as the no-workspace line looks, for a workspace with no terminal rows", async () => {
    await peek(placed({ column: "merge", terminals: [], lead: undefined }));
    const line = screen.getByText("No terminals in this workspace");
    expect(line.tagName).toBe("P");
    expect(line.className).toBe("text-xs text-(--flow-dim)");
    expect(screen.queryByRole("list", { name: "Terminals" })).toBeNull();
    expect(screen.queryByTestId("pane")).toBeNull();
    expect(screen.queryByText("No workspace on this fleet")).toBeNull();
  });

  it("does not say No terminals in this workspace while the workspace has a terminal row", async () => {
    await peek(placed({ terminals: [shellRow("running")], lead: undefined }));
    expect(rows()).toHaveLength(1);
    expect(screen.queryByText("No terminals in this workspace")).toBeNull();
  });
});

describe("ended gate session row", () => {
  it("lists no row for the run's ended gate session and does not count it", async () => {
    const gate = { workspace: view({ id: "w9", name: "fac/42-1-g1" }), machine: studio };
    const card = runCard({ step: "building", gating: true }, "gate", { workspaces: [{ workspace: view(), machine: studio }, gate], ended: { workspace: "w9", state: "finished", model: "opus", since: GATED } });
    const { drawer } = await peek(card);
    expect(rows()).toHaveLength(2);
    expect(within(screen.getByRole("list", { name: "Terminals" })).queryByText("gate")).toBeNull();
    expect(within(drawer).getByText("2 sessions · foundry-studio · login-fix")).toBeDefined();
  });
});

describe("flow peek changes", () => {
  const changes: Changes = {
    base: "main",
    commits: [],
    files: [
      { path: "a.ts", from: null, status: "modified", added: 10, removed: 3, uncommitted: false, patch: null },
      { path: "b.ts", from: null, status: "added", added: 2, removed: null, uncommitted: true, patch: null },
    ],
  };

  it("reads the first workspace's changes on this machine", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, changes) });
    await peek(placed());
    await waitFor(() => expect(screen.getByText("+12 −3 · 2 files")).toBeDefined());
    expect(daemon.reads.some((r) => r.url === "/api/workspaces/w1/changes")).toBe(true);
  });

  it("says 1 file when one file changed", async () => {
    fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { ...changes, files: changes.files.slice(0, 1) }) });
    await peek(placed());
    await waitFor(() => expect(screen.getByText("+10 −3 · 1 file")).toBeDefined());
  });

  it("reads nothing and shows nothing for a workspace on another machine", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, changes) });
    await peek(placed({ workspaces: [{ workspace: view(), machine: elsewhere }] }));
    await new Promise((done) => setTimeout(done, 20));
    expect(screen.queryByText(/files$/)).toBeNull();
    expect(daemon.reads.some((r) => r.url.endsWith("/changes"))).toBe(false);
  });

  it("reads no changes for a relay workspace this machine owns, as the terminal page does", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, changes) });
    const relay = sessionRow("working", { terminal: "t9", session: "s9", workspace: "w1", relay: true });
    await peek(placed({ terminals: [relay], lead: relay }));
    await new Promise((done) => setTimeout(done, 20));
    expect(daemon.reads.some((r) => r.url.endsWith("/changes"))).toBe(false);
  });

  it("reads no changes for a workspace of no known machine while this machine is not known yet", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, changes) });
    await peek(placed({ workspaces: [{ workspace: view(), machine: undefined }] }), { here: undefined });
    await new Promise((done) => setTimeout(done, 20));
    expect(daemon.reads.some((r) => r.url.endsWith("/changes"))).toBe(false);
  });
});

describe("flow peek footer", () => {
  it("opens the lead terminal from Open workspace and shows the key hint", async () => {
    const { drawer } = await peek(placed());
    expect(within(drawer).getByRole("link", { name: "Open workspace" }).getAttribute("href")).toBe("/terminals/t1");
    expect(within(drawer).getByText("space peek · ↵ open · J/K next card")).toBeDefined();
  });

  it("sets the key hint in the flow hint font token", async () => {
    const { drawer } = await peek(placed());
    const hint = within(drawer).getByText("space peek · ↵ open · J/K next card");
    expect(hint.className.split(/\s+/)).toContain("font-flow-hint");
    expect(hint.className).not.toContain("JetBrains_Mono");
  });

  it("drops the key hint on a phone, where there is no keyboard to press it on, so Open workspace keeps one line", async () => {
    const { drawer } = await peek(placed());
    expect(within(drawer).getByText("space peek · ↵ open · J/K next card").className.split(/\s+/)).toContain("max-md:hidden");
    expect(within(drawer).getByRole("link", { name: "Open workspace" }).className.split(/\s+/)).toContain("shrink-0");
  });

  it("shows Stop with today's confirm for a live run", async () => {
    await peek(runCard({ step: "building" }, "building"));
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByRole("button", { name: "Stop #42" })).toBeDefined();
  });

  it("shows Stop for a gating run, which is still at its building step", async () => {
    await peek(runCard({ step: "building", gating: true }, "gate"));
    expect(screen.getByRole("button", { name: "Stop" })).toBeDefined();
  });

  it("has no Stop for a manual workspace", async () => {
    await peek(placed());
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("has no Stop for a live run past its building step, as the factory slots list has none", async () => {
    await peek(runCard({ step: "pr-open" }, "merge"));
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("has no Stop for a live run before its building step", async () => {
    await peek(runCard({ step: "claimed" }, "building"));
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("has no Stop for a held run", async () => {
    const item = heldUp({ run: "o__r__42__1", kind: "stuck" });
    await peek(placed({ key: item.run, kind: "run", column: "need", issue: 42, run: { item, held: item.kind } }));
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });
});

describe("flow peek need you and merge", () => {
  const PR = "https://github.com/o/r/pull/7";

  const item = (kind: string, extra: Partial<AttentionItem> = {}): AttentionItem => ({
    id: "i1",
    kind,
    project: null,
    machine: ME,
    machine_name: "foundry-studio",
    what: "Something happened: the detail of it",
    todo: "do it",
    terminal: null,
    issue_url: null,
    pr_url: null,
    retryable: false,
    ...extra,
  });

  const onFleet = () => {
    const workspace = view({ id: "w9", name: "fac-42-1", branch: "fac/42-1" });
    return { workspace, machine: { ...studio, workspaces: [workspace] } };
  };

  const held = (up: HeldUp, items: AttentionItem[], extra: Partial<Placed> = {}): Placed =>
    placed({ key: up.run, kind: "run", column: "need", issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: "Fix the login", run: { item: up, held: up.kind }, items, workspaces: [onFleet()], terminals: [], lead: undefined, ...extra });

  const reasonIn = (drawer: HTMLElement) => drawer.querySelector("[data-reason]") as HTMLElement | null;
  const actionsIn = (drawer: HTMLElement) => [...drawer.querySelectorAll("[data-actions] > *")].map((e) => e.textContent);
  const above = (first: Element, second: Element) => (first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
  const workspaceHeading = (drawer: HTMLElement) => within(drawer).getByRole("heading", { name: "Workspace" });

  it("shows a needs-info run's reason in warn, wrapping with no clamp, first in the body above Workspace", async () => {
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "Which base branch should this land on?" }), [item("run_needs_info")]));
    const reason = reasonIn(drawer);
    expect(reason?.textContent).toBe("Which base branch should this land on?");
    expect(reason?.className).toContain("text-(--flow-warn)");
    for (const clamp of ["truncate", "line-clamp", "whitespace-nowrap"]) expect(reason?.className).not.toContain(clamp);
    expect(above(reason as HTMLElement, workspaceHeading(drawer))).toBe(true);
    expect(above(within(drawer).getByRole("heading", { name: "Fix the login" }), reason as HTMLElement)).toBe(true);
  });

  it("shows a stuck run's reason in err", async () => {
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "stuck", reason: "gate red three times" }), [item("run_stuck")]));
    expect(reasonIn(drawer)?.textContent).toBe("gate red three times");
    expect(reasonIn(drawer)?.className).toContain("text-(--flow-err)");
  });

  it("shows the card's own buttons under the reason and above Workspace, and Retry on a retryable stuck run posts the retry", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes), "POST /api/attention/:id/retry": () => json(200, {}) });
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "stuck", reason: "gate red three times" }), [item("run_stuck", { id: "r1", retryable: true })]));
    expect(actionsIn(drawer)).toEqual(["Retry", "Changes"]);
    const retry = within(drawer).getByRole("button", { name: "Retry" });
    expect(above(reasonIn(drawer) as HTMLElement, retry)).toBe(true);
    expect(above(retry, workspaceHeading(drawer))).toBe(true);
    fireEvent.click(retry);
    await waitFor(() => expect(daemon.reads.some((c) => c.method === "POST" && c.url === "/api/attention/r1/retry")).toBe(true));
  });

  it("shows why a refused Retry failed under the buttons", async () => {
    fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes), "POST /api/attention/:id/retry": () => json(409, { error: "the run already moved on" }) });
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "stuck" }), [item("run_stuck", { id: "r1", retryable: true })]));
    fireEvent.click(within(drawer).getByRole("button", { name: "Retry" }));
    const alert = await within(drawer).findByRole("alert");
    expect(alert.textContent).toBe("the run already moved on");
    expect(alert.className).toContain("text-(--flow-err)");
  });

  it("opens the changes of a held-up run's workspace on the fleet from Changes", async () => {
    const openChanges = vi.fn();
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "needs_info" }), [item("run_needs_info")]), { shell: { openChanges } });
    fireEvent.click(within(drawer).getByRole("button", { name: "Changes" }));
    expect(openChanges).toHaveBeenCalledWith("w9");
  });

  it("shows a needs-info run with no workspace on the fleet its reason alone, then No workspace on this fleet", async () => {
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "Which base branch?" }), [item("run_needs_info")], { workspaces: [] }));
    const reason = reasonIn(drawer) as HTMLElement;
    expect(reason.textContent).toBe("Which base branch?");
    expect(drawer.querySelector("[data-actions]")).toBeNull();
    for (const name of ["Retry", "Changes", "Dismiss", "Close terminal", "Merge"]) expect(within(drawer).queryByRole("button", { name })).toBeNull();
    expect(within(drawer).queryByRole("link", { name: "Open" })).toBeNull();
    const none = within(drawer).getByText("No workspace on this fleet");
    expect(above(workspaceHeading(drawer), none)).toBe(true);
    expect(above(reason, none)).toBe(true);
  });

  it("shows a waiting session's question and Open on a manual Need you card's peek", async () => {
    const session = { id: "s1", model: "opus", name: "claude", state: "waiting_for_you" as const, terminal: "t1", said: "Which base branch?\n\nI found two." };
    const workspace = view({ sessions: [session] });
    const machine = { ...studio, workspaces: [workspace] };
    const lead = sessionRow("waiting_for_you", { machine });
    const { drawer } = await peek(placed({ column: "need", workspaces: [{ workspace, machine }], terminals: [lead], lead, items: [item("session_waiting", { terminal: "t1" })] }));
    expect(reasonIn(drawer)?.textContent).toBe("Which base branch?");
    expect(reasonIn(drawer)?.className).toContain("text-(--flow-warn)");
    expect(actionsIn(drawer)).toEqual(["Open"]);
    expect(within(drawer).getByRole("link", { name: "Open" }).getAttribute("href")).toBe("/terminals/t1");
    expect(within(drawer).getByRole("link", { name: "Open workspace" }).getAttribute("href")).toBe("/terminals/t1");
  });

  const ready = () => runCard({ run: "o__r__42__1", step: "pr-open", pr_url: PR }, "merge", { prUrl: PR });

  it("shows Merge and Open PR on a Ready for merge run, first in the body above Workspace", async () => {
    const { drawer } = await peek(ready());
    const merge = within(drawer).getByRole("button", { name: "Merge" });
    expect(merge.className).toContain("bg-(--flow-ok)");
    const open = within(drawer).getByRole("link", { name: "Open PR" });
    expect(open.getAttribute("href")).toBe(PR);
    expect(open.getAttribute("target")).toBe("_blank");
    expect(above(merge, workspaceHeading(drawer))).toBe(true);
    expect(reasonIn(drawer)).toBeNull();
  });

  it("asks Merge PR #<n>? before it merges, then posts the merge and reads Merged", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) }, json(200, { merged: true }));
    const { drawer } = await peek(ready());
    fireEvent.click(within(drawer).getByRole("button", { name: "Merge" }));
    const dialog = screen.getByRole("dialog", { name: "Merge PR #7?" });
    expect(daemon.calls).toEqual([]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Merge" }));
    const merged = await within(drawer).findByRole("button", { name: "Merged" });
    expect((merged as HTMLButtonElement).disabled).toBe(true);
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", "/api/factory/runs/o__r__42__1/merge"]]);
  });

  it("shows a refused merge in err under Merge", async () => {
    fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) }, json(409, { error: "the gate has not passed on this pull request's head" }));
    const { drawer } = await peek(ready());
    fireEvent.click(within(drawer).getByRole("button", { name: "Merge" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    const alert = await within(drawer).findByRole("alert");
    expect(alert.textContent).toContain("the gate has not passed on this pull request's head");
    expect(alert.className).toContain("text-(--flow-err)");
  });

  it("shows no reason and no card button on a Building run's peek", async () => {
    const { drawer } = await peek(runCard({ step: "building", pr_url: PR }, "building", { prUrl: PR }));
    expect(reasonIn(drawer)).toBeNull();
    expect(drawer.querySelector("[data-actions]")).toBeNull();
    for (const name of ["Merge", "Retry", "Changes", "Dismiss", "Close terminal"]) expect(within(drawer).queryByRole("button", { name })).toBeNull();
    expect(within(drawer).queryByRole("link", { name: "Open PR" })).toBeNull();
    expect(within(drawer).queryByRole("link", { name: "Open" })).toBeNull();
  });
});

describe("flow peek and card share their actions", () => {
  const PR = "https://github.com/o/r/pull/7";
  const CHANGES = { "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) };

  const stuckItem: AttentionItem = { id: "r1", kind: "run_stuck", project: null, machine: ME, machine_name: "foundry-studio", what: "Run stuck: gate red", todo: "look", terminal: null, issue_url: null, pr_url: null, retryable: true };

  const stuck = (): Placed => placed({ key: "o__r__42__1", kind: "run", column: "need", issue: 42, title: "Fix the login", run: { item: heldUp({ run: "o__r__42__1", kind: "stuck" }), held: "stuck" }, items: [stuckItem], workspaces: [], terminals: [], lead: undefined });

  const ready = () => runCard({ run: "o__r__42__1", step: "pr-open", pr_url: PR }, "merge", { prUrl: PR });

  async function both(card: Placed) {
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <FlowCard card={card} now={CLAIMED} projects={projects} machines={[studio]} typical={undefined} />
          <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />
        </Shell.Provider>,
        { connected: true },
      ),
      "/",
    );
    return { board: screen.getByRole("article"), drawer: screen.getByRole("complementary") };
  }

  it("reads Merged and is disabled on the card once the peek has merged, so the card cannot post the merge again", async () => {
    const daemon = fakeDaemon(CHANGES, json(200, { merged: true }));
    const { board, drawer } = await both(ready());
    fireEvent.click(within(drawer).getByRole("button", { name: "Merge" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    await within(drawer).findByRole("button", { name: "Merged" });
    const onCard = await within(board).findByRole("button", { name: "Merged" });
    expect((onCard as HTMLButtonElement).disabled).toBe(true);
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", "/api/factory/runs/o__r__42__1/merge"]]);
  });

  it("shows a merge the peek was refused on the card as well", async () => {
    fakeDaemon(CHANGES, json(409, { error: "the gate has not passed on this pull request's head" }));
    const { board, drawer } = await both(ready());
    fireEvent.click(within(drawer).getByRole("button", { name: "Merge" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    await within(drawer).findByRole("alert");
    expect((await within(board).findByRole("alert")).textContent).toContain("the gate has not passed on this pull request's head");
  });

  it("clears a refused merge from both when Merge is pressed again", async () => {
    fakeDaemon(CHANGES, json(409, { error: "the gate has not passed on this pull request's head" }));
    const { board, drawer } = await both(ready());
    fireEvent.click(within(drawer).getByRole("button", { name: "Merge" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    await within(board).findByRole("alert");
    fireEvent.click(within(board).getByRole("button", { name: "Merge" }));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it("disables the card's Retry while the peek's retry is in flight, and shows a refused retry on both", async () => {
    let refuse: (r: Response) => void = () => {};
    fakeDaemon({ ...CHANGES, "POST /api/attention/:id/retry": () => new Promise<Response>((done) => (refuse = done)) });
    const { board, drawer } = await both(stuck());
    fireEvent.click(within(drawer).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect((within(board).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(true));
    act(() => refuse(json(409, { error: "the run already moved on" })));
    expect((await within(board).findByRole("alert")).textContent).toBe("the run already moved on");
    expect(within(drawer).getByRole("alert").textContent).toBe("the run already moved on");
    expect((within(board).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
  });

  async function twoCards(a: Placed, b: Placed) {
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <FlowCard card={a} now={CLAIMED} projects={projects} machines={[studio]} typical={undefined} />
          <FlowCard card={b} now={CLAIMED} projects={projects} machines={[studio]} typical={undefined} />
          <FlowPeek card={a} projects={projects} here={ME} onClose={() => {}} />
        </Shell.Provider>,
        { connected: true },
      ),
      "/",
    );
    return { drawer: screen.getByRole("complementary"), other: screen.getByRole("article", { name: b.title }) };
  }

  const readyOther = () => runCard({ run: "o__r__43__1", title: "Fix the logout", step: "pr-open", pr_url: "https://github.com/o/r/pull/8" }, "merge", { prUrl: "https://github.com/o/r/pull/8", issue: 43 });

  it("keeps another run's Merge enabled and clear when this run merges or is refused", async () => {
    let answer: (r: Response) => void = () => {};
    fakeDaemon(CHANGES, new Promise<Response>((done) => (answer = done)), json(200, { merged: true }));
    const { drawer, other } = await twoCards(ready(), readyOther());
    const merge = () => {
      fireEvent.click(within(drawer).getByRole("button", { name: "Merge" }));
      fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    };
    merge();
    await waitFor(() => expect((within(drawer).getByRole("button", { name: "Merge" }) as HTMLButtonElement).disabled).toBe(true));
    expect((within(other).getByRole("button", { name: "Merge" }) as HTMLButtonElement).disabled).toBe(false);
    act(() => answer(json(409, { error: "the gate has not passed on this pull request's head" })));
    await within(drawer).findByRole("alert");
    expect(within(other).queryByRole("alert")).toBeNull();
    merge();
    await within(drawer).findByRole("button", { name: "Merged" });
    const theirs = within(other).getByRole("button", { name: "Merge" }) as HTMLButtonElement;
    expect(theirs.disabled).toBe(false);
    expect(within(other).queryByRole("alert")).toBeNull();
  });

  it("keeps another card's Retry enabled and clear while this card's retry is in flight and when it is refused", async () => {
    let refuse: (r: Response) => void = () => {};
    fakeDaemon({ ...CHANGES, "POST /api/attention/:id/retry": () => new Promise<Response>((done) => (refuse = done)) });
    const otherItem: AttentionItem = { ...stuckItem, id: "r2" };
    const otherCard = placed({ key: "o__r__43__1", kind: "run", column: "need", issue: 43, title: "Fix the logout", run: { item: heldUp({ run: "o__r__43__1", kind: "stuck" }), held: "stuck" }, items: [otherItem], workspaces: [], terminals: [], lead: undefined });
    const { drawer, other } = await twoCards(stuck(), otherCard);
    fireEvent.click(within(drawer).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect((within(drawer).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(true));
    expect((within(other).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
    act(() => refuse(json(409, { error: "the run already moved on" })));
    await within(drawer).findByRole("alert");
    expect(within(other).queryByRole("alert")).toBeNull();
    expect((within(other).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("flow refused action forgotten once its card is gone", () => {
  const PR = "https://github.com/o/r/pull/7";
  const CHANGES = { "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) };
  const stuckItem: AttentionItem = { id: "r1", kind: "run_stuck", project: null, machine: ME, machine_name: "foundry-studio", what: "Run stuck: gate red", todo: "look", terminal: null, issue_url: null, pr_url: null, retryable: true };
  const stuck = (): Placed => placed({ key: "o__r__42__1", kind: "run", column: "need", issue: 42, title: "Fix the login", run: { item: heldUp({ run: "o__r__42__1", kind: "stuck" }), held: "stuck" }, items: [stuckItem], workspaces: [], terminals: [], lead: undefined });
  const ready = () => runCard({ run: "o__r__42__1", step: "pr-open", pr_url: PR }, "merge", { prUrl: PR });

  function Board({ card }: { card: Placed }) {
    const [shown, setShown] = useState({ card: true, peek: true });
    return (
      <Shell.Provider value={noShell}>
        <button type="button" onClick={() => setShown((s) => ({ ...s, peek: false }))}>
          Hide peek
        </button>
        <button type="button" onClick={() => setShown({ card: false, peek: false })}>
          Leave
        </button>
        <button type="button" onClick={() => setShown({ card: true, peek: false })}>
          Come back
        </button>
        {shown.card && <FlowCard card={card} now={CLAIMED} projects={projects} machines={[studio]} typical={undefined} />}
        {shown.peek && <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />}
      </Shell.Provider>
    );
  }

  async function board(card: Placed) {
    await renderApp(withFleet(<Board card={card} />, { connected: true }), "/");
  }

  const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

  it("keeps a refused retry on the card after the peek closes, and drops it once the card has gone and comes back", async () => {
    fakeDaemon({ ...CHANGES, "POST /api/attention/:id/retry": () => json(409, { error: "the run already moved on" }) });
    await board(stuck());
    fireEvent.click(within(screen.getByRole("complementary")).getByRole("button", { name: "Retry" }));
    await within(screen.getByRole("article")).findByRole("alert");
    press("Hide peek");
    expect(within(screen.getByRole("article")).getByRole("alert").textContent).toBe("the run already moved on");
    press("Leave");
    press("Come back");
    expect(within(screen.getByRole("article")).queryByRole("alert")).toBeNull();
    expect((within(screen.getByRole("article")).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("keeps a refused merge on the card after the peek closes, and drops it once the card has gone and comes back", async () => {
    fakeDaemon(CHANGES, json(409, { error: "the gate has not passed on this pull request's head" }));
    await board(ready());
    fireEvent.click(within(screen.getByRole("complementary")).getByRole("button", { name: "Merge" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
    await within(screen.getByRole("article")).findByRole("alert");
    press("Hide peek");
    expect(within(screen.getByRole("article")).getByRole("alert").textContent).toContain("the gate has not passed on this pull request's head");
    press("Leave");
    press("Come back");
    expect(within(screen.getByRole("article")).queryByRole("alert")).toBeNull();
    expect((within(screen.getByRole("article")).getByRole("button", { name: "Merge" }) as HTMLButtonElement).disabled).toBe(false);
  });
});
