import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { type QueryClient, useMutation, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type AnyRecord, type Changes, type HeldUp, type LiveRun, type Mark, type Project, type SessionState, type RunFinding, type RunFindings, startShell, type TerminalState } from "../api";
import type { AttentionItem } from "../attention/attention";
import { archiveOf } from "../Archive";
import { emptyState, type MachineView, type ShellView, type WorkspaceView } from "../fleet";
import { Shell, type ShellValue } from "../pages";
import { TerminalActions, useTerminalActions } from "../TerminalMenu";
import { heldUp, liveRun, ME } from "../test-fixtures";
import { fakeDaemon as daemonWith, json, renderApp, type Routes, withFleet } from "../test-utils";
import type { RunQueue, RunRuling } from "../generated/wire";
import { FlowCard } from "./FlowCard";
import { FactoryContext } from "../factory";
import { FlowPeek } from "./FlowPeek";
import { forgetPeekDrafts } from "./peekDraft";
import type { Column, FlowCard as Placed, FlowSession, FlowShadow, FlowTerminal } from "./place";
import { RECENT_KEY, recordViewed } from "./recent";

const panes = vi.hoisted(() => ({ seen: [] as Record<string, unknown>[] }));

vi.mock("../TerminalPane", () => ({
  TerminalPane: (props: Record<string, unknown>) => {
    panes.seen.push(props);
    return <div data-testid="pane" data-terminal={String(props.id)} data-look={String(props.look)} />;
  },
}));

const fakeDaemon = (routes: Routes, ...answers: (Response | Promise<Response>)[]) => daemonWith({ "POST /api/sessions/:id/trail": () => json(200, { steps: [] satisfies Mark[] }), ...routes }, ...answers);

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
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

async function peek(card: Placed, opts: { connected?: boolean; here?: string; onClose?: (held: boolean) => void; shell?: Partial<ShellValue>; fleet?: Parameters<typeof withFleet>[1] } = {}) {
  const onClose = opts.onClose ?? vi.fn();
  const shown = await renderApp(
    withFleet(
      <Shell.Provider value={{ ...noShell, ...opts.shell }}>
        <FlowPeek card={card} projects={projects} here={"here" in opts ? opts.here : ME} onClose={onClose} />
      </Shell.Provider>,
      { connected: opts.connected ?? true, ...opts.fleet },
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
  forgetPeekDrafts();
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

describe("the last screen of a session that ends while its row is open in the peek", () => {
  let swap: (card: Placed, records?: AnyRecord[]) => void = () => {};
  let client: QueryClient;
  const machinesOf = (card: Placed): MachineView[] => [{ ...studio, workspaces: card.workspaces.map((w) => w.workspace) }];
  function Moving({ first }: { first: Placed }) {
    client = useQueryClient();
    const [{ card, records }, set] = useState<{ card: Placed; records: AnyRecord[] }>({ card: first, records: [] });
    swap = (next, rest = []) => act(() => set({ card: next, records: rest }));
    return withFleet(
      <Shell.Provider value={noShell}>
        <FlowPeek key={card.key} card={card} projects={projects} here={ME} onClose={() => {}} />
      </Shell.Provider>,
      { connected: true, machines: machinesOf(card), state: { ...emptyState, synced: true, records } },
    );
  }
  const show = (first: Placed) => renderApp(<Moving first={first} />, "/");
  const gate = view({ id: "w2", name: "fac/42-1-g1", setup: "t2", sessions: [{ id: "s5", model: "opus", name: "gate", state: "working", terminal: "t5" }], shells: [{ id: "t2", name: "setup", state: "running", exitCode: null }] });
  const gater = sessionRow("working", { terminal: "t5", session: "s5", workspace: "w2" });
  const setup: FlowTerminal = { ...shellRow("running"), workspace: "w2" };
  const builder = sessionRow("idle");
  const own = { workspace: view({ sessions: [{ id: "s1", model: "opus", name: "sonnet", state: "idle", terminal: "t1" }] }), machine: studio };
  const gating = (extra: Partial<Placed> = {}) =>
    runCard({ step: "pr-open", gating: true, holds_gate: true }, "gate", { workspaces: [own, { workspace: gate, machine: studio }], terminals: [builder, gater, setup], lead: builder, ...extra });
  const after = (extra: Partial<Placed> = {}) => gating({ column: "merge", workspaces: [own], terminals: [builder], ...extra });
  const pane = () => screen.getByTestId("pane").dataset.terminal;
  const kept = () => (panes.seen.at(-1) as { kept?: unknown }).kept;
  const openRow = (terminal: string) => {
    const at = ["t1", "t5", "t2"].indexOf(terminal);
    fireEvent.click(within(rows()[at]).getAllByRole("button")[0]);
    expect(pane()).toBe(terminal);
  };

  it("keeps the row in its place when its terminal and workspace go and the card moves on, and opens no other", async () => {
    await show(gating());
    openRow("t5");
    expect(kept()).toBeUndefined();
    swap(after());
    expect(pane()).toBe("t5");
    expect(kept()).toMatchObject({ workspace: "fac/42-1-g1" });
    expect(rows()).toHaveLength(2);
    expect(within(rows()[1]).getByTestId("pane")).toBeDefined();
    const busy = sessionRow("waiting_for_you", { terminal: "t7", session: "s7" });
    swap(after({ column: "need", terminals: [busy, builder], lead: busy }));
    expect(pane()).toBe("t5");
    swap(after({ column: "merge", workspaces: [], terminals: [], lead: undefined }));
    expect(pane()).toBe("t5");
    expect(screen.queryByText("No workspace on this fleet")).toBeNull();
  });

  it("stays on the row the peek opened with while the lead moves, and through its end", async () => {
    await show(gating({ lead: gater }));
    expect(pane()).toBe("t5");
    const quiet = sessionRow("idle", { terminal: "t5", session: "s5", workspace: "w2" });
    swap(gating({ terminals: [builder, quiet, setup], lead: builder }));
    expect(pane()).toBe("t5");
    expect(kept()).toBeUndefined();
    const reviewer = sessionRow("working", { terminal: "t8", session: "s8", workspace: "w2" });
    const reviewed = { ...gate, sessions: [{ ...gate.sessions[0], id: "s8", terminal: "t8" }] };
    swap(gating({ workspaces: [own, { workspace: reviewed, machine: studio }], terminals: [builder, reviewer, setup], lead: reviewer }));
    expect(pane()).toBe("t5");
    expect(kept()).toMatchObject({ workspace: "fac/42-1-g1" });
    swap(after());
    expect(pane()).toBe("t5");
  });

  it("still reads Failed once the terminal of a session that failed is gone", async () => {
    await show(gating());
    openRow("t5");
    swap(gating({ terminals: [builder, sessionRow("failed", { terminal: "t5", session: "s5", workspace: "w2" }), setup] }));
    expect(within(rows()[1]).getByText("Failed")).toBeDefined();
    swap(after());
    expect(pane()).toBe("t5");
    expect(within(rows()[1]).getByText("Failed")).toBeDefined();
  });

  it("goes to the lead once a settled row it kept is forgotten or expires", async () => {
    await show(gating());
    openRow("t5");
    swap(after({ terminals: [builder, sessionRow("finished", { terminal: "t5", session: "s5", workspace: "w2", settled: true })] }));
    expect(pane()).toBe("t5");
    swap(after());
    expect(pane()).toBe("t1");
    expect(kept()).toBeUndefined();
    expect(rows()).toHaveLength(1);
  });

  it("has one Resume, on the kept row, which tells its last screen to draw none", async () => {
    await show(gating());
    openRow("t5");
    const record = { kind: "session", owner: ME, version: 3, deleted: false, body: { id: "s5", workspace: "w2", terminal: "t5", model: "opus", state: "finished", name: "gate", since: Date.now(), conversation: "c5" } } as AnyRecord;
    swap(after(), [record]);
    expect(kept()).toBeDefined();
    expect(screen.getAllByRole("button", { name: "Resume" })).toEqual([within(rows()[1]).getByRole("button", { name: "Resume" })]);
    expect(panes.seen.at(-1)).toMatchObject({ id: "t5", resumeOnRow: true });
  });

  it("offers a kept terminal's controls only while it is still listed, and never calls it read-only", async () => {
    const controls = () => within(rows()[1]).queryByRole("group", { name: "Terminal actions" });
    const readOnly = () => within(rows()[1]).queryByText("read-only while the gate runs");
    await show(gating());
    openRow("t5");
    expect(readOnly()).not.toBeNull();
    swap(gating({ terminals: [builder, sessionRow("finished", { terminal: "t5", session: "s5", workspace: "w2", settled: true }), setup] }));
    expect(kept()).toBeDefined();
    expect(controls()).not.toBeNull();
    expect(readOnly()).toBeNull();
    cleanup();
    await show(gating());
    openRow("t5");
    swap(after());
    expect(kept()).toBeDefined();
    expect(controls()).toBeNull();
  });

  it("hands the kept terminal the same screen on every render", async () => {
    await show(gating());
    openRow("t5");
    swap(after());
    const first = kept();
    expect(first).toBeDefined();
    swap(after());
    expect(kept()).toBe(first);
  });

  it("lets the row go once the person opens another", async () => {
    await show(gating());
    openRow("t5");
    swap(after());
    fireEvent.click(within(rows()[0]).getAllByRole("button")[0]);
    expect(pane()).toBe("t1");
    expect(kept()).toBeUndefined();
    expect(rows()).toHaveLength(1);
  });

  it("lets the row go when the peek turns to another card", async () => {
    await show(gating());
    openRow("t5");
    swap(after());
    swap(placed({ key: "other" }));
    expect(pane()).toBe("t1");
    swap(after());
    expect(pane()).toBe("t1");
    expect(rows()).toHaveLength(1);
  });

  it("keeps the row of a session with a conversation as it settles, and a settled row opened later keeps nothing", async () => {
    await show(gating());
    openRow("t5");
    const settled = sessionRow("finished", { terminal: "t5", session: "s5", workspace: "w2", settled: true });
    swap(after({ terminals: [builder, settled] }));
    expect(pane()).toBe("t5");
    expect(kept()).toMatchObject({ workspace: "fac/42-1-g1" });
    expect(rows()).toHaveLength(2);
    fireEvent.click(within(rows()[0]).getAllByRole("button")[0]);
    fireEvent.click(within(rows()[1]).getAllByRole("button")[0]);
    expect(pane()).toBe("t5");
    expect(kept()).toBeUndefined();
  });

  it("follows the session into its new terminal when it is resumed", async () => {
    await show(gating());
    openRow("t5");
    const back = sessionRow("working", { terminal: "t9", session: "s5", workspace: "w2" });
    swap(after({ terminals: [builder, sessionRow("finished", { terminal: "t5", session: "s5", workspace: "w2", settled: true })] }));
    swap(gating({ terminals: [builder, back] }));
    expect(pane()).toBe("t9");
    expect(kept()).toBeUndefined();
    expect(rows()).toHaveLength(2);
  });

  it("follows the session into its new terminal while its old row is still listed", async () => {
    await show(gating());
    openRow("t5");
    const old = sessionRow("finished", { terminal: "t5", session: "s5", workspace: "w2", settled: true });
    swap(after({ terminals: [builder, old] }));
    expect(pane()).toBe("t5");
    swap(gating({ terminals: [builder, old, sessionRow("working", { terminal: "t9", session: "s5", workspace: "w2" })] }));
    expect(pane()).toBe("t9");
    expect(kept()).toBeUndefined();
  });

  it("lets the row of a session without a conversation go when its workspace is archived from this page", async () => {
    await show(gating());
    openRow("t5");
    act(() => void client.getMutationCache().build(client, { ...archiveOf("w2"), mutationFn: () => new Promise<null>(() => {}) }).execute(false));
    swap(after());
    expect(pane()).toBe("t1");
    expect(rows()).toHaveLength(1);
  });

  it("keeps a factory setup terminal, and lets a person's own shell go to the lead", async () => {
    await show(gating());
    openRow("t2");
    swap(after());
    expect(pane()).toBe("t2");
    expect(kept()).toMatchObject({ workspace: "fac/42-1-g1" });
    cleanup();
    await show(placed({ lead: sessionRow("working") }));
    fireEvent.click(within(rows()[1]).getAllByRole("button")[0]);
    expect(pane()).toBe("t2");
    swap(placed({ terminals: [sessionRow("working")] }));
    expect(pane()).toBe("t1");
  });

  it("offers no terminal actions, steps or read-only note on a row whose session is gone", async () => {
    await show(gating());
    openRow("t5");
    expect(screen.getByText("read-only while the gate runs")).toBeDefined();
    swap(gating({ workspaces: [own], terminals: [builder] }));
    expect(pane()).toBe("t5");
    expect(screen.queryByText("read-only while the gate runs")).toBeNull();
    expect(within(rows()[1]).getAllByRole("button")).toHaveLength(1);
  });

  it("keeps a shadow council's seat under its council when the council goes", async () => {
    const seat = sessionRow("working", { terminal: "t8", session: "s8", workspace: "w8" });
    const shadow = { workspace: "w8", number: 1, seats: [seat] } as FlowShadow;
    const council = { workspace: view({ id: "w8", name: "shadow" }), machine: studio };
    await show(gating({ workspaces: [own, council], terminals: [builder], shadows: [shadow] }));
    fireEvent.click(within(screen.getByRole("list", { name: "Shadow council 1" })).getAllByRole("button")[0]);
    expect(pane()).toBe("t8");
    swap(after({ shadows: [] }));
    expect(pane()).toBe("t8");
    expect(within(screen.getByRole("list", { name: "Shadow council 1" })).getByTestId("pane")).toBeDefined();
    expect(rows()).toHaveLength(1);
  });
});

describe("flow peek header", () => {
  it("shows the chip, the issue and PR links, esc, a close button and the title in Inter 20 semibold", async () => {
    const onClose = vi.fn();
    const { drawer } = await peek(runCard({ step: "pr-open", pr_url: "https://github.com/o/r/pull/7" }, "merge", { prUrl: "https://github.com/o/r/pull/7" }), { onClose });
    expect(within(drawer).getByText("AL")).toBeDefined();
    expect(within(drawer).getAllByRole("link", { name: "#42" })[0].getAttribute("href")).toBe("https://github.com/o/r/issues/42");
    expect(within(drawer).getAllByRole("link", { name: "PR #7" })[0].getAttribute("href")).toBe("https://github.com/o/r/pull/7");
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

describe("flow peek foot", () => {
  it("stays at the bottom of the drawer while the body scrolls under it", async () => {
    await peek(placed());
    const foot = document.querySelector("[data-peek-foot]") as HTMLElement;
    for (const c of ["sticky", "bottom-0", "bg-(--flow-bg)"]) expect(foot.className.split(" ")).toContain(c);
  });
});

describe("flow peek rows without the lanes (#3018)", () => {
  const ran: Mark = { kind: "tool", tool: "Bash", text: "$ npm test", at: Date.now() - MIN };
  const trails: Routes = { "POST /api/sessions/:id/trail": () => json(200, { steps: [ran] }) };

  it.each(["starting", "working", "idle", "waiting_for_you", "finished", "failed", "stuck", "unreachable"] as SessionState[])("shows a %s session's screen and controls with nothing between them, and reads no trail", async (state) => {
    const daemon = fakeDaemon(trails);
    const lead = sessionRow(state);
    const { drawer } = await peek(runCard({ step: "building" }, "building", { lead, terminals: [lead] }));
    const pane = within(rows()[0]).getByTestId("pane");
    expect(pane.nextElementSibling).toBe(within(rows()[0]).getByRole("group", { name: "Terminal actions" }));
    expect(within(drawer).queryByRole("region", { name: /has done/ })).toBeNull();
    expect(within(drawer).queryByRole("slider")).toBeNull();
    expect(daemon.reads.some((r) => r.url.endsWith("/trail"))).toBe(false);
  });

  it("does not ask for the steps of a session its run has settled", async () => {
    const daemon = fakeDaemon(trails);
    const lead = sessionRow("finished", { settled: true });
    await peek(runCard({ step: "building" }, "building", { lead, terminals: [lead] }));
    expect(rows()).toHaveLength(1);
    expect(daemon.reads.some((r) => r.url.endsWith("/trail"))).toBe(false);
  });
});

describe("flow peek Resume on a terminal's row (#3018)", () => {
  const DAY = 24 * 60 * MIN;
  const record = (body: Record<string, unknown> = {}): AnyRecord => ({
    kind: "session",
    owner: ME,
    version: 3,
    deleted: false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state: "finished", name: null, since: Date.now() - 5 * MIN, conversation: "c1", ...body },
  });
  const show = (session: AnyRecord, { machine = studio, lost = false, state = "finished" as SessionState } = {}) => {
    const lead = sessionRow(state, { machine, since: Date.now() - 5 * MIN });
    return peek(placed({ lead, terminals: [lead, shellRow("running")] }), {
      fleet: { state: { ...emptyState, synced: true, records: [session] }, machines: [machine], link: { tries: 0, retry: () => {}, ...(lost && { lostAt: Date.now() }) } },
    });
  };
  const resume = () => within(rows()[0]).getByRole<HTMLButtonElement>("button", { name: "Resume" });
  const opener = (row: HTMLElement) => row.querySelector<HTMLButtonElement>("button[aria-expanded]")!;

  it("has Resume beside the age, outside the button that opens the row, whether or not the row is open", async () => {
    fakeDaemon({});
    await show(record());
    expect(opener(rows()[0]).getAttribute("aria-expanded")).toBe("true");
    expect(within(opener(rows()[0])).getByText("5m")).toBeTruthy();
    expect(opener(rows()[0]).nextElementSibling).toBe(resume());
    fireEvent.click(opener(rows()[1]));
    expect(opener(rows()[0]).getAttribute("aria-expanded")).toBe("false");
    expect(opener(rows()[0]).nextElementSibling).toBe(resume());
    expect(within(rows()[1]).queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("wears the peek's outlined button look, 40 px high on a phone", async () => {
    fakeDaemon({});
    await show(record());
    expect(resume().className).toBe(within(rows()[0]).getByRole("link", { name: "Attach" }).className);
    expect(resume().className.split(" ")).toEqual(expect.arrayContaining(["outline-1", "max-md:h-10", "shrink-0"]));
  });

  it.each([
    ["is live", record({ state: "idle" }), "idle"],
    ["has no conversation", record({ conversation: "" }), "finished"],
    ["is past its 7 days", record({ since: Date.now() - 8 * DAY }), "finished"],
    ["is a factory build session", record({ run: "o__r__42__1" }), "finished"],
  ] as [string, AnyRecord, SessionState][])("has no Resume when the session %s", async (_name, session, state) => {
    fakeDaemon({});
    await show(session, { state });
    expect(rows()).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
  });

  it("reads Resuming… and is disabled until the call answers, leaves the row as it is, then opens the new terminal", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>((resolve) => (answer = resolve)) });
    const { router } = await show(record());
    fireEvent.click(opener(rows()[1]));
    fireEvent.click(resume());
    const waiting = await within(rows()[0]).findByRole<HTMLButtonElement>("button", { name: "Resuming…" });
    expect(waiting.disabled).toBe(true);
    expect(opener(rows()[0]).getAttribute("aria-expanded")).toBe("false");
    expect(router.state.location.pathname).toBe("/");
    await act(async () => answer(json(200, { terminal: "t9" })));
    await waitFor(() => expect(router.state.location.pathname).toBe("/terminals/t9"));
    expect(daemon.reads.filter((r) => r.url.endsWith("/unsettle"))).toEqual([{ url: "/api/sessions/s1/unsettle", method: "POST", body: undefined }]);
  });

  it.each([404, 409])("shows the reason of a %i under the row and offers Resume again", async (status) => {
    const reason = "The branch login-fix is checked out in another worktree";
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(status, { error: reason }) });
    const { router } = await show(record());
    fireEvent.click(resume());
    const said = await within(rows()[0]).findByRole("alert");
    expect(said.textContent).toBe(reason);
    expect(opener(rows()[0]).parentElement!.nextElementSibling).toBe(said);
    expect(resume().disabled).toBe(false);
    expect(router.state.location.pathname).toBe("/");
  });

  it("is disabled, and says why, while the owner is offline", async () => {
    fakeDaemon({});
    await show(record(), { machine: { ...studio, status: "offline" } });
    expect(resume().disabled).toBe(true);
    expect(resume().title).toBe("Its machine is unreachable");
  });

  it("is disabled while this page has lost its daemon, with no title about the machine", async () => {
    fakeDaemon({});
    await show(record(), { lost: true });
    expect(resume().disabled).toBe(true);
    expect(resume().title).toBe("");
  });

  const unsettles = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((r) => r.url.endsWith("/unsettle"));
  const hosted: { deliver?: (session: AnyRecord) => void; setOpen?: (open: boolean) => void } = {};
  function Board({ first }: { first: AnyRecord }) {
    const [session, deliver] = useState(first);
    const [open, setOpen] = useState(true);
    useEffect(() => {
      Object.assign(hosted, { deliver, setOpen });
    }, []);
    const lead = sessionRow("finished", { since: Date.now() - 5 * MIN });
    const card = placed({ lead, terminals: [lead] });
    return withFleet(
      <Shell.Provider value={noShell}>{open && <FlowPeek card={card} projects={projects} here={ME} onClose={() => setOpen(false)} />}</Shell.Provider>,
      { state: { ...emptyState, synced: true, records: [session] }, machines: [studio] },
    );
  }
  const shut = () => {
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByRole("complementary")).toBeNull();
  };
  const reopen = () => act(() => hosted.setOpen!(true));

  it("still reads Resuming… when the peek is closed and opened while the call runs, and then shows its refusal", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>((resolve) => (answer = resolve)) });
    await renderApp(<Board first={record()} />);
    fireEvent.click(resume());
    await within(rows()[0]).findByRole("button", { name: "Resuming…" });
    shut();
    reopen();
    expect(within(rows()[0]).getByRole<HTMLButtonElement>("button", { name: "Resuming…" }).disabled).toBe(true);
    await act(async () => answer(json(409, { error: "Another worktree has it" })));
    expect((await within(rows()[0]).findByRole("alert")).textContent).toBe("Another worktree has it");
    expect(resume().disabled).toBe(false);
    expect(unsettles(daemon)).toHaveLength(1);
  });

  it("shows a refusal that came while the peek was closed, until Resume is pressed again", async () => {
    const answers: ((response: Response) => void)[] = [];
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>((resolve) => answers.push(resolve)) });
    await renderApp(<Board first={record()} />);
    fireEvent.click(resume());
    await waitFor(() => expect(answers).toHaveLength(1));
    shut();
    await act(async () => answers[0](json(409, { error: "Another worktree has it" })));
    reopen();
    expect(within(rows()[0]).getByRole("alert").textContent).toBe("Another worktree has it");
    fireEvent.click(resume());
    await waitFor(() => expect(answers).toHaveLength(2));
    expect(within(rows()[0]).queryByRole("alert")).toBeNull();
  });

  it("still shows, ten minutes later, a refusal that came while the peek was closed", async () => {
    const sent = unanswered();
    const daemon = fakeDaemon({ "POST /api/sessions/:id/unsettle": sent.route });
    await renderApp(<Board first={record()} />);
    fireEvent.click(resume());
    await waitFor(() => expect(unsettles(daemon)).toHaveLength(1));
    await longBefore(async () => {
      shut();
      await sent.answer(json(409, { error: "Another worktree has it" }));
    });
    reopen();
    expect(within(rows()[0]).getByRole("alert").textContent).toBe("Another worktree has it");
  });

  it("keeps the reason of a 410 when the session then loses its conversation, and the row keeps the keyboard", async () => {
    fakeDaemon({ "POST /api/sessions/:id/unsettle": () => json(410, { error: "The conversation is gone" }) });
    await renderApp(<Board first={record()} />);
    fireEvent.click(resume());
    await within(rows()[0]).findByRole("alert");
    const held = opener(rows()[0]);
    held.focus();
    act(() => hosted.deliver!({ ...record({ conversation: undefined }), version: 4 } as AnyRecord));
    expect(within(rows()[0]).queryByRole("button", { name: "Resume" })).toBeNull();
    expect(within(rows()[0]).getByRole("alert").textContent).toBe("The conversation is gone");
    expect(document.activeElement).toBe(held);
  });

  it("keeps the keyboard on the row when its session ends and Resume appears", async () => {
    fakeDaemon({});
    await renderApp(<Board first={record({ state: "working" })} />);
    const held = opener(rows()[0]);
    held.focus();
    act(() => hosted.deliver!({ ...record(), version: 4 } as AnyRecord));
    expect(resume()).toBeTruthy();
    expect(document.activeElement).toBe(held);
  });

  it("waits for a resume of the same session started elsewhere on the page, and sends no second one", async () => {
    const daemon = fakeDaemon({ "POST /api/sessions/:id/unsettle": () => new Promise<Response>(() => {}) });
    const Elsewhere = () => {
      const at = useTerminalActions();
      return <button onClick={() => void at?.resume("s1", "login-fix")}>Elsewhere</button>;
    };
    const lead = sessionRow("finished", { since: Date.now() - 5 * MIN });
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
            <Elsewhere />
            <FlowPeek card={placed({ lead, terminals: [lead] })} projects={projects} here={ME} onClose={vi.fn()} />
          </TerminalActions>
        </Shell.Provider>,
        { state: { ...emptyState, synced: true, records: [record()] }, machines: [studio] },
      ),
    );
    fireEvent.click(screen.getByRole("button", { name: "Elsewhere" }));
    const waiting = await within(rows()[0]).findByRole<HTMLButtonElement>("button", { name: "Resuming…" });
    expect(waiting.disabled).toBe(true);
    fireEvent.click(waiting);
    await waitFor(() => expect(unsettles(daemon)).toHaveLength(1));
  });

  it("tells the open terminal that its row has Resume, so it draws none", async () => {
    fakeDaemon({});
    await show(record());
    expect(panes.seen.at(-1)).toMatchObject({ id: "t1", resumeOnRow: true });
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

  it("shows no live tag over No workspace on this fleet, though the event stream is connected", async () => {
    const { drawer } = await peek(runCard({ step: "building" }, "building", { workspaces: [], terminals: [], lead: undefined }));
    expect(within(drawer).getByText("No workspace on this fleet")).toBeDefined();
    expect(within(drawer).queryByText("live")).toBeNull();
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

  describe("the light theme", () => {
    it("draws a session row's loader through flow-warn-icon and a shell row's icon without it", async () => {
      await peek(placed());
      const [session, shell] = rows();
      expect(session.querySelector("[data-icon=loader] svg")?.getAttribute("class")?.split(" ")).toContain("flow-warn-icon");
      expect(shell.querySelector("[data-icon=square-terminal] svg")?.getAttribute("class") ?? "").not.toContain("flow-warn-icon");
    });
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
    const pr = within(drawer).getAllByRole("link", { name: "PR #1441" })[0];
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

describe("a council review's seats in the peek", () => {
  it("lists each seat by its own label among the run's sessions, and calls a gate session gate", async () => {
    const gate = { workspace: view({ id: "w9", name: "fac/12-1-g1" }), machine: studio };
    const seat = (id: string, council?: string) => sessionRow("working", { session: id, terminal: `t-${id}`, workspace: "w9", ...(council && { council }) });
    const terminals = [seat("c1", "correctness 1"), seat("c2", "correctness 2"), seat("c3", "intent"), seat("g")];
    await peek(runCard({ step: "building", gating: true }, "gate", { workspaces: [gate], terminals, lead: terminals[0] }));
    expect(rows().map((row) => within(row).getAllByRole("button")[0].textContent)).toEqual(["correctness 1opusWorking", "correctness 2opusWorking", "intentopusWorking", "gateopusWorking"]);
  });
});

const councilSeat = (name: string, k: number) => sessionRow("working", { session: `${name}${k}`, terminal: `t-${name}${k}`, workspace: `x${k}`, seat: name }) as FlowSession;
const council = (k: number): FlowShadow => {
  const seats = ["correctness", "shipping risk", "intent"].map((name) => councilSeat(name, k));
  return { number: k, workspace: `x${k}`, seats, top: seats[0] };
};

describe("shadow councils in the peek", () => {
  const group = (k: number) => screen.getByRole("list", { name: `Shadow council ${k}` });
  const names = (list: HTMLElement) => within(list).getAllByRole("button", { expanded: false }).map((row) => row.textContent);

  it("groups the seats below the run's own terminals, which stay counted and open alone", async () => {
    const { drawer } = await peek(runCard({ step: "building" }, "building", { shadows: [council(1), council(2)] }));
    expect(within(drawer).getByText("2 sessions · foundry-studio · login-fix")).toBeDefined();
    for (const k of [1, 2]) {
      const head = within(drawer).getByRole("heading", { name: `Shadow council ${k}` });
      expect(within(head.parentElement as HTMLElement).getByText("decides nothing").className).toContain("text-(--flow-dim)");
      expect(names(group(k))).toEqual(["correctnessopusWorking", "shipping riskopusWorking", "intentopusWorking"]);
    }
    expect(rows()).toHaveLength(2);
    expect(within(rows()[0]).getByRole("button", { expanded: true }).textContent).toContain("claude");
    expect(rows()[1].compareDocumentPosition(group(1)) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(drawer).getByRole("link", { name: "Open workspace" }).getAttribute("href")).toBe("/terminals/t1");
  });

  it("opens a seat's terminal in its row", async () => {
    await peek(runCard({ step: "building" }, "building", { shadows: [council(1)] }));
    fireEvent.click(within(group(1)).getByRole("button", { name: /intent/ }));
    expect(within(group(1)).getByRole("button", { expanded: true }).textContent).toContain("intent");
    expect(panes.seen.at(-1)).toMatchObject({ id: "t-intent1" });
  });

  it("keeps a seat's terminal read-only while the run gates", async () => {
    await peek(runCard({ step: "building", gating: true }, "gate", { shadows: [council(1)] }));
    fireEvent.click(within(group(1)).getByRole("button", { name: /intent/ }));
    expect(panes.seen.at(-1)).toMatchObject({ id: "t-intent1", readOnly: true });
    expect(within(group(1)).getByText("read-only while the gate runs")).toBeDefined();
  });

  it("reads No workspace on this fleet over the groups of a run with no other workspace", async () => {
    const { drawer } = await peek(runCard({ step: "building" }, "building", { workspaces: [], terminals: [], lead: undefined, shadows: [council(1)] }));
    const none = within(drawer).getByText("No workspace on this fleet");
    expect(none.compareDocumentPosition(group(1)) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    for (const name of ["Changes", "New session", "New shell", "Archive"]) expect(within(drawer).queryByRole("button", { name })).toBeNull();
    expect(within(drawer).queryByRole("link", { name: "Open workspace" })).toBeNull();
  });

  it("shows a shadow's own card by name, with its seats in the one group", async () => {
    const own = council(1);
    const { drawer } = await peek(placed({ title: "Shadow council 1 · #12", workspaces: [{ workspace: view({ id: "x1", name: "fac/12-1-s1" }), machine: studio }], terminals: own.seats, lead: own.seats[0], shadows: [own] }));
    expect(within(drawer).getByRole("heading", { level: 2 }).textContent).toBe("Shadow council 1 · #12");
    expect(screen.queryByRole("list", { name: "Terminals" })).toBeNull();
    expect(within(drawer).queryByText("No terminals in this workspace")).toBeNull();
    expect(within(group(1)).getAllByRole("button", { name: /Working/ })).toHaveLength(3);
    expect(within(group(1)).getByRole("button", { expanded: true }).textContent).toContain("correctness");
  });

  it("lists a shell of a shadow's own card above the group, apart from the seats", async () => {
    const own = council(1);
    await peek(placed({ title: "Shadow council 1 · #12", workspaces: [{ workspace: view({ id: "x1", name: "fac/12-1-s1" }), machine: studio }], terminals: [...own.seats, shellRow("running")], lead: own.seats[0], shadows: [own] }));
    expect(rows()).toHaveLength(1);
    expect(rows()[0].textContent).toContain("shell");
    expect(rows()[0].compareDocumentPosition(group(1)) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(group(1)).getAllByRole("listitem")).toHaveLength(3);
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

describe("factory build session", () => {
  const STUCK = "Stuck. Resume it, or retry for a fresh run.";
  const ended = sessionRow("failed", { terminal: "t9", session: "s9", settled: true });
  const stuck = (extra: Partial<Placed>): Placed =>
    placed({ key: "o__r__42__1", kind: "run", column: "need", issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: "Fix the login", run: { item: heldUp({ run: "o__r__42__1", kind: "stuck", sessions: ["s9"], retryable: true, approved_at: "2026-12-01T00:00:00Z" }), held: "stuck" }, ...extra });

  it("shows a stuck run's ended build session as a row that says how to start a fresh run, counted with the others", async () => {
    const lead = sessionRow("idle");
    const { drawer } = await peek(stuck({ terminals: [ended, lead, shellRow("running")], lead }));
    expect(rows()).toHaveLength(3);
    expect(within(rows()[0]).getByText(STUCK)).toBeDefined();
    expect(within(rows()[1]).queryByText(STUCK)).toBeNull();
    expect(within(drawer).getByText("3 sessions · foundry-studio · login-fix")).toBeDefined();
  });

  it("names only Resume on a stuck run that offers no Retry", async () => {
    const item = heldUp({ run: "o__r__42__1", kind: "stuck", sessions: ["s9"], approved_at: "2026-12-01T00:00:00Z" });
    await peek(stuck({ terminals: [ended], lead: ended, run: { item, held: "stuck" } }));
    expect(within(rows()[0]).getByText("Stuck. Resume it.")).toBeDefined();
    expect(within(rows()[0]).queryByText(STUCK)).toBeNull();
  });

  it("says a stuck run that offers neither Resume nor Retry needs factory:ready", async () => {
    const item = heldUp({ run: "o__r__42__1", kind: "stuck", sessions: ["s9"], code: "text-changed-during-build", approved_at: "2026-12-01T00:00:00Z" });
    await peek(stuck({ terminals: [ended], lead: ended, run: { item, held: "stuck" } }));
    expect(within(rows()[0]).getByText("Stuck. Set factory:ready to start a fresh run.")).toBeDefined();
    expect(within(rows()[0]).queryByText(STUCK)).toBeNull();
  });

  it("shows the row when the run has no workspace on the fleet, and counts it", async () => {
    const { drawer } = await peek(stuck({ workspaces: [], terminals: [ended], lead: ended }));
    expect(rows()).toHaveLength(1);
    expect(within(rows()[0]).getByText(STUCK)).toBeDefined();
    expect(within(drawer).getByText("1 session")).toBeDefined();
    expect(within(drawer).queryByText("No workspace on this fleet")).toBeNull();
  });

  it("offers Resume with a message box once, and posts it to the run's resume route", async () => {
    const daemon = fakeDaemon({ "POST /api/factory/runs/:id/resume": () => json(200, { asked: true }) });
    const held = heldUp({ run: "o__r__42__1", kind: "stuck", sessions: ["s9"], approved_at: "2026-12-01T00:00:00Z" });
    const { drawer } = await peek(stuck({ terminals: [ended], lead: ended, run: { item: held, held: "stuck" }, resumable: true }));
    fireEvent.click(within(drawer).getByTestId("resume-run"));
    fireEvent.change(within(drawer).getByRole("textbox", { name: "Message for the resumed session" }), { target: { value: "go on" } });
    fireEvent.click(within(drawer).getByRole("button", { name: "Resume now" }));
    await within(drawer).findByText("Resume asked. The factory takes it up on its next pass.");
    expect(daemon.reads.filter((r) => /resume|settle/.test(r.url))).toEqual([{ url: "/api/factory/runs/o__r__42__1/resume", method: "POST", body: { message: "go on" } }]);
  });

  describe("a resume message that was not sent", () => {
    const MESSAGE = "Message for the resumed session";
    const RESUME = "POST /api/factory/runs/:id/resume";
    const resumable = (run = "o__r__42__1") =>
      stuck({ key: run, terminals: [ended], lead: ended, run: { item: heldUp({ run, kind: "stuck", sessions: ["s9"], approved_at: "2026-12-01T00:00:00Z" }), held: "stuck" }, resumable: true });
    const box = (within_: HTMLElement) => within(within_).queryByRole<HTMLTextAreaElement>("textbox", { name: MESSAGE });
    const type = (drawer: HTMLElement) => {
      fireEvent.click(within(drawer).getByTestId("resume-run"));
      fireEvent.change(box(drawer)!, { target: { value: "go on" } });
    };

    it("is there in its open box when the peek opens again, and takes no focus", async () => {
      fakeDaemon({});
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      expect(document.activeElement).toBe(box(shown.drawer()));
      shown.close();
      shown.open();
      expect(box(shown.drawer())?.value).toBe("go on");
      expect(document.activeElement).not.toBe(box(shown.drawer()));
    });

    it("opens no box on the run's card", async () => {
      fakeDaemon({});
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      expect(box(shown.board)).toBeNull();
      shown.close();
      expect(box(shown.board)).toBeNull();
    });

    it("stays with its run when the next run takes the card over", async () => {
      fakeDaemon({});
      const live = await peekLive(resumable());
      type(live.drawer());
      live.swap(resumable("o__r__42__2"));
      expect(box(live.drawer())).toBeNull();
      live.swap(resumable());
      expect(box(live.drawer())?.value).toBe("go on");
    });

    it("leaves the box closed after Cancel", async () => {
      fakeDaemon({});
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      fireEvent.click(within(shown.drawer()).getByRole("button", { name: "Cancel" }));
      shown.close();
      shown.open();
      expect(box(shown.drawer())).toBeNull();
      fireEvent.click(within(shown.drawer()).getByTestId("resume-run"));
      expect(box(shown.drawer())?.value).toBe("");
    });

    it("is gone once the resume was asked, even when the peek closed while it was on its way", async () => {
      const resuming = unanswered();
      const daemon = fakeDaemon({ [RESUME]: resuming.route });
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      fireEvent.click(within(shown.drawer()).getByRole("button", { name: "Resume now" }));
      await waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toHaveLength(1));
      shown.close();
      await resuming.answer(json(200, { asked: true }));
      cleanup();
      const { drawer } = await peek(resumable());
      expect(box(drawer)).toBeNull();
      fireEvent.click(within(drawer).getByTestId("resume-run"));
      expect(box(drawer)?.value).toBe("");
    });

    it("takes no change while a resume sent before the peek closed is on its way", async () => {
      const resuming = unanswered();
      const daemon = fakeDaemon({ [RESUME]: resuming.route });
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      fireEvent.click(within(shown.drawer()).getByRole("button", { name: "Resume now" }));
      await waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toHaveLength(1));
      shown.close();
      shown.open();
      expect(box(shown.drawer())?.value).toBe("go on");
      expect(box(shown.drawer())?.readOnly).toBe(true);
      for (const name of ["Resume now", "Cancel"]) expect(within(shown.drawer()).getByRole<HTMLButtonElement>("button", { name }).disabled).toBe(true);
      await resuming.answer(json(200, { asked: true }));
      await waitFor(() => expect(box(shown.drawer())).toBeNull());
    });

    it("says why a resume failed while the peek was closed, however long ago, and takes changes again", async () => {
      const resuming = unanswered();
      const daemon = fakeDaemon({ [RESUME]: resuming.route });
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      fireEvent.click(within(shown.drawer()).getByRole("button", { name: "Resume now" }));
      await waitFor(() => expect(daemon.reads.filter((r) => r.url.endsWith("/resume"))).toHaveLength(1));
      await failsLongBeforeReopening(shown, resuming);
      expect(await within(shown.drawer()).findByText("the write failed")).toBeDefined();
      expect([box(shown.drawer())?.value, box(shown.drawer())?.readOnly]).toEqual(["go on", false]);
      for (const name of ["Resume now", "Cancel"]) expect(within(shown.drawer()).getByRole<HTMLButtonElement>("button", { name }).disabled).toBe(false);
      fireEvent.click(within(shown.drawer()).getByRole("button", { name: "Resume now" }));
      await waitFor(() => expect(daemon.reads.filter((r) => r.url.endsWith("/resume"))).toHaveLength(2));
      expect(shown.calls(["run-resume"])).toHaveLength(1);
    });

    const ASKED = "Resume asked. The factory takes it up on its next pass.";
    const resumes = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((r) => r.url.endsWith("/resume"));
    const resumeNow = (drawer: HTMLElement) => fireEvent.click(within(drawer).getByRole("button", { name: "Resume now" }));

    it.each(["before", "after"])("offers Resume again on a run stuck again with the same reason, when the resume was asked %s the board was left", async (when) => {
      const resuming = unanswered();
      const daemon = fakeDaemon({ [RESUME]: resuming.route });
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      resumeNow(shown.drawer());
      await waitFor(() => expect(resumes(daemon)).toHaveLength(1));
      const asked = () => resuming.answer(json(200, { asked: true }));
      if (when === "before") {
        await asked();
        await within(shown.drawer()).findByText(ASKED);
      }
      await longBefore(async () => {
        shown.leave();
        if (when === "after") await asked();
      });
      shown.comeBack();
      expect(screen.queryByText(ASKED)).toBeNull();
      expect(within(shown.drawer()).getByTestId<HTMLButtonElement>("resume-run").disabled).toBe(false);
      type(shown.drawer());
      resumeNow(shown.drawer());
      await waitFor(() => expect(resumes(daemon)).toHaveLength(2));
    });

    it("still says a resume was asked when the board is opened again soon after", async () => {
      fakeDaemon({ [RESUME]: () => json(200, { asked: true }) });
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      resumeNow(shown.drawer());
      await within(shown.drawer()).findByText(ASKED);
      shown.leave();
      shown.comeBack();
      expect(within(shown.drawer()).getByText(ASKED)).toBeDefined();
      expect(within(shown.drawer()).getByTestId<HTMLButtonElement>("resume-run").disabled).toBe(true);
    });

    it("says why a resume failed when the board was left and opened again long after, until Cancel", async () => {
      fakeDaemon({ [RESUME]: () => json(500, { error: "the write failed" }) });
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      resumeNow(shown.drawer());
      await within(shown.drawer()).findByText("the write failed");
      await longBefore(shown.leave);
      shown.comeBack();
      expect(within(shown.drawer()).getByText("the write failed")).toBeDefined();
      expect(box(shown.drawer())?.value).toBe("go on");
      fireEvent.click(within(shown.drawer()).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByText("the write failed")).toBeNull());
      expect(shown.calls(["run-resume"])).toEqual([]);
    });

    it("forgets a failed resume asked on the card, which keeps no message, when the board is left", async () => {
      fakeDaemon({ [RESUME]: () => json(500, { error: "the write failed" }) });
      const shown = await besideItsCard(resumable());
      shown.close();
      fireEvent.click(within(shown.board).getByTestId("resume-run"));
      fireEvent.click(within(shown.board).getByRole("button", { name: "Resume now" }));
      await screen.findByText("the write failed");
      shown.leave();
      shown.comeBack();
      fireEvent.click(screen.getAllByTestId("resume-run")[0]!);
      expect(screen.getAllByRole("button", { name: "Resume now" }).length).toBeGreaterThan(0);
      expect(screen.queryByText("the write failed")).toBeNull();
    });

    it("is gone once the run was resumed from its card", async () => {
      fakeDaemon({ [RESUME]: () => json(200, { asked: true }) });
      const shown = await besideItsCard(resumable());
      type(shown.drawer());
      shown.close();
      fireEvent.click(within(shown.board).getByTestId("resume-run"));
      fireEvent.click(within(shown.board).getByRole("button", { name: "Resume now" }));
      await within(shown.board).findByText("Resume asked. The factory takes it up on its next pass.");
      cleanup();
      expect(box((await peek(resumable())).drawer)).toBeNull();
    });

    it("closes the box for good while the resume starts", async () => {
      fakeDaemon({});
      const live = await peekLive(resumable());
      type(live.drawer());
      const starting = resumable();
      live.swap({ ...starting, run: { ...starting.run!, item: { ...starting.run!.item, resume: { state: "starting", version: 5 } } } } as Placed);
      expect(box(live.drawer())).toBeNull();
      live.swap(resumable());
      expect(box(live.drawer())).toBeNull();
    });
  });

  it("counts no rows it does not show", async () => {
    const { drawer } = await peek(stuck({ workspaces: [], terminals: [sessionRow("idle")], lead: undefined }));
    expect(screen.queryByRole("list", { name: "Terminals" })).toBeNull();
    expect(within(drawer).getByText("No workspace on this fleet")).toBeDefined();
    expect(within(drawer).queryByText(/^\d+ sessions?/)).toBeNull();
  });
});

async function besideItsCard(card: Placed) {
  let client: QueryClient | undefined;
  function Board() {
    client = useQueryClient();
    const [peeking, setPeeking] = useState(true);
    const [here, setHere] = useState(true);
    return (
      <FactoryContext.Provider value={{ p0: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal", director: "foundry-director" } }}>
        <Shell.Provider value={noShell}>
          <button type="button" onClick={() => setPeeking((was) => !was)}>
            Toggle peek
          </button>
          <button type="button" onClick={() => setHere((was) => !was)}>
            Toggle board
          </button>
          {here && <FlowCard card={card} now={CLAIMED} projects={projects} machines={[studio]} typical={undefined} />}
          {here && peeking && <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />}
        </Shell.Provider>
      </FactoryContext.Provider>
    );
  }
  await renderApp(withFleet(<Board />, { connected: true }), "/");
  const toggle = () => fireEvent.click(screen.getByRole("button", { name: "Toggle peek" }));
  const toggleBoard = () => fireEvent.click(screen.getByRole("button", { name: "Toggle board" }));
  return {
    board: screen.getByRole("article"),
    drawer: () => screen.getByRole("complementary"),
    close: () => {
      toggle();
      expect(screen.queryByRole("complementary")).toBeNull();
    },
    open: toggle,
    leave: () => {
      toggleBoard();
      expect(screen.queryByRole("article")).toBeNull();
      expect(screen.queryByRole("complementary")).toBeNull();
    },
    comeBack: toggleBoard,
    calls: (mutationKey: string[]) => client!.getMutationCache().findAll({ mutationKey }),
  };
}

const unanswered = () => {
  let answer: (reply: Response) => void = () => {};
  return { route: () => new Promise<Response>((done) => (answer = done)), answer: (reply: Response) => act(async () => answer(reply)) };
};

type Beside = Awaited<ReturnType<typeof besideItsCard>>;

const tenMinutes = () => act(async () => void (await vi.advanceTimersByTimeAsync(600_000)));

async function longBefore(meanwhile: () => unknown) {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    await meanwhile();
    await tenMinutes();
  } finally {
    vi.useRealTimers();
  }
}

async function failsLongBeforeReopening(shown: Beside, sent: ReturnType<typeof unanswered>) {
  await longBefore(async () => {
    shown.close();
    await sent.answer(json(500, { error: "the write failed" }));
  });
  shown.open();
}

async function peekLive(start: Placed) {
  function Live() {
    const [shown, setShown] = useState(start);
    useEffect(() => {
      const take = (event: Event) => setShown((event as CustomEvent<Placed>).detail);
      window.addEventListener("swap-card", take);
      return () => window.removeEventListener("swap-card", take);
    }, []);
    return <FlowPeek card={shown} projects={projects} here={ME} onClose={vi.fn()} />;
  }
  await renderApp(
    withFleet(
      <FactoryContext.Provider value={{ p0: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal", director: "foundry-director" } }}>
        <Shell.Provider value={noShell}>
          <Live />
        </Shell.Provider>
      </FactoryContext.Provider>,
      { connected: true },
    ),
    "/",
  );
  return { drawer: () => screen.getByRole("complementary"), swap: (next: Placed) => act(() => void window.dispatchEvent(new CustomEvent("swap-card", { detail: next }))) };
}

describe("settle_from_foundry", () => {
  const RUN = "o__r__42__1";
  const FINDINGS = `/api/factory/runs/${RUN}/findings`;
  const SETTLE = `/api/factory/runs/${RUN}/settle`;
  const DONE = "All findings are settled. Retry reviews this commit again.";
  const FIRST = "The new attempt must first get past what stopped this run.";
  const NO_RETRY = "This run has no Retry. Mark the issue ready again instead.";
  const finding = (id: string, extra: Partial<RunFinding> = {}): RunFinding => ({ id, text: `the ${id} text`, path: "src/a.rs", line: 7, state: "open", ...extra });
  const settled = (id: string) => finding(id, { state: "settled" });
  const says = (...findings: RunFinding[]) => () => json(200, { findings } satisfies RunFindings);
  const over = (...findings: RunFinding[]) => () => json(200, { findings, council_stop: true } satisfies RunFindings);
  const stuck = (stop: Partial<HeldUp> = {}, retryable = true): Placed => {
    const item = heldUp({ run: RUN, code: "review-no-progress", ...stop });
    const kind = item.kind === "stuck" ? "run_stuck" : "run_needs_info";
    const notice: AttentionItem = { id: "r1", kind, project: null, machine: ME, machine_name: "foundry-studio", what: "Run stuck: o/r#42", todo: "look", terminal: null, issue_url: null, pr_url: null, retryable };
    return placed({ key: RUN, kind: "run", column: "need", issue: 42, title: "Fix the login", run: { item, held: item.kind }, workspaces: [], terminals: [], lead: undefined, items: [notice] });
  };
  const block = () => screen.findByRole("region", { name: "Council findings" });
  const pick = (name: RegExp) => fireEvent.click(screen.getByRole("checkbox", { name }));
  const because = (text: string) => fireEvent.change(screen.getByRole("textbox", { name: "Reason" }), { target: { value: text } });
  const press = () => fireEvent.click(screen.getByRole("button", { name: "Settle" }));

  it("lists each open finding with its id, place and text, and leaves out the settled ones", async () => {
    fakeDaemon({ [FINDINGS]: says(finding("c1"), settled("c2"), finding("c3", { path: "src/b.rs", line: undefined }), finding("c4", { path: undefined, line: undefined })) });
    await peek(stuck());
    const items = within(await block()).getAllByRole("listitem");
    expect(items.map((i) => i.textContent)).toEqual(["c1src/a.rs:7the c1 text", "c3src/b.rsthe c3 text", "c4the c4 text"]);
    expect(within(await block()).getAllByRole("checkbox")).toHaveLength(3);
  });

  it("settles the picked findings with the reason typed, and the list updates", async () => {
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2"), finding("c3")), [`POST ${SETTLE}`]: says(settled("c1"), finding("c2"), settled("c3")) });
    await peek(stuck());
    await block();
    pick(/c1/);
    pick(/c3/);
    because("  known, tracked in #9 ");
    press();
    await waitFor(() => expect(screen.getAllByRole("listitem").map((i) => i.textContent)).toEqual(["c2src/a.rs:7the c2 text"]));
    expect(daemon.reads.filter((c) => c.method === "POST").map((c) => [c.url, c.body])).toEqual([[SETTLE, { ids: ["c1", "c3"], reason: "known, tracked in #9" }]]);
    expect((screen.getByRole("textbox", { name: "Reason" }) as HTMLTextAreaElement).value).toBe("");
    expect(screen.queryByText(DONE)).toBeNull();
  });

  it("starts the next run's findings with nothing picked and no reason, though it reuses a finding's id", async () => {
    const next = "o__r__42__2";
    fakeDaemon({ [FINDINGS]: says(finding("c1")), [`/api/factory/runs/${next}/findings`]: says(finding("c1", { text: "the next run's c1 text" })) });
    const live = await peekLive(stuck());
    await block();
    pick(/c1/);
    because("known in the first run");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Settle" }).disabled).toBe(false);
    live.swap({ ...stuck({ run: next }), key: next });
    expect(within(await block()).getByRole("listitem").textContent).toContain("the next run's c1 text");
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: /c1/ }).checked).toBe(false);
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Reason" }).value).toBe("");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Settle" }).disabled).toBe(true);
  });

  it("keeps the picked findings and the reason typed when the peek closes, until they are settled", async () => {
    fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2")), [`POST ${SETTLE}`]: says(settled("c1"), finding("c2")) });
    await peek(stuck());
    await block();
    pick(/c1/);
    because("known");
    cleanup();
    await peek(stuck());
    await block();
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: /c1/ }).checked).toBe(true);
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: /c2/ }).checked).toBe(false);
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Reason" }).value).toBe("known");
    press();
    await waitFor(() => expect(screen.getAllByRole("listitem")).toHaveLength(1));
    cleanup();
    await peek(stuck());
    await block();
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Reason" }).value).toBe("");
  });

  it("takes no change to the findings or the reason while a settle sent before the peek closed is on its way", async () => {
    const settle = unanswered();
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2")), [`POST ${SETTLE}`]: settle.route });
    const shown = await besideItsCard(stuck());
    await block();
    pick(/c1/);
    because("known");
    press();
    await waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toHaveLength(1));
    shown.close();
    shown.open();
    await block();
    const reason = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Reason" });
    expect(reason().disabled).toBe(true);
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: /c2/ }).disabled).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Settle" }).disabled).toBe(true);
    await settle.answer(json(200, { findings: [settled("c1"), finding("c2")] } satisfies RunFindings));
    await waitFor(() => expect(reason().disabled).toBe(false));
    expect(reason().value).toBe("");
  });

  it.each([
    ["after the peek opened again", true],
    ["while the peek was closed", false],
  ])("says why a settle failed %s, and keeps what was picked and typed", async (_, early) => {
    const settle = unanswered();
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2")), [`POST ${SETTLE}`]: settle.route });
    const shown = await besideItsCard(stuck());
    await block();
    pick(/c1/);
    because("known");
    press();
    await waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toHaveLength(1));
    shown.close();
    if (early) shown.open();
    await settle.answer(json(500, { error: "the write failed" }));
    if (!early) shown.open();
    expect(await within(await block()).findByText("the write failed")).toBeDefined();
    const reason = screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Reason" });
    expect([reason.value, reason.disabled]).toEqual(["known", false]);
    expect(screen.getByRole<HTMLInputElement>("checkbox", { name: /c1/ }).checked).toBe(true);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Settle" }).disabled).toBe(false);
  });

  it("says why a settle failed however long ago, and keeps nothing of it once a settle succeeds", async () => {
    const settle = unanswered();
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2")), [`POST ${SETTLE}`]: settle.route });
    const posts = (count: number) => waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toHaveLength(count));
    const shown = await besideItsCard(stuck());
    await block();
    pick(/c1/);
    because("known");
    press();
    await posts(1);
    await failsLongBeforeReopening(shown, settle);
    expect(await within(await block()).findByText("the write failed")).toBeDefined();
    press();
    await posts(2);
    expect(shown.calls(["run-settle"])).toHaveLength(1);
    await settle.answer(json(200, { findings: [settled("c1"), finding("c2")] } satisfies RunFindings));
    await waitFor(() => expect(shown.calls(["run-settle"])).toEqual([]));
    expect(within(await block()).queryByRole("alert")).toBeNull();
    expect(screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Reason" }).disabled).toBe(false);
  });

  it("keeps the reason a settle failed on show in an open peek that did not send it", async () => {
    const settle = unanswered();
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2")), [`POST ${SETTLE}`]: settle.route });
    const shown = await besideItsCard(stuck());
    await block();
    pick(/c1/);
    because("known");
    press();
    await waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toHaveLength(1));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      shown.close();
      shown.open();
      await settle.answer(json(500, { error: "the write failed" }));
      await tenMinutes();
    } finally {
      vi.useRealTimers();
    }
    expect(within(await block()).getByRole("alert").textContent).toBe("the write failed");
  });

  it("says every finding is settled once none is open, with no list, reason or button", async () => {
    fakeDaemon({ [FINDINGS]: over(finding("c1")), [`POST ${SETTLE}`]: over(settled("c1")) });
    await peek(stuck());
    await block();
    pick(/c1/);
    because("known");
    press();
    expect(await screen.findByText(DONE)).toBeDefined();
    expect(screen.getByRole("status").textContent).toBe(DONE);
    expect(within(await block()).queryByRole("listitem")).toBeNull();
    expect(screen.queryByRole("textbox", { name: "Reason" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Settle" })).toBeNull();
  });

  it("says Retry reviews again when the daemon says the council's findings stopped the run, whatever part of the reason was sent", async () => {
    fakeDaemon({ [FINDINGS]: over(settled("c1"), settled("c3")) });
    await peek(stuck({ code: "session-stuck", reason: "the session stopped and said it was stuck\n\nI went through the review and" }));
    expect(within(await block()).getByText(DONE)).toBeDefined();
    expect(screen.getByRole("status").textContent).toBe(DONE);
    expect(screen.getByRole("button", { name: "Retry" })).toBeDefined();
  });

  it.each([
    ["the stop was a rejected acceptance receipt", { code: "review-rounds-spent", reason: "the acceptance receipt was rejected and the review rounds are spent" }, says, true],
    ["the daemon does not say the findings caused the stop", { code: "review-no-progress", reason: "the same findings, open findings c3" }, says, true],
    ["Retry is not offered", { code: "review-no-progress" }, over, false],
  ] as const)("shows no block in a peek that listed no open finding when %s", async (_, stop, answer, retryable) => {
    const daemon = fakeDaemon({ [FINDINGS]: answer(settled("c3")) });
    await peek(stuck(stop, retryable));
    await waitFor(() => expect(daemon.reads.some((c) => c.url === FINDINGS)).toBe(true));
    await act(() => new Promise((done) => setTimeout(done, 20)));
    expect(screen.queryByText(DONE)).toBeNull();
    expect(screen.queryByRole("region", { name: "Council findings" })).toBeNull();
  });

  it.each([
    ["on a stop the findings did not cause", { code: "time-limit" }, true, FIRST],
    ["on a rejected acceptance receipt", { code: "review-rounds-spent", reason: "the acceptance receipt was rejected and the review rounds are spent" }, true, FIRST],
    ["with no Retry offered", { code: "text-changed-during-build" }, false, NO_RETRY],
  ] as const)("says every finding is settled once the last one listed is settled, and what stands before that review, %s", async (_, stop, retryable, next) => {
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2")), [`POST ${SETTLE}`]: says(settled("c1"), finding("c2")) });
    await peek(stuck(stop, retryable));
    await block();
    pick(/c1/);
    because("known");
    press();
    await waitFor(() => expect(screen.getAllByRole("listitem")).toHaveLength(1));
    expect(screen.queryByText(DONE)).toBeNull();
    daemon.answer(`POST ${SETTLE}`, says(settled("c1"), settled("c2")));
    pick(/c2/);
    because("known too");
    press();
    expect(await screen.findByText(DONE)).toBeDefined();
    expect(Array.from(screen.getByRole("status").children, (line) => line.textContent)).toEqual([DONE, next]);
    expect(within(await block()).queryByRole("listitem")).toBeNull();
    expect(screen.queryByRole("button", { name: "Settle" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Retry" }) !== null).toBe(retryable);
  });

  it("lists the open findings whatever stopped the run", async () => {
    fakeDaemon({ [FINDINGS]: says(finding("c1"), settled("c3")) });
    await peek(stuck({ code: "time-limit" }, false));
    expect(within(await block()).getAllByRole("listitem")).toHaveLength(1);
  });

  it("reads the findings again when the answer to a settle came back hidden", async () => {
    const hidden = finding("[hidden]", { state: "[hidden]" as RunFinding["state"] });
    let reads = 0;
    fakeDaemon({
      [FINDINGS]: () => json(200, { findings: ++reads === 1 ? [finding("c1"), finding("c2")] : [settled("c1"), finding("c2")] }),
      [`POST ${SETTLE}`]: () => json(200, { findings: [hidden, hidden], unreadable: true }),
    });
    await peek(stuck());
    await block();
    pick(/c1/);
    because("known");
    press();
    await waitFor(() => expect(screen.getAllByRole("listitem").map((i) => i.textContent)).toEqual(["c2src/a.rs:7the c2 text"]));
    expect(screen.queryByText(DONE)).toBeNull();
  });

  it("never says every finding is settled over an answer whose states came back hidden", async () => {
    const hidden = finding("[hidden]", { state: "[hidden]" as RunFinding["state"] });
    const unread = () => json(200, { findings: [hidden], council_stop: true, unreadable: true });
    const daemon = fakeDaemon({ [FINDINGS]: over(finding("c1")), [`POST ${SETTLE}`]: unread });
    await peek(stuck());
    await block();
    daemon.answer(FINDINGS, unread);
    pick(/c1/);
    because("known");
    press();
    await waitFor(() => expect(screen.queryByRole("listitem")).toBeNull());
    expect(screen.queryByText(DONE)).toBeNull();
  });

  it("offers Settle only with a finding picked and a reason that is not blank", async () => {
    fakeDaemon({ [FINDINGS]: says(finding("c1")) });
    await peek(stuck());
    await block();
    const button = screen.getByRole("button", { name: "Settle" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    pick(/c1/);
    because("   ");
    expect(button.disabled).toBe(true);
    because("known");
    expect(button.disabled).toBe(false);
    pick(/c1/);
    expect(button.disabled).toBe(true);
  });

  it("shows a refusal's message and keeps the typed reason", async () => {
    fakeDaemon({ [FINDINGS]: says(finding("c1")), [`POST ${SETTLE}`]: () => json(422, { field: "ids", error: "not an open finding of this run's pull request: c1" }) });
    await peek(stuck());
    await block();
    pick(/c1/);
    because("known");
    press();
    expect((await screen.findByRole("alert")).textContent).toBe("not an open finding of this run's pull request: c1");
    expect((screen.getByRole("textbox", { name: "Reason" }) as HTMLTextAreaElement).value).toBe("known");
  });

  it("reads the findings again after a refusal, and never sends one settled meanwhile", async () => {
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1"), finding("c2")), [`POST ${SETTLE}`]: () => json(422, { field: "ids", error: "no" }) });
    await peek(stuck());
    await block();
    pick(/c1/);
    pick(/c2/);
    because("known");
    daemon.answer(FINDINGS, says(settled("c1"), finding("c2")));
    press();
    await waitFor(() => expect(screen.getAllByRole("listitem")).toHaveLength(1));
    daemon.answer(`POST ${SETTLE}`, over(settled("c1"), settled("c2")));
    press();
    expect(await screen.findByText(DONE)).toBeDefined();
    expect(daemon.reads.filter((c) => c.method === "POST").at(-1)?.body).toEqual({ ids: ["c2"], reason: "known" });
  });

  it("shows no block for a run with no council finding", async () => {
    const daemon = fakeDaemon({ [FINDINGS]: says() });
    await peek(stuck());
    await waitFor(() => expect(daemon.reads.some((c) => c.url === FINDINGS)).toBe(true));
    expect(screen.queryByRole("region", { name: "Council findings" })).toBeNull();
  });

  it("shows no block for a run with no ledger, and says so when the findings cannot be read", async () => {
    fakeDaemon({ [FINDINGS]: () => json(404, { error: "no ledger" }) });
    await peek(stuck());
    await act(async () => {});
    expect(screen.queryByRole("region", { name: "Council findings" })).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    cleanup();
    fakeDaemon({ [FINDINGS]: () => json(500, { error: "the store is busy" }) });
    await peek(stuck());
    expect((await screen.findByRole("alert")).textContent).toBe("The council findings could not be read: the store is busy");
  });

  it("reads no findings for a run that is not stuck", async () => {
    const daemon = fakeDaemon({ [FINDINGS]: says(finding("c1")) });
    await peek(stuck({ kind: "needs_info" }));
    await act(async () => {});
    expect(daemon.reads.some((c) => c.url === FINDINGS)).toBe(false);
  });

  it("shows the findings and says to update an acting coordinator that takes no settle, in place of the button", async () => {
    const taking = (council_settle?: boolean) => ({
      here: ME,
      machines: [studio, { ...elsewhere, acting: true }],
      state: { ...emptyState, synced: true, capabilities: { m2: { machine_settings: true, hosts: true, council_settle } } },
    });
    fakeDaemon({ [FINDINGS]: says(finding("c1")) });
    await peek(stuck(), { fleet: taking() });
    const older = within(await block());
    expect(older.getAllByRole("listitem")).toHaveLength(1);
    expect(older.getByText("foundry-mini runs an older Foundry. Update it to settle findings from here.")).toBeDefined();
    expect(older.queryByRole("button", { name: "Settle" })).toBeNull();
    expect(older.queryByRole("checkbox")).toBeNull();
    cleanup();
    await peek(stuck(), { fleet: taking(true) });
    expect(within(await block()).getByRole("button", { name: "Settle" })).toBeDefined();
    expect(screen.queryByText(/runs an older Foundry/)).toBeNull();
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
    const dialog = await screen.findByRole("dialog", { name: "Stop this run" });
    expect(within(dialog).getByText("Stop run #42? It goes stuck on the holder's next pass.")).toBeDefined();
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" })));
    expect(within(dialog).getByRole("button", { name: "Stop the run" })).toBeDefined();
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
  const runIn = (drawer: HTMLElement) => drawer.querySelector("[data-run-message]") as HTMLElement | null;
  const runTextIn = (drawer: HTMLElement) => runIn(drawer)?.querySelector("[data-run-text]") as HTMLElement | null;
  const actionsIn = (drawer: HTMLElement) => [...drawer.querySelectorAll("[data-actions] > *")].map((e) => e.textContent);
  const above = (first: Element, second: Element) => (first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
  const workspaceHeading = (drawer: HTMLElement) => within(drawer).getByRole("heading", { name: "Workspace" });

  it("shows a needs-info run's reason as a RUN · NEEDS INFO block, wrapping with no clamp, first in the body above Workspace", async () => {
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "Which base branch should this land on?" }), [item("run_needs_info")]));
    expect(reasonIn(drawer)).toBeNull();
    const box = runIn(drawer) as HTMLElement;
    expect(box.getAttribute("data-run-message")).toBe("needs_info");
    expect(box.firstElementChild?.textContent).toBe("RUN · NEEDS INFO");
    expect(box.firstElementChild?.className).toContain("text-(--flow-warn)");
    const text = runTextIn(drawer) as HTMLElement;
    expect(text.textContent).toBe("Which base branch should this land on?");
    expect(text.className).toContain("text-(--flow-text)");
    for (const clamp of ["truncate", "line-clamp", "whitespace-nowrap"]) expect(text.className).not.toContain(clamp);
    expect(above(box, workspaceHeading(drawer))).toBe(true);
    expect(above(within(drawer).getByRole("heading", { name: "Fix the login" }), box)).toBe(true);
  });

  it("shows a stuck run's reason as a RUN · STUCK block headed in err", async () => {
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "stuck", reason: "gate red three times" }), [item("run_stuck")]));
    expect(reasonIn(drawer)).toBeNull();
    expect(runIn(drawer)?.getAttribute("data-run-message")).toBe("stuck");
    expect(runIn(drawer)?.firstElementChild?.textContent).toBe("RUN · STUCK");
    expect(runIn(drawer)?.firstElementChild?.className).toContain("text-(--flow-err)");
    expect(runTextIn(drawer)?.textContent).toBe("Gate red three times");
  });

  it("shows a stuck run's whole markdown message rendered, not as raw markdown", async () => {
    const said = "the session stopped and said it was stuck\n\nI didn't change anything.\n\n**What failed:** Growth checks flags two rows:\n- `bills -> conflicts`: `bills/staff/bill-review-parts.tsx:10`";
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "stuck", reason: said }), [item("run_stuck")]));
    const text = runTextIn(drawer) as HTMLElement;
    expect(text.querySelector("strong")?.textContent).toBe("What failed:");
    expect([...text.querySelectorAll("code")].map((c) => c.textContent)).toEqual(["bills -> conflicts", "bills/staff/bill-review-parts.tsx:10"]);
    expect(text.querySelectorAll("li")).toHaveLength(1);
    expect(text.textContent).not.toMatch(/\*\*|`/);
  });

  it("keeps the reason's line breaks and links each bare web address in it, opening in a new tab", async () => {
    const said = "the session stopped to wait for a person\nI found two ways to do this.\nSee https://github.com/o/r/issues/42.";
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "stuck", reason: said }), [item("run_stuck")]));
    const reason = runTextIn(drawer) as HTMLElement;
    expect(reason.textContent).toBe(said.charAt(0).toUpperCase() + said.slice(1));
    expect(reason.querySelector("p")?.className.split(" ")).toContain("whitespace-pre-line");
    const link = within(reason).getByRole("link", { name: "https://github.com/o/r/issues/42" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/issues/42");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toBe("noopener noreferrer");
  });

  it("shows the card's own buttons under the reason and above Workspace, and Retry on a retryable stuck run posts the retry", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes), "POST /api/attention/:id/retry": () => json(200, {}) });
    const { drawer } = await peek(held(heldUp({ run: "o__r__42__1", kind: "stuck", reason: "gate red three times" }), [item("run_stuck", { id: "r1", retryable: true })]));
    expect(actionsIn(drawer)).toEqual(["Retry", "Changes"]);
    const retry = within(drawer).getByRole("button", { name: "Retry" });
    expect(above(runIn(drawer) as HTMLElement, retry)).toBe(true);
    expect(above(retry, workspaceHeading(drawer))).toBe(true);
    fireEvent.click(retry);
    await waitFor(() => expect(daemon.reads.some((c) => c.method === "POST" && c.url === "/api/attention/r1/retry")).toBe(true));
  });

  it("offers Resume for a settled session its limit stopped", async () => {
    const machine: MachineView = { ...studio, workspaces: [view()], settled: [{ id: "s7", terminal: "t7", model: "opus", name: "nightly-deps", workspace: "login-fix", workspaceId: "w1", state: "finished", since: Date.now() - MIN }] };
    const card = placed({ key: "w1", column: "need", workspaces: [{ workspace: view(), machine }], terminals: [], lead: undefined, items: [item("scheduled_over_limit", { id: "scheduled_over_limit:s7", terminal: null })] });
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}}>
            <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />
          </TerminalActions>
        </Shell.Provider>,
        { machines: [machine] },
      ),
      "/",
    );
    expect(actionsIn(screen.getByRole("complementary"))).toEqual(["Resume"]);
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
    const reason = runIn(drawer) as HTMLElement;
    expect(runTextIn(drawer)?.textContent).toBe("Which base branch?");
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
    expect(runIn(drawer)).toBeNull();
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
    expect(runIn(drawer)).toBeNull();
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

  describe("while the merge is sent", () => {
    it("reads Merging… in the peek and is disabled while the post is unanswered, then reads Merged", async () => {
      let answer: (reply: Response) => void = () => {};
      fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) }, new Promise<Response>((resolve) => (answer = resolve)));
      const { drawer } = await peek(ready());
      fireEvent.click(within(drawer).getByRole("button", { name: "Merge" }));
      fireEvent.click(within(screen.getByRole("dialog", { name: "Merge PR #7?" })).getByRole("button", { name: "Merge" }));
      const sending = await within(drawer).findByRole("button", { name: "Merging…" });
      expect((sending as HTMLButtonElement).disabled).toBe(true);
      expect(within(drawer).queryByRole("button", { name: "Merge" })).toBeNull();
      answer(json(200, { merged: true }));
      const merged = await within(drawer).findByRole("button", { name: "Merged" });
      expect((merged as HTMLButtonElement).disabled).toBe(true);
    });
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
    expect(runIn(drawer)).toBeNull();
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
    await waitFor(() => expect((within(board).getByRole("button", { name: "Retrying…" }) as HTMLButtonElement).disabled).toBe(true));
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
    await waitFor(() => expect((within(drawer).getByRole("button", { name: "Merging…" }) as HTMLButtonElement).disabled).toBe(true));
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
    await waitFor(() => expect((within(drawer).getByRole("button", { name: "Retrying…" }) as HTMLButtonElement).disabled).toBe(true));
    expect((within(other).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
    act(() => refuse(json(409, { error: "the run already moved on" })));
    await within(drawer).findByRole("alert");
    expect(within(other).queryByRole("alert")).toBeNull();
    expect((within(other).getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false);
  });
});

describe("flow peek retry sent", () => {
  const SENT = "Retry sent. The factory takes the issue up on its next pass.";
  const CHANGES = { "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) };
  const ok = () => new Response(null, { status: 204 });
  const stuckItem: AttentionItem = { id: "r1", kind: "run_stuck", project: null, machine: ME, machine_name: "foundry-studio", what: "Run stuck: gate red", todo: "look", terminal: null, issue_url: null, pr_url: null, retryable: true };
  const stuck = (items: AttentionItem[]): Placed => placed({ key: "o__r__42__1", kind: "run", column: "need", issue: 42, title: "Fix the login", run: { item: heldUp({ run: "o__r__42__1", kind: "stuck", reason: "Gate failed twice: 2 blockers in the review" }), held: "stuck" }, items, workspaces: [], terminals: [], lead: undefined });
  const sentLine = (within_: HTMLElement) => within(within_).queryAllByRole("status").find((e) => e.textContent === SENT) ?? null;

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

  it("shows the sent line in the peek under its buttons once the card's Retry answers", async () => {
    fakeDaemon({ ...CHANGES, "POST /api/attention/:id/retry": ok });
    const { board, drawer } = await both(stuck([stuckItem]));
    expect(sentLine(drawer)).toBeNull();
    fireEvent.click(within(board).getByRole("button", { name: "Retry" }));
    const line = await waitFor(() => {
      const found = sentLine(drawer);
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    expect(line.className.split(" ")).toEqual(expect.arrayContaining(["text-xs", "text-(--flow-muted)"]));
    const actions = drawer.querySelector("[data-actions]") as HTMLElement;
    expect(actions.compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
    expect(within(drawer).queryByRole("alert")).toBeNull();
  });

  it("shows the sent line on the card once the peek's Retry answers", async () => {
    fakeDaemon({ ...CHANGES, "POST /api/attention/:id/retry": ok });
    const { board, drawer } = await both(stuck([stuckItem]));
    fireEvent.click(within(drawer).getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(sentLine(board)).not.toBeNull());
    expect(sentLine(drawer)).not.toBeNull();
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

describe("a Ready for merge peek whose pull request conflicts", () => {
  const PR = "https://github.com/o/r/pull/7";
  const CHANGES = { "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) };
  const RESOLVE = "/api/factory/runs/o__r__42__1/resolve-conflicts";
  const conflicted = () => runCard({ run: "o__r__42__1", step: "pr-open", pr_url: PR, conflict: true }, "merge", { prUrl: PR });
  const resolveIn = (scope: HTMLElement, name = "Resolve conflicts") => within(scope).getByRole("button", { name }) as HTMLButtonElement;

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

  async function board() {
    await renderApp(withFleet(<Board card={conflicted()} />, { connected: true }), "/");
    return { card: () => screen.getByRole("article"), drawer: () => screen.getByRole("complementary") };
  }

  const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

  it("shows Resolve conflicts in place of Merge in the peek, and posts it with no dialog", async () => {
    const daemon = fakeDaemon(CHANGES, json(200, { asked: true }));
    const { drawer } = await peek(conflicted());
    expect(within(drawer).queryByRole("button", { name: "Merge" })).toBeNull();
    expect(within(drawer).getByRole("link", { name: "Open PR" }).getAttribute("href")).toBe(PR);
    fireEvent.click(resolveIn(drawer));
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(resolveIn(drawer, "Session asked").disabled).toBe(true));
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", RESOLVE]]);
  });

  it("reads Resolving… in the peek and is disabled while the post is unanswered, then Session asked", async () => {
    let answer: (reply: Response) => void = () => {};
    fakeDaemon(CHANGES, new Promise<Response>((resolve) => (answer = resolve)));
    const { drawer } = await peek(conflicted());
    fireEvent.click(resolveIn(drawer));
    await waitFor(() => expect(resolveIn(drawer, "Resolving…").disabled).toBe(true));
    act(() => answer(json(200, { asked: true })));
    await waitFor(() => expect(resolveIn(drawer, "Session asked").disabled).toBe(true));
  });

  it("shows a refusal in err in the peek's alert line, and Resolve conflicts can be pressed again", async () => {
    fakeDaemon(CHANGES, json(409, { error: "this run is not waiting for merge" }));
    const { drawer } = await peek(conflicted());
    fireEvent.click(resolveIn(drawer));
    const alert = await within(drawer).findByRole("alert");
    expect(alert.textContent).toBe("this run is not waiting for merge");
    expect(alert.className).toContain("text-(--flow-err)");
    expect(resolveIn(drawer).disabled).toBe(false);
  });

  it("reads Session asked and is disabled on the card once the peek has asked, so the card cannot post it again", async () => {
    const daemon = fakeDaemon(CHANGES, json(200, { asked: true }));
    const { card, drawer } = await board();
    fireEvent.click(resolveIn(drawer()));
    await waitFor(() => expect(resolveIn(card(), "Session asked").disabled).toBe(true));
    fireEvent.click(resolveIn(card(), "Session asked"));
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", RESOLVE]]);
  });

  it("shows a refusal the peek was given on the card as well", async () => {
    fakeDaemon(CHANGES, json(409, { error: "this run is not waiting for merge" }));
    const { card, drawer } = await board();
    fireEvent.click(resolveIn(drawer()));
    expect((await within(card()).findByRole("alert")).textContent).toBe("this run is not waiting for merge");
  });

  it("offers Resolve conflicts again once the card has left the column and comes back still conflicted", async () => {
    const daemon = fakeDaemon(CHANGES, json(200, { asked: true }), json(200, { asked: true }));
    const { card, drawer } = await board();
    fireEvent.click(resolveIn(drawer()));
    await waitFor(() => expect(resolveIn(card(), "Session asked").disabled).toBe(true));
    press("Hide peek");
    expect(resolveIn(card(), "Session asked").disabled).toBe(true);
    press("Leave");
    press("Come back");
    expect(resolveIn(card()).disabled).toBe(false);
    fireEvent.click(resolveIn(card()));
    await waitFor(() => expect(resolveIn(card(), "Session asked").disabled).toBe(true));
    expect(daemon.calls.map((c) => c.url)).toEqual([RESOLVE, RESOLVE]);
  });
});

describe("merge_blocked", () => {
  const PR = "https://github.com/o/r/pull/7";
  const CHANGES = { "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) };

  it("shows the sentence in place of Merge in the peek too, and keeps Open PR", async () => {
    fakeDaemon(CHANGES);
    const { drawer } = await peek(runCard({ run: "o__r__42__1", step: "pr-open", pr_url: PR, merge_blocked: "Needs a review" }, "merge", { prUrl: PR }));
    expect(within(drawer).getByText("Needs a review").className).toContain("text-(--flow-muted)");
    expect(within(drawer).queryByRole("button", { name: "Merge" })).toBeNull();
    expect(within(drawer).getByRole("link", { name: "Open PR" }).getAttribute("href")).toBe(PR);
  });
});

describe("flow peek v2 links, workspace actions and terminal controls", () => {
  const ISSUE = "https://github.com/o/r/issues/42";
  const PR = "https://github.com/o/r/pull/7";
  const running: ShellView = { id: "t2", name: "shell", state: "running", exitCode: null };
  const exited: ShellView = { id: "t2", name: "shell", state: "exited", exitCode: 0 };
  const fleetView = (shell: ShellView = running) => view({ sessions: [{ id: "s1", model: "opus", name: "claude", state: "working", terminal: "t1" }], shells: [shell] });
  const fleet = (workspace: WorkspaceView, machine: MachineView = studio): MachineView => ({ ...machine, workspaces: [workspace] });
  const on = (machine: MachineView, extra: Partial<Placed> = {}) => placed({ workspaces: [{ workspace: machine.workspaces[0], machine }], ...extra });
  const ended = (machine: MachineView) => on(machine, { terminals: [sessionRow("working"), shellRow("exited")] });

  let daemon: ReturnType<typeof fakeDaemon>;

  beforeEach(() => {
    daemon = fakeDaemon({
      "/api/machine": () => json(200, { id: ME }),
      "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes),
      "POST /api/terminals/:id/close": () => new Response(null, { status: 204 }),
      "POST /api/workspaces/:id/shells": () => json(201, { id: "t5" }),
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    Reflect.deleteProperty(document, "execCommand");
  });

  async function peekOn(card: Placed, machines: MachineView[]) {
    const spies = { onOpen: vi.fn(), onSteps: vi.fn(), onChanges: vi.fn(), onNewSession: vi.fn() };
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <TerminalActions onOpen={spies.onOpen} onBeside={() => {}} onSteps={spies.onSteps} onChanges={spies.onChanges} onFind={() => {}} onNewSession={spies.onNewSession}>
            <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />
          </TerminalActions>
        </Shell.Provider>,
        { connected: true, machines },
      ),
      "/",
    );
    return { drawer: screen.getByRole("complementary"), ...spies };
  }

  const workspaceRow = () => screen.getByRole("group", { name: "Workspace actions" });
  const names = (group: HTMLElement) => [...group.querySelectorAll("a, button")].map((el) => el.textContent);
  const controls = () => screen.getByRole("group", { name: "Terminal actions" });
  const expand = (i: number) => fireEvent.click(rows()[i].querySelector("button[aria-expanded]")!);
  const posted = (url: string) => daemon.reads.some((r) => r.method === "POST" && r.url === url);
  const stubExec = (impl: (command: string) => boolean) => {
    const exec = vi.fn(impl);
    Object.defineProperty(document, "execCommand", { configurable: true, writable: true, value: exec });
    return exec;
  };

  it("keeps the workspace actions on a shadow council's own card", async () => {
    const own = council(1);
    const machine = fleet(view({ id: "x1", name: "fac/12-1-s1" }));
    await peekOn(on(machine, { title: "Shadow council 1 · #12", terminals: own.seats, lead: own.seats[0], shadows: [own] }), [machine]);
    expect(names(workspaceRow())).toEqual(["Changes", "New session", "New shell", "Archive"]);
  });

  it("puts a workspace actions row directly under the Workspace head, with Changes, New session and New shell, then Archive at right", async () => {
    const machine = fleet(fleetView());
    await peekOn(on(machine), [machine]);
    const row = workspaceRow();
    expect(names(row)).toEqual(["Changes", "New session", "New shell", "Archive"]);
    expect(row.previousElementSibling?.contains(screen.getByRole("heading", { name: "Workspace" }))).toBe(true);
    expect(within(row).getByRole("button", { name: "Archive" }).className.split(" ")).toContain("ml-auto");
    for (const [name, icon] of [["Changes", "file-diff"], ["New session", "plus"], ["New shell", "square-terminal"], ["Archive", "archive"]]) {
      expect(within(row).getByRole("button", { name }).querySelector(`[data-icon=${icon}]`)).not.toBeNull();
    }
  });

  it("runs each workspace button's act: Changes, New session, New shell, and Archive's confirm", async () => {
    const machine = fleet(fleetView());
    const { onChanges, onNewSession, onOpen } = await peekOn(on(machine), [machine]);
    fireEvent.click(within(workspaceRow()).getByRole("button", { name: "Changes" }));
    expect(onChanges).toHaveBeenCalledWith("w1");
    fireEvent.click(within(workspaceRow()).getByRole("button", { name: "New session" }));
    expect(onNewSession).toHaveBeenCalledWith("w1", "login-fix");
    fireEvent.click(within(workspaceRow()).getByRole("button", { name: "New shell" }));
    await waitFor(() => expect(onOpen.mock.calls.map(([id]) => id)).toContain("t5"));
    expect(posted("/api/workspaces/w1/shells")).toBe(true);
    fireEvent.click(within(workspaceRow()).getByRole("button", { name: "Archive" }));
    expect(await screen.findByRole("dialog", { name: "Archive login-fix?" })).toBeDefined();
  });

  it("shows Clear n ended, directly left of Archive in its look, only while the workspace has ended terminals, and clears them", async () => {
    const machine = fleet(fleetView(exited));
    await peekOn(ended(machine), [machine]);
    const row = workspaceRow();
    expect(names(row)).toEqual(["Changes", "New session", "New shell", "Clear 1 ended", "Archive"]);
    const clear = within(row).getByRole("button", { name: "Clear 1 ended" });
    const archive = within(row).getByRole("button", { name: "Archive" });
    expect(clear.nextElementSibling).toBe(archive);
    expect(clear.className.split(" ")).toContain("ml-auto");
    expect(clear.className.split(" ").filter((c) => c !== "ml-auto")).toEqual(archive.className.split(" "));
    fireEvent.click(clear);
    await waitFor(() => expect(posted("/api/terminals/t2/close")).toBe(true));
  });

  it("has no New session or New shell when the menu omits them, for a workspace on a machine that is not online", async () => {
    const machine = fleet(fleetView(), { ...elsewhere, status: "offline" });
    await peekOn(on(machine), [machine]);
    expect(names(workspaceRow())).toEqual(["Changes", "Archive"]);
  });

  it("has no workspace actions row when the card's workspace is not on the fleet", async () => {
    await peekOn(placed(), [studio]);
    expect(screen.queryByRole("group", { name: "Workspace actions" })).toBeNull();
  });

  it("gives an expanded live session Attach, Steps, Rename and End, End in flow-err opening the end confirm", async () => {
    const machine = fleet(fleetView());
    await peekOn(on(machine), [machine]);
    expect(names(controls())).toEqual(["Attach", "Steps", "Rename", "End"]);
    expect(within(controls()).getByRole("button", { name: "Steps" }).querySelector("[data-icon=list]")).not.toBeNull();
    expect(within(controls()).getByRole("button", { name: "Rename" }).querySelector("[data-icon=pencil]")).not.toBeNull();
    const end = within(controls()).getByRole("button", { name: "End" });
    expect(end.querySelector("[data-icon=circle-stop]")).not.toBeNull();
    expect(end.className.split(" ")).toContain("text-(--flow-err)");
    fireEvent.click(end);
    expect(await screen.findByRole("dialog", { name: "End claude?" })).toBeDefined();
  });

  it("runs Steps and Rename on the session", async () => {
    const machine = fleet(fleetView());
    const { onSteps, onOpen } = await peekOn(on(machine), [machine]);
    fireEvent.click(within(controls()).getByRole("button", { name: "Steps" }));
    expect(onSteps).toHaveBeenCalledWith("t1");
    fireEvent.click(within(controls()).getByRole("button", { name: "Rename" }));
    expect(onOpen).toHaveBeenCalledWith("t1");
  });

  it("gives an expanded live shell Attach and End only, in the same button looks", async () => {
    const machine = fleet(fleetView());
    await peekOn(on(machine), [machine]);
    const steps = within(controls()).getByRole("button", { name: "Steps" }).className;
    expand(1);
    expect(names(controls())).toEqual(["Attach", "End"]);
    expect(within(controls()).getByRole("link", { name: "Attach" }).className.split(" ")).toEqual(expect.arrayContaining(steps.split(" ").filter((c) => !c.startsWith("text-"))));
  });

  it("gives an expanded ended shell Clear in the plain look, which clears it", async () => {
    const machine = fleet(fleetView(exited));
    await peekOn(ended(machine), [machine]);
    expand(1);
    expect(names(controls())).toEqual(["Attach", "Clear"]);
    const clear = within(controls()).getByRole("button", { name: "Clear" });
    expect(clear.className.split(" ")).toContain("text-(--flow-text)");
    expect(clear.className).not.toContain("flow-err");
    fireEvent.click(clear);
    await waitFor(() => expect(posted("/api/terminals/t2/close")).toBe(true));
  });

  it("keeps the buttons while gating and puts read-only while the gate runs on its own line under them", async () => {
    const machine = fleet(fleetView());
    await peekOn(runCard({ step: "building", gating: true }, "gate", { workspaces: [{ workspace: machine.workspaces[0], machine }] }), [machine]);
    expect(names(controls())).toEqual(["Attach", "Steps", "Rename", "End"]);
    const line = within(controls()).getByText("read-only while the gate runs");
    expect(line.tagName).toBe("P");
    expect(line.parentElement).toBe(controls());
    expect(line.previousElementSibling?.contains(within(controls()).getByRole("link", { name: "Attach" }))).toBe(true);
  });

  it("shows no controls past Attach for a terminal whose workspace is not on the fleet", async () => {
    await peekOn(placed(), [studio]);
    expect(names(controls())).toEqual(["Attach"]);
  });

  it("wraps both button rows below md and makes each button 40 px tall there", async () => {
    const machine = fleet(fleetView());
    await peekOn(on(machine), [machine]);
    const buttonRow = within(controls()).getByRole("link", { name: "Attach" }).parentElement!;
    for (const row of [workspaceRow(), buttonRow]) {
      expect(row.className.split(" ")).toContain("flex-wrap");
      for (const button of row.querySelectorAll("a, button")) expect(button.className.split(" ")).toContain("max-md:h-10");
    }
  });

  it("puts an Issue row and a Pull request row above the Changes row, each linking in a new tab with the external-link icon", async () => {
    const machine = fleet(fleetView());
    await peekOn(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR, workspaces: [{ workspace: machine.workspaces[0], machine }] }), [machine]);
    await screen.findByText("+0 −0 · 0 files");
    const glance = screen.getByText("Changes", { selector: "dt" }).closest("dl")!;
    expect([...glance.querySelectorAll("dt")].map((dt) => dt.textContent)).toEqual(["Issue", "Pull request", "Changes"]);
    const issue = within(glance).getByRole("link", { name: "#42" });
    const pr = within(glance).getByRole("link", { name: "PR #7" });
    expect(issue.getAttribute("href")).toBe(ISSUE);
    expect(pr.getAttribute("href")).toBe(PR);
    for (const link of [issue, pr]) {
      expect(link.getAttribute("target")).toBe("_blank");
      expect(link.querySelector("[data-icon=external-link]")).not.toBeNull();
    }
    expect(issue.className.split(" ")).toContain("text-(--flow-text)");
    expect(pr.className.split(" ")).toContain("text-(--flow-ok)");
    for (const name of ["Copy link to #42", "Copy link to PR #7"]) {
      const copy = within(glance).getByRole("button", { name });
      expect(copy.textContent).toBe("Copy link");
      expect(copy.querySelector("[data-icon=copy]")).not.toBeNull();
    }
  });

  it("keeps the head's links in the peek with no copy buttons beside them, so each copy button is in a link row", async () => {
    await peek(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR }));
    for (const name of ["Copy link to #42", "Copy link to PR #7"]) expect(screen.getAllByRole("button", { name })).toHaveLength(1);
    expect(screen.getAllByRole("link", { name: "#42" })).toHaveLength(2);
    expect(screen.getByRole("button", { name: "Copy link to #42" }).closest("dl")).not.toBeNull();
  });

  it("shows the link rows without a Changes row, for a workspace on another machine", async () => {
    await peek(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR, workspaces: [{ workspace: view(), machine: elsewhere }] }));
    const glance = screen.getByText("Issue", { selector: "dt" }).closest("dl")!;
    expect([...glance.querySelectorAll("dt")].map((dt) => dt.textContent)).toEqual(["Issue", "Pull request"]);
  });

  it("shows no Issue row for an issue without a URL and no Pull request row for a card without a pull request", async () => {
    await peek(runCard({ step: "building" }, "building", { issueUrl: undefined }));
    await screen.findByText("+0 −0 · 0 files");
    expect(screen.queryByText("Issue", { selector: "dt" })).toBeNull();
    expect(screen.queryByText("Pull request", { selector: "dt" })).toBeNull();
    expect(screen.queryByRole("button", { name: /^Copy link to/ })).toBeNull();
  });

  it("copies each row's URL and reads Copied in flow-ok for a moment, then Copy link again", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    await peek(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR }));
    for (const [name, url] of [["Copy link to #42", ISSUE], ["Copy link to PR #7", PR]]) {
      const button = screen.getByRole("button", { name });
      await act(async () => {
        fireEvent.click(button);
      });
      expect(writeText).toHaveBeenLastCalledWith(url);
      expect(button.textContent).toBe("Copied");
      expect(within(button).getByText("Copied").className.split(" ")).toContain("text-(--flow-ok)");
    }
  });

  it("reads Copied for 1.5 seconds after the last press, then Copy link again", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => {}) } });
    await peek(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR }));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const button = screen.getByRole("button", { name: "Copy link to #42" });
    await act(async () => {
      fireEvent.click(button);
    });
    act(() => vi.advanceTimersByTime(1499));
    expect(button.textContent).toBe("Copied");
    act(() => vi.advanceTimersByTime(1));
    expect(button.textContent).toBe("Copy link");
    await act(async () => {
      fireEvent.click(button);
    });
    act(() => vi.advanceTimersByTime(1000));
    await act(async () => {
      fireEvent.click(button);
    });
    act(() => vi.advanceTimersByTime(1499));
    expect(button.textContent).toBe("Copied");
    act(() => vi.advanceTimersByTime(1));
    expect(button.textContent).toBe("Copy link");
  });

  it("reads Could not copy for 1.5 seconds, then Copy link again", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    stubExec(() => false);
    await peek(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR }));
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const button = screen.getByRole("button", { name: "Copy link to PR #7" });
    await act(async () => {
      fireEvent.click(button);
    });
    act(() => vi.advanceTimersByTime(1499));
    expect(button.textContent).toBe("Could not copy");
    act(() => vi.advanceTimersByTime(1));
    expect(button.textContent).toBe("Copy link");
  });

  it("keeps Copy link at its own height on a phone, outside the two button rows", async () => {
    await peek(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR }));
    for (const name of ["Copy link to #42", "Copy link to PR #7"]) expect(screen.getByRole("button", { name }).className).not.toContain("max-md:h-10");
  });

  it("draws no icon on Clear n ended or on a terminal's Clear, as the export draws none", async () => {
    const machine = fleet(fleetView(exited));
    await peekOn(ended(machine), [machine]);
    expect(within(workspaceRow()).getByRole("button", { name: "Clear 1 ended" }).querySelector("svg")).toBeNull();
    expand(1);
    expect(within(controls()).getByRole("button", { name: "Clear" }).querySelector("svg")).toBeNull();
  });

  it("shows No workspace on this fleet and no workspace actions row for a card with no workspace", async () => {
    await peekOn(placed({ workspaces: [], terminals: [], lead: undefined }), [studio]);
    expect(screen.getByRole("complementary")).toBeDefined();
    expect(screen.getByText("No workspace on this fleet")).toBeDefined();
    expect(screen.queryByRole("group", { name: "Workspace actions" })).toBeNull();
  });

  it("has no workspace actions row for a workspace whose machine is not known", async () => {
    await peekOn(placed({ workspaces: [{ workspace: view(), machine: undefined }] }), [studio]);
    expect(rows()).toHaveLength(2);
    expect(screen.queryByRole("group", { name: "Workspace actions" })).toBeNull();
  });

  it("reads Could not copy in flow-err when neither the clipboard nor the copy command works", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: undefined });
    const exec = stubExec(() => false);
    await peek(runCard({ step: "pr-open", pr_url: PR }, "merge", { prUrl: PR }));
    const button = screen.getByRole("button", { name: "Copy link to PR #7" });
    await act(async () => {
      fireEvent.click(button);
    });
    expect(exec).toHaveBeenCalledWith("copy");
    expect(button.textContent).toBe("Could not copy");
    expect(within(button).getByText("Could not copy").className.split(" ")).toContain("text-(--flow-err)");
  });

  describe("review round 1: a shell start in flight, the sweep label and a manual card's pull request row", () => {
    const shellPosts = () => daemon.reads.filter((r) => r.method === "POST" && r.url === "/api/workspaces/w1/shells");

    it("starts one shell for a double click on New shell, and keeps New shell disabled until the start settles", async () => {
      let release: (reply: Response) => void = () => {};
      daemon.answer("POST /api/workspaces/:id/shells", () => new Promise<Response>((resolve) => (release = resolve)));
      const machine = fleet(fleetView());
      const { onOpen } = await peekOn(on(machine), [machine]);
      const button = within(workspaceRow()).getByRole("button", { name: "New shell" });
      fireEvent.click(button);
      fireEvent.click(button);
      await waitFor(() => expect(button).toHaveProperty("disabled", true));
      fireEvent.click(button);
      await waitFor(() => expect(shellPosts()).toHaveLength(1));
      await act(async () => release(json(201, { id: "t5" })));
      await waitFor(() => expect(onOpen.mock.calls.map(([id]) => id)).toContain("t5"));
      await waitFor(() => expect(button).toHaveProperty("disabled", false));
      expect(shellPosts()).toHaveLength(1);
    });

    it("reads Clear 2 ended for a workspace with two ended terminals", async () => {
      const machine = fleet(view({ sessions: [{ id: "s1", model: "opus", name: "claude", state: "working", terminal: "t1" }], shells: [exited, { ...exited, id: "t3" }] }));
      await peekOn(on(machine), [machine]);
      expect(names(workspaceRow())).toEqual(["Changes", "New session", "New shell", "Clear 2 ended", "Archive"]);
    });

    it("gives a manual card with a pull request a Pull request row with its link and Copy link", async () => {
      const url = "https://github.com/o/r/pull/1441";
      const { drawer } = await peek(placed({ column: "merge", prUrl: url }));
      const row = within(drawer).getByText("Pull request", { selector: "dt" }).parentElement!;
      expect(within(row).getByRole("link", { name: "PR #1441" }).getAttribute("href")).toBe(url);
      expect(within(row).getByRole("button", { name: "Copy link to PR #1441" }).textContent).toBe("Copy link");
    });
  });

  describe("a disabled New shell dims, and its guard finds the shell start by its mutation key", () => {
    const classes = (el: Element) => el.className.split(" ");
    const shellPosts = () => daemon.reads.filter((r) => r.method === "POST" && r.url === "/api/workspaces/w1/shells");

    function UnkeyedShell() {
      const start = useMutation({ mutationFn: startShell });
      return (
        <button type="button" onClick={() => start.mutate("w1")}>
          Start an unkeyed shell
        </button>
      );
    }

    it("dims New shell to 60% while a start is in flight, and keeps its outline still on hover while disabled", async () => {
      let release: (reply: Response) => void = () => {};
      daemon.answer("POST /api/workspaces/:id/shells", () => new Promise<Response>((resolve) => (release = resolve)));
      const machine = fleet(fleetView());
      await peekOn(on(machine), [machine]);
      const button = within(workspaceRow()).getByRole("button", { name: "New shell" });
      fireEvent.click(button);
      await waitFor(() => expect(button).toHaveProperty("disabled", true));
      expect(classes(button)).toContain("disabled:opacity-60");
      expect(classes(button)).toContain("disabled:hover:outline-(--flow-border)");
      await act(async () => release(json(201, { id: "t5" })));
      await waitFor(() => expect(button).toHaveProperty("disabled", false));
    });

    it("gives every peek action button the dim and a hover outline that stays at flow-border while disabled", async () => {
      const machine = fleet(fleetView());
      await peekOn(on(machine), [machine]);
      expand(0);
      const buttons = [...within(workspaceRow()).getAllByRole("button"), ...within(controls()).getAllByRole("button")];
      expect(buttons.length).toBeGreaterThan(0);
      for (const button of buttons) {
        expect(classes(button)).toContain("disabled:opacity-60");
        expect(classes(button)).toContain("disabled:hover:outline-(--flow-border)");
      }
    });

    it("keeps New shell enabled while a shell starts with startShell but without the shell key, as the jump palette starts one", async () => {
      daemon.answer("POST /api/workspaces/:id/shells", () => new Promise<Response>(() => {}));
      const machine = fleet(fleetView());
      await renderApp(
        withFleet(
          <Shell.Provider value={noShell}>
            <TerminalActions onOpen={() => {}} onBeside={() => {}} onSteps={() => {}} onChanges={() => {}} onFind={() => {}} onNewSession={() => {}}>
              <UnkeyedShell />
              <FlowPeek card={on(machine)} projects={projects} here={ME} onClose={() => {}} />
            </TerminalActions>
          </Shell.Provider>,
          { connected: true, machines: [machine] },
        ),
        "/",
      );
      fireEvent.click(screen.getByRole("button", { name: "Start an unkeyed shell" }));
      await waitFor(() => expect(shellPosts()).toHaveLength(1));
      expect(within(workspaceRow()).getByRole("button", { name: "New shell" })).toHaveProperty("disabled", false);
    });
  });
});

describe("flow peek director", () => {
  const ok = () => new Response(null, { status: 204 });
  const QUESTIONS = "1. The seeded bills come to more than each client's advised funding.\nShould I lower the bill amounts?\n\n2. Is the Late tab in scope?";
  const ANSWER = "1. Keep the bill amounts. Raise each client's seeded funding.\n2. Yes. Reseed the Late tab in the same change.";
  type Draft = NonNullable<HeldUp["draft"]>;

  const drafted = (extra: Partial<Draft> = {}): Draft => ({
    kind: "needs_info",
    state: "drafted",
    questions: QUESTIONS,
    answer: {
      text: ANSWER,
      citations: [{ kind: "learning", number: 7 }, { kind: "read", path: "database/seeders/Q3FundingSeeder.php:41" }, { kind: "issue" }],
      learnings: [{ number: 7, text: "Seed data follows the last quarter's seed" }],
    },
    ...extra,
  });

  const notice: AttentionItem = { id: "n1", kind: "run_needs_info", project: "p0", machine: ME, machine_name: "foundry-studio", what: "Run needs info: which?", todo: "answer", terminal: null, issue_url: "https://github.com/o/r/issues/42", pr_url: null, retryable: false };

  const card = (draft: Draft | undefined): Placed => {
    const up = heldUp({ run: "o__r__42__1", kind: "needs_info", reason: "Run asked 2 questions before building", ...(draft && { draft }) });
    return placed({ key: up.run, kind: "run", column: "need", issue: 42, issueUrl: "https://github.com/o/r/issues/42", title: "Demo seed", run: { item: up, held: up.kind }, items: [notice], terminals: [], lead: undefined });
  };

  async function peekAs(placedCard: Placed) {
    await renderApp(
      withFleet(
        <FactoryContext.Provider value={{ p0: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal", director: "foundry-director" } }}>
          <Shell.Provider value={noShell}>
            <FlowPeek card={placedCard} projects={projects} here={ME} onClose={vi.fn()} />
          </Shell.Provider>
        </FactoryContext.Provider>,
        { connected: true },
      ),
      "/",
    );
    return screen.getByRole("complementary");
  }

  const partOf = (drawer: HTMLElement) => drawer.querySelector("[data-director-peek]") as HTMLElement | null;
  const before = (first: Element, second: Element) => (first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;
  const posted = (daemon: ReturnType<typeof fakeDaemon>, url: string) => daemon.reads.some((c) => c.method === "POST" && c.url === url);
  const footOf = (drawer: HTMLElement) => drawer.querySelector("[data-peek-foot]") as HTMLElement;

  it("shows the Director line, the run's questions whole, the draft and its citations, then Then, in that order", async () => {
    const drawer = await peekAs(card(drafted()));
    const part = partOf(drawer)!;
    const text = part.textContent!;
    const order = ["Director", "drafted", "THE RUN ASKED", QUESTIONS, "unverified text from the build session", "DRAFT ANSWER", ANSWER, "Learning 7", "Seed data follows the last quarter's seed", "read database/seeders/Q3FundingSeeder.php:41", "read issue", "Then", "comments on #42, sets factory:ready"];
    let at = -1;
    for (const piece of order) {
      const next = text.indexOf(piece, at + 1);
      expect(next, piece).toBeGreaterThan(at);
      at = next;
    }
    expect(within(part).getByText(QUESTIONS, { normalizer: (t) => t }).className).toContain("whitespace-pre-wrap");
    expect(within(part).getByText(ANSWER, { normalizer: (t) => t }).className).toContain("whitespace-pre-wrap");
  });

  const runOf = (drawer: HTMLElement) => drawer.querySelector("[data-run-message]") as HTMLElement | null;

  it("shows the run's words once, under THE RUN ASKED, with no RUN block above when the draft asks and has the questions", async () => {
    const drawer = await peekAs(card(drafted()));
    expect(partOf(drawer)!.textContent).toContain("THE RUN ASKED");
    expect(runOf(drawer)).toBeNull();
    expect(drawer.querySelector("[data-reason]")).toBeNull();
    expect(drawer.textContent).not.toContain("Run asked 2 questions before building");
  });

  it("shows no RUN block for a left-for-you draft that shows THE RUN ASKED", async () => {
    fakeDaemon({});
    const drawer = await peekAs(card({ kind: "needs_info", state: "left_for_person", reason: "A product call", questions: QUESTIONS }));
    expect(partOf(drawer)!.textContent).toContain("THE RUN ASKED");
    expect(runOf(drawer)).toBeNull();
  });

  describe("review round 1: a waiting session's message on a run whose draft shows THE RUN ASKED", () => {
    const said = "Which base branch should the seed go on?\n\nI found two.";
    const waiting = (draft: Draft, words = said): Placed => {
      const session = { id: "s1", model: "opus", name: "claude", state: "waiting_for_you" as const, terminal: "t1", said: words };
      const workspace = view({ sessions: [session] });
      const lead = sessionRow("waiting_for_you", { machine: { ...studio, workspaces: [workspace] } });
      const asking: AttentionItem = { ...notice, id: "w1", kind: "session_waiting", what: "Session waiting", terminal: "t1" };
      return { ...card(draft), workspaces: [{ workspace, machine: { ...studio, workspaces: [workspace] } }], terminals: [lead], lead, items: [asking] };
    };

    const message = "Which base branch should the seed go on?";

    it("shows the session's message as the plain reason line above THE RUN ASKED, with no RUN block", async () => {
      const drawer = await peekAs(waiting(drafted()));
      expect(partOf(drawer)!.textContent).toContain("THE RUN ASKED");
      expect(runOf(drawer)).toBeNull();
      const line = drawer.querySelector("[data-reason]") as HTMLElement;
      expect(line.textContent).toBe(message);
      expect(before(line, partOf(drawer)!)).toBe(true);
    });

    it("shows the session's message on a run with no lead item, whose reason comes from the waiting lead", async () => {
      const drawer = await peekAs({ ...waiting(drafted()), items: [] });
      expect(runOf(drawer)).toBeNull();
      expect(drawer.querySelector("[data-reason]")?.textContent).toBe(message);
    });

    it("shows the session's message in the RUN block alone when the draft has no questions", async () => {
      const drawer = await peekAs(waiting(drafted({ questions: undefined })));
      expect(runOf(drawer)?.querySelector("[data-run-text]")?.textContent).toBe(message);
      expect(drawer.querySelector("[data-reason]")).toBeNull();
    });

    it("leaves the block out when the waiting session's message is the draft's questions", async () => {
      const asked = "Which base branch should the seed go on?";
      const drawer = await peekAs(waiting(drafted({ questions: asked }), asked));
      expect(partOf(drawer)!.textContent).toContain("THE RUN ASKED");
      expect(runOf(drawer)).toBeNull();
      expect(drawer.querySelector("[data-reason]")).toBeNull();
    });

    it("leaves the block out when the reason is the run's own and THE RUN ASKED shows", async () => {
      const drawer = await peekAs({ ...card(drafted()), items: [] });
      expect(partOf(drawer)!.textContent).toContain("THE RUN ASKED");
      expect(runOf(drawer)).toBeNull();
      expect(drawer.querySelector("[data-reason]")).toBeNull();
    });
  });

  it("puts the RUN · NEEDS INFO block above the Director part when the draft has no questions", async () => {
    const drawer = await peekAs(card(drafted({ questions: undefined })));
    expect(partOf(drawer)!.textContent).not.toContain("THE RUN ASKED");
    const box = runOf(drawer)!;
    expect(box.getAttribute("data-run-message")).toBe("needs_info");
    expect(box.textContent).toContain("Run asked 2 questions before building");
    expect(before(box, partOf(drawer)!)).toBe(true);
  });

  it("shows the RUN · NEEDS INFO block on a needs-info peek with no draft", async () => {
    fakeDaemon({});
    const drawer = await peekAs(card(undefined));
    const box = runOf(drawer)!;
    expect(box.getAttribute("data-run-message")).toBe("needs_info");
    expect(box.querySelector("[data-run-text]")?.textContent).toBe("Run asked 2 questions before building");
    expect(box.querySelector("[data-run-text]")?.className).not.toMatch(/line-clamp/);
  });

  it("still shows the drafted answer on a card whose run_needs_info item has not arrived", async () => {
    const drawer = await peekAs({ ...card(drafted()), items: [] });
    const part = partOf(drawer)!;
    expect(part.getAttribute("data-director-peek")).toBe("drafted");
    expect(part.textContent).toContain("DRAFT ANSWER");
    expect(part.textContent).toContain(ANSWER);
  });

  it("names no login an answer posts as, whatever the project's Director field holds", async () => {
    const drawer = await peekAs(card(drafted()));
    expect(partOf(drawer)!.textContent).not.toContain("Sends as");
    expect(partOf(drawer)!.textContent).toContain("comments on #42, sets factory:ready");
  });

  it("has Send answer and Leave in the foot and not twice in the body", async () => {
    fakeDaemon({});
    const drawer = await peekAs(card(drafted()));
    const foot = footOf(drawer);
    expect(within(foot).getByRole("button", { name: "Send answer" })).toBeDefined();
    expect(within(foot).getByRole("button", { name: "Leave" })).toBeDefined();
    expect(within(drawer).getAllByRole("button", { name: "Send answer" })).toHaveLength(1);
    expect(within(drawer).getAllByRole("button", { name: "Leave" })).toHaveLength(1);
  });

  it("keeps Send answer and Leave on one line each in the foot beside the key hint", async () => {
    fakeDaemon({});
    const drawer = await peekAs(card(drafted()));
    const foot = footOf(drawer);
    for (const name of ["Send answer", "Leave"]) {
      const classes = within(foot).getByRole("button", { name }).className.split(/\s+/);
      expect(classes).toContain("shrink-0");
      expect(classes).toContain("whitespace-nowrap");
    }
  });

  it("Send answer in the foot posts the item's send", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const drawer = await peekAs(card(drafted()));
    fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Send answer" }));
    await waitFor(() => expect(posted(daemon, "/api/attention/n1/send")).toBe(true));
  });

  it("Leave in the foot posts the item's leave", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/leave": ok });
    const drawer = await peekAs(card(drafted()));
    fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Leave" }));
    await waitFor(() => expect(posted(daemon, "/api/attention/n1/leave")).toBe(true));
  });

  it("offers no second call from the foot after Send answer succeeds while the draft still reads drafted", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, "POST /api/attention/:id/leave": ok });
    const drawer = await peekAs(card(drafted()));
    const send = within(footOf(drawer)).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    const leave = within(footOf(drawer)).getByRole("button", { name: "Leave" }) as HTMLButtonElement;
    fireEvent.click(send);
    await waitFor(() => expect(posted(daemon, "/api/attention/n1/send")).toBe(true));
    await waitFor(() => expect(send.getAttribute("aria-busy")).toBeNull());
    expect(send.disabled).toBe(true);
    expect(leave.disabled).toBe(true);
    fireEvent.click(send);
    fireEvent.click(leave);
    await new Promise((done) => setTimeout(done, 50));
    expect(daemon.reads.filter((c) => c.method === "POST" && c.url.startsWith("/api/attention/")).map((c) => c.url)).toEqual(["/api/attention/n1/send"]);
  });

  it("offers Send answer again in the foot, and a second press posts, once a sent draft comes back drafted with a reason", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const live = await peekLive(card(drafted()));
    const foot = () => footOf(live.drawer());
    fireEvent.click(within(foot()).getByRole("button", { name: "Send answer" }));
    await waitFor(() => expect((within(foot()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement).disabled).toBe(true));
    await waitFor(() => expect(within(foot()).getByRole("button", { name: "Send answer" }).getAttribute("aria-busy")).toBeNull());
    live.swap(card({ kind: "needs_info", state: "sending" }));
    live.swap(card(drafted({ reason: "GitHub answered 502" })));
    const send = within(foot()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    fireEvent.click(send);
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/attention/n1/send").length).toBe(2));
  });

  it("offers Send answer again in the foot, with no sent line, when a send that could not post brings the draft back with the same reason", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const notReached = drafted({ reason: "The post did not reach GitHub. Send again." });
    const live = await peekLive(card(notReached));
    const foot = () => footOf(live.drawer());
    fireEvent.click(within(foot()).getByRole("button", { name: "Send answer" }));
    await within(live.drawer()).findByRole("status");
    live.swap(card({ kind: "needs_info", state: "sending" }));
    live.swap(card(notReached));
    const send = within(foot()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    expect(within(live.drawer()).queryByRole("status")).toBeNull();
    fireEvent.click(send);
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/attention/n1/send").length).toBe(2));
  });

  it("offers Send answer again in the foot, with no sent line, when a send that could not post brings the draft straight back with the same reason at a newer version", async () => {
    const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
    const notReached = (version: number) => drafted({ reason: "The post did not reach GitHub. Send again.", version });
    const live = await peekLive(card(notReached(4)));
    const foot = () => footOf(live.drawer());
    fireEvent.click(within(foot()).getByRole("button", { name: "Send answer" }));
    await within(live.drawer()).findByRole("status");
    live.swap(card(notReached(4)));
    expect((within(foot()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement).disabled).toBe(true);
    live.swap(card(notReached(6)));
    const send = within(foot()).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    await waitFor(() => expect(send.disabled).toBe(false));
    expect((within(foot()).getByRole("button", { name: "Leave" }) as HTMLButtonElement).disabled).toBe(false);
    expect(within(live.drawer()).queryByRole("status")).toBeNull();
    fireEvent.click(send);
    await waitFor(() => expect(daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/attention/n1/send").length).toBe(2));
  });

  it("says Answer sent in the peek once Send answer in the foot succeeds", async () => {
    fakeDaemon({ "POST /api/attention/:id/send": ok });
    const drawer = await peekAs(card(drafted()));
    fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Send answer" }));
    expect((await within(drawer).findByRole("status")).textContent).toBe("Answer sent. The Director comments on the issue and sets factory:ready.");
  });

  it("gives focus back to Leave in the foot when its refusal arrives, after the browser dropped it from the disabled button", async () => {
    fakeDaemon({ "POST /api/attention/:id/leave": () => json(409, { error: "already sent" }) });
    const drawer = await peekAs(card(drafted()));
    const leave = within(footOf(drawer)).getByRole("button", { name: "Leave" });
    leave.focus();
    fireEvent.click(leave);
    leave.blur();
    expect(document.activeElement).toBe(document.body);
    await within(drawer).findByRole("alert");
    await waitFor(() => expect(document.activeElement).toBe(within(footOf(drawer)).getByRole("button", { name: "Leave" })));
  });

  it("disables both foot buttons while a call runs and shows a refusal", async () => {
    let answer: (r: Response) => void = () => {};
    fakeDaemon({ "POST /api/attention/:id/leave": () => new Promise<Response>((done) => (answer = done)) });
    const drawer = await peekAs(card(drafted()));
    const leave = within(footOf(drawer)).getByRole("button", { name: "Leave" }) as HTMLButtonElement;
    const send = within(footOf(drawer)).getByRole("button", { name: "Send answer" }) as HTMLButtonElement;
    fireEvent.click(leave);
    await waitFor(() => expect(leave.getAttribute("aria-busy")).toBe("true"));
    expect(send.disabled).toBe(true);
    expect(leave.disabled).toBe(true);
    act(() => answer(json(409, { error: "already sent" })));
    expect((await within(drawer).findByRole("alert")).textContent).toBe("already sent");
  });

  it("shows a left-for-you draft's line and reason with no rows and no foot buttons", async () => {
    fakeDaemon({});
    const drawer = await peekAs(card({ kind: "needs_info", state: "left_for_person", reason: "A product call", questions: QUESTIONS }));
    const part = partOf(drawer)!;
    expect(part.textContent).toContain("left for person");
    expect(part.textContent).toContain("A product call");
    expect(part.textContent).not.toContain("Sends as");
    expect(within(drawer).queryByRole("button", { name: "Send answer" })).toBeNull();
    expect(within(drawer).queryByRole("button", { name: "Leave" })).toBeNull();
  });

  it("shows no Director part for a card with no draft", async () => {
    fakeDaemon({});
    const drawer = await peekAs(card(undefined));
    expect(partOf(drawer)).toBeNull();
    expect(within(drawer).queryByRole("button", { name: "Send answer" })).toBeNull();
  });

  it("shows no Director part for a left draft", async () => {
    fakeDaemon({});
    const drawer = await peekAs(card({ kind: "needs_info", state: "left" }));
    expect(partOf(drawer)).toBeNull();
  });

  it.each([
    ["Stop", { step: "building" }, "building"],
    ["Merge", { step: "pr-open", pr_url: "https://github.com/o/r/pull/7" }, "merge"],
  ] as [string, Partial<LiveRun>, Column][])("closes a run's %s confirm once the next run is on its card", async (name, item, column) => {
    fakeDaemon({});
    const live = await peekLive(runCard(item, column));
    fireEvent.click(within(live.drawer()).getByRole("button", { name }));
    await screen.findByRole("dialog");
    live.swap(runCard({ ...item, run: "o__r__42__2" }, column));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(within(live.drawer()).getByRole("button", { name })).toBeDefined();
  });

  describe("a question asked of the council before the draft", () => {
    const question = {
      question: "Which amount is right?",
      choices: ["Raise the funding", "Lower the bills"],
      leaning: 2,
      why: "The bills came first.",
      asked: {},
    };
    const votes = [
      { member: "1", provider: "claude" as const, model: "opus", choice: 1, why: "The seed is wrong." },
      { member: "2", provider: "codex" as const, model: "gpt-5", why: "Only the owner knows." },
    ];
    const councilOf = (drawer: HTMLElement) => drawer.querySelector("[data-draft-council]") as HTMLElement | null;
    const listed = (part: HTMLElement, name: string) => within(within(part).getByRole("list", { name })).getAllByRole("listitem").map((row) => row.textContent);

    it("shows the question, its choices and the Director's own leaning while the council answers, with no draft", async () => {
      fakeDaemon({});
      const drawer = await peekAs(card(drafted({ state: "waiting", reason: "Waits for the council.", answer: undefined, council: question })));
      const part = councilOf(drawer)!;
      expect(within(part).getByRole("heading", { name: "ASKED THE COUNCIL" })).toBeTruthy();
      expect(part.textContent).toContain("Which amount is right?");
      expect(listed(part, "Choices")).toEqual(["1. Raise the funding", "2. Lower the bills"]);
      expect(part.textContent).toContain("The Director leans to: Lower the bills. The bills came first.");
      expect(within(part).queryByRole("list", { name: "Votes" })).toBeNull();
      expect(part.textContent).not.toContain("The council decided");
      expect(partOf(drawer)!.textContent).toContain("Waits for the council.");
      expect(partOf(drawer)!.textContent).not.toContain("DRAFT ANSWER");
    });

    it("shows each vote and the choice above the draft the council's choice became", async () => {
      const drawer = await peekAs(card(drafted({ council: { ...question, asked: { votes, decided: 1 } } })));
      const part = councilOf(drawer)!;
      expect(listed(part, "Votes")).toEqual(["1Claude · opus1. Raise the fundingThe seed is wrong.", "2Codex · gpt-5The personOnly the owner knows."]);
      expect(part.textContent).toContain("The council decided: 1. Raise the funding");
      expect(before(part, within(partOf(drawer)!).getByRole("heading", { name: "DRAFT ANSWER" }))).toBe(true);
    });

    it("shows the votes of a council that did not decide, and why the run is left for the person", async () => {
      fakeDaemon({});
      const drawer = await peekAs(card({ kind: "needs_info", state: "left_for_person", questions: QUESTIONS, reason: "The council did not decide.", council: { ...question, asked: { votes }, reason: "The council did not decide." } }));
      expect(listed(councilOf(drawer)!, "Votes")).toHaveLength(2);
      expect(councilOf(drawer)!.textContent).not.toContain("The council decided");
      expect(partOf(drawer)!.textContent!.match(/The council did not decide\./g)).toHaveLength(1);
    });

    it("shows no council part for a draft that asked none", async () => {
      expect(councilOf(await peekAs(card(drafted())))).toBeNull();
    });
  });

  describe("director edit", () => {
    const EDITED = "1. Keep the bill amounts.\n2. No. The Late tab seed belongs to #2390. Leave it alone here.";
    const LEARNING = "The Late tab seed belongs to its own issue";
    const field = (drawer: HTMLElement) => within(drawer).getByRole("textbox", { name: "Edited answer" }) as HTMLTextAreaElement;
    const sendEdited = (drawer: HTMLElement) => within(drawer).getByRole("button", { name: "Send edited answer" }) as HTMLButtonElement;
    const learningOf = (drawer: HTMLElement) => within(drawer).queryByRole("region", { name: "Add a learning from this correction?" });
    const learned = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/director/learnings");
    const sends = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((c) => c.method === "POST" && c.url === "/api/attention/n1/send");

    async function editing(routes: Parameters<typeof fakeDaemon>[0] = {}) {
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, ...routes });
      const drawer = await peekAs(card(drafted()));
      fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Edit" }));
      return { daemon, drawer };
    }

    async function sentEdited(routes: Parameters<typeof fakeDaemon>[0] = {}) {
      const shown = await editing(routes);
      fireEvent.change(field(shown.drawer), { target: { value: EDITED } });
      fireEvent.click(sendEdited(shown.drawer));
      await waitFor(() => expect(learningOf(shown.drawer)).not.toBeNull());
      return shown;
    }

    const nextRun = (draft?: Draft): Placed => {
      const first = card(draft);
      return { ...first, key: "o__r__42__2", run: { ...first.run!, item: { ...first.run!.item, run: "o__r__42__2" } } } as Placed;
    };

    it("starts the next run's edit from its own draft, not from what was typed on the run before it", async () => {
      fakeDaemon({});
      const live = await peekLive(card(drafted()));
      const shown = live.drawer();
      fireEvent.click(within(footOf(shown)).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(shown), { target: { value: EDITED } });
      live.swap(nextRun(drafted()));
      expect(live.drawer()).toBe(shown);
      expect(within(shown).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
      fireEvent.click(within(footOf(shown)).getByRole("button", { name: "Edit" }));
      expect(field(shown).value).toBe(ANSWER);
    });

    it("keeps what was typed while the same run's card changes", async () => {
      fakeDaemon({});
      const live = await peekLive(card(drafted()));
      fireEvent.click(within(footOf(live.drawer())).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(live.drawer()), { target: { value: EDITED } });
      live.swap({ ...card(drafted()), title: "Demo seed, again" });
      expect(field(live.drawer()).value).toBe(EDITED);
    });

    it("keeps the learning offered for a sent edit when the answer starts the next run", async () => {
      fakeDaemon({ "POST /api/attention/:id/send": ok });
      const live = await peekLive(card(drafted()));
      fireEvent.click(within(footOf(live.drawer())).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(live.drawer()), { target: { value: EDITED } });
      fireEvent.click(sendEdited(live.drawer()));
      await waitFor(() => expect(learningOf(live.drawer())).not.toBeNull());
      const learning = (drawer: HTMLElement) => within(learningOf(drawer)!).getByRole<HTMLTextAreaElement>("textbox", { name: "Learning" });
      fireEvent.change(learning(live.drawer()), { target: { value: LEARNING } });
      const next = runCard({ run: "o__r__42__2", step: "building" }, "building");
      live.swap(next);
      expect(learningOf(live.drawer())).not.toBeNull();
      expect(learning(live.drawer()).value).toBe(LEARNING);
      cleanup();
      expect(learning(await peekAs(next)).value).toBe(LEARNING);
    });

    it("puts Edit in the foot between Send answer and Leave", async () => {
      fakeDaemon({});
      const drawer = await peekAs(card(drafted()));
      const names = within(footOf(drawer)).getAllByRole("button").map((b) => b.textContent);
      expect(names.slice(0, 3)).toEqual(["Send answer", "Edit", "Leave"]);
    });

    it("Edit opens the answer in a focused text field with Send edited answer and Cancel, and the foot's draft buttons go", async () => {
      const { drawer } = await editing();
      const text = field(drawer);
      expect(text.value).toBe(ANSWER);
      expect(document.activeElement).toBe(text);
      expect(sendEdited(drawer)).toBeDefined();
      expect(within(drawer).getByRole("button", { name: "Cancel" })).toBeDefined();
      expect(within(footOf(drawer)).queryByRole("button", { name: "Send answer" })).toBeNull();
      expect(within(footOf(drawer)).queryByRole("button", { name: "Edit" })).toBeNull();
      expect(within(footOf(drawer)).queryByRole("button", { name: "Leave" })).toBeNull();
    });

    it("Cancel puts back the draft's text and the first buttons", async () => {
      const { drawer } = await editing();
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      fireEvent.click(within(drawer).getByRole("button", { name: "Cancel" }));
      expect(within(drawer).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
      expect(partOf(drawer)!.textContent).toContain(ANSWER);
      const names = within(footOf(drawer)).getAllByRole("button").map((b) => b.textContent);
      expect(names.slice(0, 3)).toEqual(["Send answer", "Edit", "Leave"]);
      fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Edit" }));
      expect(field(drawer).value).toBe(ANSWER);
    });

    it("disables Send edited answer while the field is empty or says the draft", async () => {
      const { drawer, daemon } = await editing();
      expect(sendEdited(drawer).disabled).toBe(true);
      fireEvent.change(field(drawer), { target: { value: "   \n " } });
      expect(sendEdited(drawer).disabled).toBe(true);
      fireEvent.change(field(drawer), { target: { value: `  ${ANSWER}\n` } });
      expect(sendEdited(drawer).disabled).toBe(true);
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      expect(sendEdited(drawer).disabled).toBe(false);
      fireEvent.change(field(drawer), { target: { value: "" } });
      fireEvent.click(sendEdited(drawer));
      await new Promise((done) => setTimeout(done, 20));
      expect(sends(daemon)).toEqual([]);
    });

    it("Send edited answer posts the item's send with the person's text", async () => {
      const { daemon, drawer } = await editing();
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      fireEvent.click(sendEdited(drawer));
      await waitFor(() => expect(sends(daemon)).toHaveLength(1));
      expect(sends(daemon)[0].body).toEqual({ text: EDITED });
    });

    it("Send answer still posts no text", async () => {
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
      const drawer = await peekAs(card(drafted()));
      fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Send answer" }));
      await waitFor(() => expect(sends(daemon)).toHaveLength(1));
      expect(sends(daemon)[0].body).toBeUndefined();
    });

    it("shows a 422's message and keeps the person's text in the field, with no learning block", async () => {
      const { drawer } = await editing({ "POST /api/attention/:id/send": () => json(422, { error: "text must be 1 to 20000 characters after trimming, so nothing was sent", field: "text" }) });
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      fireEvent.click(sendEdited(drawer));
      expect((await within(drawer).findByRole("alert")).textContent).toBe("text must be 1 to 20000 characters after trimming, so nothing was sent");
      expect(field(drawer).value).toBe(EDITED);
      expect(learningOf(drawer)).toBeNull();
    });

    it("offers a learning after the edited send, with an empty field, its placeholder, the only-you line, Add learning and Skip", async () => {
      const { drawer } = await sentEdited();
      const block = learningOf(drawer)!;
      expect(within(block).getByRole("heading", { name: "Add a learning from this correction?" })).toBeDefined();
      const text = within(block).getByRole("textbox", { name: "Learning" }) as HTMLTextAreaElement;
      expect(text.value).toBe("");
      expect(text.placeholder).toBe("Type what the Director should know next time, or skip.");
      expect(block.textContent).toContain("only you write learnings");
      expect(within(block).getByRole("button", { name: "Add learning" })).toBeDefined();
      expect(within(block).getByRole("button", { name: "Skip" })).toBeDefined();
      expect(within(drawer).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
    });

    it("Add learning posts the project, the text and an id, then says the learning's number", async () => {
      const { daemon, drawer } = await sentEdited({ "POST /api/director/learnings": () => json(200, { number: 12 }) });
      const block = learningOf(drawer)!;
      fireEvent.change(within(block).getByRole("textbox", { name: "Learning" }), { target: { value: LEARNING } });
      fireEvent.click(within(block).getByRole("button", { name: "Add learning" }));
      expect(await within(drawer).findByText("Learning 12 added")).toBeDefined();
      expect(learned(daemon)).toHaveLength(1);
      const body = learned(daemon)[0].body as { project: string; text: string; id: string };
      expect(body.project).toBe("p0");
      expect(body.text).toBe(LEARNING);
      expect(typeof body.id).toBe("string");
      expect(body.id.length).toBeGreaterThan(0);
    });

    it("says Learning added when no number comes back", async () => {
      const { drawer } = await sentEdited({ "POST /api/director/learnings": () => json(200, {}) });
      const block = learningOf(drawer)!;
      fireEvent.change(within(block).getByRole("textbox", { name: "Learning" }), { target: { value: LEARNING } });
      fireEvent.click(within(block).getByRole("button", { name: "Add learning" }));
      expect(await within(drawer).findByText("Learning added")).toBeDefined();
    });

    it("Skip adds nothing and the block goes", async () => {
      const { daemon, drawer } = await sentEdited({ "POST /api/director/learnings": () => json(200, { number: 12 }) });
      fireEvent.click(within(learningOf(drawer)!).getByRole("button", { name: "Skip" }));
      expect(learningOf(drawer)).toBeNull();
      await new Promise((done) => setTimeout(done, 20));
      expect(learned(daemon)).toEqual([]);
    });

    it("adds nothing from an empty field", async () => {
      const { daemon, drawer } = await sentEdited({ "POST /api/director/learnings": () => json(200, { number: 12 }) });
      const block = learningOf(drawer)!;
      fireEvent.change(within(block).getByRole("textbox", { name: "Learning" }), { target: { value: "   " } });
      fireEvent.click(within(block).getByRole("button", { name: "Add learning" }));
      await new Promise((done) => setTimeout(done, 20));
      expect(learned(daemon)).toEqual([]);
      expect(learningOf(drawer)).not.toBeNull();
    });

    it("offers the block once: a peek opened again after it closed has none", async () => {
      const { daemon } = await sentEdited({ "POST /api/director/learnings": () => json(200, { number: 12 }) });
      cleanup();
      const drawer = await peekAs(card(drafted()));
      expect(learningOf(drawer)).toBeNull();
      expect(learned(daemon)).toEqual([]);
    });

    const reopened = async () => {
      cleanup();
      return peekAs(card(drafted()));
    };

    it("keeps an edited answer that was not sent when the peek closes", async () => {
      const { drawer } = await editing();
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      expect(document.activeElement).toBe(field(drawer));
      const again = await reopened();
      expect(field(again).value).toBe(EDITED);
      expect(document.activeElement).not.toBe(field(again));
    });

    it("keeps the edited answer when the address asks to edit the card again", async () => {
      const { drawer } = await editing();
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      cleanup();
      fakeDaemon({});
      await renderApp(withFleet(<Shell.Provider value={noShell}><FlowPeek card={card(drafted())} projects={projects} here={ME} onClose={vi.fn()} /></Shell.Provider>, { connected: true }), "/?edit=o__r__42__1");
      expect(field(screen.getByRole("complementary")).value).toBe(EDITED);
    });

    it("keeps no edited answer after Cancel", async () => {
      const { drawer } = await editing();
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      fireEvent.click(within(drawer).getByRole("button", { name: "Cancel" }));
      expect(within(await reopened()).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
    });

    it("keeps no edited answer once it was sent, even when the peek closed while it was on its way", async () => {
      let answer: (reply: Response) => void = () => {};
      const { daemon, drawer } = await editing({ "POST /api/attention/:id/send": () => new Promise<Response>((done) => (answer = done)) });
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      fireEvent.click(sendEdited(drawer));
      await waitFor(() => expect(sends(daemon)).toHaveLength(1));
      cleanup();
      await act(async () => answer(new Response(null, { status: 204 })));
      await waitFor(async () => expect(within(await reopened()).queryByRole("textbox", { name: "Edited answer" })).toBeNull());
    });

    async function sendingEdited() {
      const sending = unanswered();
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": sending.route, "POST /api/director/learnings": () => json(200, { number: 12 }) });
      const shown = await besideItsCard(card(drafted()));
      fireEvent.click(within(footOf(shown.drawer())).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(shown.drawer()), { target: { value: EDITED } });
      fireEvent.click(sendEdited(shown.drawer()));
      await waitFor(() => expect(sends(daemon)).toHaveLength(1));
      return { ...shown, sending };
    }

    const locks = (drawer: HTMLElement) => [field(drawer).disabled, within(drawer).getByRole<HTMLButtonElement>("button", { name: "Cancel" }).disabled, sendEdited(drawer).disabled];

    it("takes no change to an edited answer while it is on its way, also in a peek opened again, and offers the learning there", async () => {
      const shown = await sendingEdited();
      expect(locks(shown.drawer())).toEqual([true, true, true]);
      shown.close();
      shown.open();
      expect(field(shown.drawer()).value).toBe(EDITED);
      expect(locks(shown.drawer())).toEqual([true, true, true]);
      await shown.sending.answer(new Response(null, { status: 204 }));
      await waitFor(() => expect(learningOf(shown.drawer())).not.toBeNull());
      expect(within(shown.drawer()).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
    });

    it("offers the learning once when the edited send was answered while the peek was closed", async () => {
      const shown = await sendingEdited();
      shown.close();
      await shown.sending.answer(new Response(null, { status: 204 }));
      shown.open();
      await waitFor(() => expect(learningOf(shown.drawer())).not.toBeNull());
      shown.close();
      shown.open();
      expect(learningOf(shown.drawer())).toBeNull();
    });

    it("says why an edited send failed after the peek opened again, and takes changes again", async () => {
      const shown = await sendingEdited();
      shown.close();
      shown.open();
      await shown.sending.answer(json(500, { error: "the write failed" }));
      expect(await within(shown.drawer()).findByText("the write failed")).toBeDefined();
      expect(field(shown.drawer()).value).toBe(EDITED);
      expect(locks(shown.drawer())).toEqual([false, false, false]);
      expect(learningOf(shown.drawer())).toBeNull();
    });

    it("says why an edited send failed while the peek was closed, however long ago, until Cancel", async () => {
      const shown = await sendingEdited();
      await failsLongBeforeReopening(shown, shown.sending);
      expect(await within(shown.drawer()).findByText("the write failed")).toBeDefined();
      expect(field(shown.drawer()).value).toBe(EDITED);
      expect(locks(shown.drawer())).toEqual([false, false, false]);
      fireEvent.click(sendEdited(shown.drawer()));
      await waitFor(() => expect(locks(shown.drawer())).toEqual([true, true, true]));
      expect(shown.calls(["flow-need"])).toHaveLength(1);
      await shown.sending.answer(json(500, { error: "the write failed again" }));
      expect(await within(shown.drawer()).findByText("the write failed again")).toBeDefined();
      fireEvent.click(within(shown.drawer()).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByText("the write failed again")).toBeNull());
      expect(shown.calls(["flow-need"])).toEqual([]);
    });

    it("says why an edited send failed when the board was left and opened again long after", async () => {
      const shown = await sendingEdited();
      await shown.sending.answer(json(500, { error: "the write failed" }));
      await within(shown.drawer()).findByText("the write failed");
      await longBefore(shown.leave);
      shown.comeBack();
      expect(within(shown.drawer()).getByText("the write failed")).toBeDefined();
      expect(field(shown.drawer()).value).toBe(EDITED);
    });

    it("forgets a failed send with no edited answer when the board is left", async () => {
      fakeDaemon({ "POST /api/attention/:id/send": () => json(500, { error: "the write failed" }) });
      const shown = await besideItsCard(card(drafted()));
      fireEvent.click(footOf(shown.drawer()).querySelector<HTMLButtonElement>("[data-primary]")!);
      await waitFor(() => expect(shown.calls(["flow-need"]).map((m) => m.state.status)).toEqual(["error"]));
      shown.leave();
      expect(shown.calls(["flow-need"])).toEqual([]);
    });

    it("offers the same draft again long after it was sent and the board was left", async () => {
      const shown = await sendingEdited();
      await longBefore(async () => {
        await shown.sending.answer(new Response(null, { status: 204 }));
        await act(async () => void (await vi.advanceTimersByTimeAsync(1)));
        expect(learningOf(shown.drawer())).not.toBeNull();
        shown.leave();
      });
      shown.comeBack();
      expect(within(footOf(shown.drawer())).getByRole<HTMLButtonElement>("button", { name: "Edit" }).disabled).toBe(false);
    });

    it("says why a learning was not added when its add failed while the peek was closed, however long ago, until Skip", async () => {
      const adding = unanswered();
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, "POST /api/director/learnings": adding.route });
      const shown = await besideItsCard(card(drafted()));
      const send = async () => {
        fireEvent.click(within(footOf(shown.drawer())).getByRole("button", { name: "Edit" }));
        fireEvent.change(field(shown.drawer()), { target: { value: EDITED } });
        fireEvent.click(sendEdited(shown.drawer()));
        await waitFor(() => expect(learningOf(shown.drawer())).not.toBeNull());
      };
      await send();
      fireEvent.change(within(learningOf(shown.drawer())!).getByRole("textbox", { name: "Learning" }), { target: { value: LEARNING } });
      fireEvent.click(within(learningOf(shown.drawer())!).getByRole("button", { name: "Add learning" }));
      await waitFor(() => expect(learned(daemon)).toHaveLength(1));
      await failsLongBeforeReopening(shown, adding);
      expect(within(learningOf(shown.drawer())!).getByRole("alert").textContent).toBe("the write failed");
      fireEvent.click(within(learningOf(shown.drawer())!).getByRole("button", { name: "Skip" }));
      expect(shown.calls(["director-learning"])).toEqual([]);
    });

    it("keeps a learning that was typed and not added when the peek closes, until it is added", async () => {
      const { drawer } = await sentEdited({ "POST /api/director/learnings": () => json(200, { number: 12 }) });
      fireEvent.change(within(learningOf(drawer)!).getByRole("textbox", { name: "Learning" }), { target: { value: LEARNING } });
      const again = await reopened();
      expect(within(learningOf(again)!).getByRole<HTMLTextAreaElement>("textbox", { name: "Learning" }).value).toBe(LEARNING);
      fireEvent.click(within(learningOf(again)!).getByRole("button", { name: "Add learning" }));
      expect(await within(again).findByText("Learning 12 added")).toBeDefined();
      expect(learningOf(await reopened())).toBeNull();
    });

    it("takes no change to a learning sent before the peek closed while it is on its way", async () => {
      const adding = unanswered();
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, "POST /api/director/learnings": adding.route });
      const shown = await besideItsCard(card(drafted()));
      fireEvent.click(within(footOf(shown.drawer())).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(shown.drawer()), { target: { value: EDITED } });
      fireEvent.click(sendEdited(shown.drawer()));
      await waitFor(() => expect(learningOf(shown.drawer())).not.toBeNull());
      const learning = () => within(learningOf(shown.drawer())!).getByRole<HTMLTextAreaElement>("textbox", { name: "Learning" });
      fireEvent.change(learning(), { target: { value: LEARNING } });
      fireEvent.click(within(learningOf(shown.drawer())!).getByRole("button", { name: "Add learning" }));
      await waitFor(() => expect(learned(daemon)).toHaveLength(1));
      shown.close();
      shown.open();
      expect(learning().value).toBe(LEARNING);
      expect(learning().disabled).toBe(true);
      for (const name of ["Add learning", "Skip"]) expect(within(learningOf(shown.drawer())!).getByRole<HTMLButtonElement>("button", { name }).disabled).toBe(true);
      await adding.answer(json(200, { number: 12 }));
      expect(await within(shown.drawer()).findByText("Learning 12 added")).toBeDefined();
    });

    it.each([
      ["was closed", false],
      ["showed it", true],
    ])("keeps nothing of a learning added while the peek %s, once the peek is closed", async (_, open) => {
      const adding = unanswered();
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, "POST /api/director/learnings": adding.route });
      const shown = await besideItsCard(card(drafted()));
      fireEvent.click(within(footOf(shown.drawer())).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(shown.drawer()), { target: { value: EDITED } });
      fireEvent.click(sendEdited(shown.drawer()));
      await waitFor(() => expect(learningOf(shown.drawer())).not.toBeNull());
      const add = () => fireEvent.click(within(learningOf(shown.drawer())!).getByRole("button", { name: "Add learning" }));
      fireEvent.change(within(learningOf(shown.drawer())!).getByRole("textbox", { name: "Learning" }), { target: { value: LEARNING } });
      add();
      await waitFor(() => expect(learned(daemon)).toHaveLength(1));
      await adding.answer(json(500, { error: "the write failed" }));
      await within(shown.drawer()).findByText("the write failed");
      add();
      await waitFor(() => expect(learned(daemon)).toHaveLength(2));
      if (!open) shown.close();
      await adding.answer(json(200, { number: 12 }));
      if (open) {
        expect(await within(shown.drawer()).findByText("Learning 12 added")).toBeDefined();
        shown.close();
      }
      await waitFor(() => expect(shown.calls(["director-learning"])).toEqual([]));
    });

    it("keeps no learning after Skip", async () => {
      const { drawer } = await sentEdited();
      fireEvent.change(within(learningOf(drawer)!).getByRole("textbox", { name: "Learning" }), { target: { value: LEARNING } });
      fireEvent.click(within(learningOf(drawer)!).getByRole("button", { name: "Skip" }));
      expect(learningOf(await reopened())).toBeNull();
    });

    it("adds a kept learning under the id its first try used", async () => {
      const { daemon, drawer } = await sentEdited({ "POST /api/director/learnings": () => json(500, { error: "the write failed" }) });
      const add = async (block: HTMLElement) => {
        fireEvent.click(within(block).getByRole("button", { name: "Add learning" }));
        await within(block).findByRole("alert");
      };
      fireEvent.change(within(learningOf(drawer)!).getByRole("textbox", { name: "Learning" }), { target: { value: LEARNING } });
      await add(learningOf(drawer)!);
      await add(learningOf(await reopened())!);
      const ids = learned(daemon).map((c) => (c.body as { id: string }).id);
      expect(ids).toHaveLength(2);
      expect(ids[1]).toBe(ids[0]);
    });

    it("offers the learning once the edited send is answered, even when the draft turned sent while it was on its way", async () => {
      let answer: (reply: Response) => void = () => {};
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": () => new Promise<Response>((done) => (answer = done)) });
      const live = await peekLive(card(drafted()));
      fireEvent.click(within(footOf(live.drawer())).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(live.drawer()), { target: { value: EDITED } });
      fireEvent.click(sendEdited(live.drawer()));
      await waitFor(() => expect(sends(daemon)).toHaveLength(1));
      live.swap(card({ ...drafted(), state: "sent", decision: "sent_edited" }));
      expect(within(live.drawer()).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
      await act(async () => answer(new Response(null, { status: 204 })));
      await waitFor(() => expect(learningOf(live.drawer())).not.toBeNull());
    });

    it("offers no learning when the card names no project to add it to", async () => {
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
      const drawer = await peekAs({ ...card(drafted()), project: undefined });
      fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Edit" }));
      fireEvent.change(field(drawer), { target: { value: EDITED } });
      fireEvent.click(sendEdited(drawer));
      await waitFor(() => expect(sends(daemon)).toHaveLength(1));
      await waitFor(() => expect(within(drawer).queryByRole("textbox", { name: "Edited answer" })).toBeNull());
      await new Promise((done) => setTimeout(done, 20));
      expect(learningOf(drawer)).toBeNull();
    });

    it("opens the edit field when the address asks to edit this card", async () => {
      fakeDaemon({});
      await renderApp(
        withFleet(
          <FactoryContext.Provider value={{ p0: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal", director: "foundry-director" } }}>
            <Shell.Provider value={noShell}>
              <FlowPeek card={card(drafted())} projects={projects} here={ME} onClose={vi.fn()} />
            </Shell.Provider>
          </FactoryContext.Provider>,
          { connected: true },
        ),
        "/?edit=o__r__42__1",
      );
      expect(field(screen.getByRole("complementary")).value).toBe(ANSWER);
    });

    it("opens no edit field when the address asks to edit another card", async () => {
      fakeDaemon({});
      await renderApp(
        withFleet(
          <FactoryContext.Provider value={{ p0: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal", director: "foundry-director" } }}>
            <Shell.Provider value={noShell}>
              <FlowPeek card={card(drafted())} projects={projects} here={ME} onClose={vi.fn()} />
            </Shell.Provider>
          </FactoryContext.Provider>,
          { connected: true },
        ),
        "/?edit=o__r__7__1",
      );
      expect(within(screen.getByRole("complementary")).queryByRole("textbox", { name: "Edited answer" })).toBeNull();
    });

    it("offers no learning after an unchanged Send answer", async () => {
      const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok });
      const drawer = await peekAs(card(drafted()));
      fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Send answer" }));
      await within(drawer).findByRole("status");
      expect(sends(daemon)).toHaveLength(1);
      expect(learningOf(drawer)).toBeNull();
    });
  });

  describe("a retry draft", () => {
    const REASON = "test (6) is failing on main too, at 1ab261f. Not this run's fault.";
    const RETRY_NAME = "Retry, and post the Director's reason";
    const retryDraft = (extra: Partial<Draft> = {}): Draft => ({
      kind: "stuck_retry",
      state: "drafted",
      retry: {
        reason: REASON,
        checks: ["test (6)", "lint"],
        commit: "1ab261f",
      },
      ...extra,
    });
    const stuckItem: AttentionItem = {
      ...notice,
      id: "r1",
      kind: "run_stuck",
      what: "Run stuck: o/r#42",
      todo: "retry",
      retryable: true,
    };
    const stuckCard = (draft: Draft | undefined, retryable = true): Placed => {
      const up = heldUp({
        run: "o__r__42__1",
        kind: "stuck",
        reason: "Stuck: CI check test (6) failed on a test this pull request does not touch",
        retryable,
        ...(draft && { draft }),
      });
      return placed({
        key: up.run,
        kind: "run",
        column: "need",
        issue: 42,
        issueUrl: "https://github.com/o/r/issues/42",
        title: "Demo seed",
        run: { item: up, held: up.kind },
        items: [{ ...stuckItem, retryable }],
        terminals: [],
        lead: undefined,
      });
    };
    const rowsOf = (part: HTMLElement) => [...part.querySelectorAll("dl > div")].map((r) => [r.querySelector("dt")!.textContent, r.querySelector("dd")!.textContent]);

    it("shows the Director line, RETRY DRAFT with the reason, then each failing check with the default branch commit, and Then, in that order", async () => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(retryDraft()));
      const part = partOf(drawer)!;
      expect(part.getAttribute("data-director-peek")).toBe("drafted");
      const text = part.textContent!;
      const order = ["Director", "drafted", "RETRY DRAFT", REASON, "test (6)", "lint", "Then", "comments on #42, sets factory:ready"];
      let at = -1;
      for (const piece of order) {
        const next = text.indexOf(piece, at + 1);
        expect(next, piece).toBeGreaterThan(at);
        at = next;
      }
      expect(rowsOf(part)).toEqual([
        ["test (6)", "failing on the default branch at 1ab261f"],
        ["lint", "failing on the default branch at 1ab261f"],
        ["Then", "comments on #42, sets factory:ready"],
      ]);
      expect(text).not.toContain("DRAFT ANSWER");
      expect(text).not.toContain("THE RUN ASKED");
    });

    it("shows no DRAFT ANSWER even when the retry draft carries an answer", async () => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(retryDraft({ answer: { text: "stray answer", citations: [{ kind: "issue" }], learnings: [] } })));
      const text = partOf(drawer)!.textContent!;
      expect(text).toContain("RETRY DRAFT");
      expect(text).not.toContain("DRAFT ANSWER");
      expect(text).not.toContain("stray answer");
    });

    it("puts the Director part under the stuck run's RUN · STUCK block", async () => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(retryDraft()));
      expect(drawer.querySelector("[data-reason]")).toBeNull();
      const box = drawer.querySelector("[data-run-message]")!;
      expect(box.getAttribute("data-run-message")).toBe("stuck");
      expect(box.textContent).toContain("Stuck: CI check test (6) failed on a test this pull request does not touch");
      expect(before(box, partOf(drawer)!)).toBe(true);
    });

    it("shows no check rows when the draft does not rest on failing checks", async () => {
      fakeDaemon({});
      const drawer = await peekAs(
        stuckCard(
          retryDraft({
            retry: { reason: "The model request failed with a server error." },
          }),
        ),
      );
      expect(rowsOf(partOf(drawer)!)).toEqual([
        ["Then", "comments on #42, sets factory:ready"],
      ]);
    });

    it("has Retry and Leave in the foot, once each in the drawer, and no Edit", async () => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(retryDraft()));
      const foot = footOf(drawer);
      expect(within(foot).getByRole("button", { name: RETRY_NAME })).toBeDefined();
      expect(within(foot).getByRole("button", { name: "Leave" })).toBeDefined();
      expect(within(drawer).getAllByRole("button", { name: /^Retry/ })).toHaveLength(1);
      expect(within(drawer).getAllByRole("button", { name: "Leave" })).toHaveLength(1);
      expect(within(drawer).queryByRole("button", { name: "Edit" })).toBeNull();
    });

    it("Retry in the foot posts the item's send, not its retry", async () => {
      const daemon = fakeDaemon({
        "POST /api/attention/:id/send": ok,
        "POST /api/attention/:id/retry": ok,
      });
      const drawer = await peekAs(stuckCard(retryDraft()));
      fireEvent.click(within(footOf(drawer)).getByRole("button", { name: RETRY_NAME }));
      await waitFor(() => expect(posted(daemon, "/api/attention/r1/send")).toBe(true));
      expect(posted(daemon, "/api/attention/r1/retry")).toBe(false);
    });

    it("Leave in the foot posts the item's leave and the Director part goes", async () => {
      const daemon = fakeDaemon({ "POST /api/attention/:id/leave": ok });
      const drawer = await peekAs(stuckCard(retryDraft()));
      fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Leave" }));
      await waitFor(() => expect(posted(daemon, "/api/attention/r1/leave")).toBe(true));
      await waitFor(() => expect(partOf(drawer)).toBeNull());
      expect(within(footOf(drawer)).queryByRole("button", { name: "Leave" })).toBeNull();
    });

    it("shows no Director part and no Retry or Leave in the foot for a drafted retry on a run the factory does not mark retryable", async () => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(retryDraft(), false));
      expect(partOf(drawer)).toBeNull();
      expect(within(drawer).queryByRole("button", { name: RETRY_NAME })).toBeNull();
      expect(within(footOf(drawer)).queryByRole("button", { name: /^Retry/ })).toBeNull();
      expect(within(footOf(drawer)).queryByRole("button", { name: "Leave" })).toBeNull();
    });

    it.each(["waiting", "drafting", "sending", "posted", "readied", "dead", "refused", "left_for_person"])("a %s retry draft shows the Director line and its reason, with no RETRY DRAFT, no rows and no Retry or Leave in the foot", async (state) => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(retryDraft({ state, reason: `the ${state} reason` })));
      const part = partOf(drawer)!;
      expect(part.getAttribute("data-director-peek")).toBe(state);
      const text = part.textContent!;
      expect(text).toContain("Director");
      expect(text).toContain(`the ${state} reason`);
      expect(text).not.toContain("RETRY DRAFT");
      expect(text).not.toContain(REASON);
      expect(text).not.toContain("DRAFT ANSWER");
      expect(rowsOf(part)).toEqual([]);
      expect(within(drawer).queryByRole("button", { name: RETRY_NAME })).toBeNull();
      expect(within(footOf(drawer)).queryByRole("button", { name: "Leave" })).toBeNull();
    });

    it.each(["left", "not_drafted"])("shows no Director part for a %s retry draft", async (state) => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(retryDraft({ state })));
      expect(partOf(drawer)).toBeNull();
    });

    it("shows no Director part and no Retry in the foot for a stuck card with no draft", async () => {
      fakeDaemon({});
      const drawer = await peekAs(stuckCard(undefined));
      expect(partOf(drawer)).toBeNull();
      expect(within(footOf(drawer)).queryByRole("button", { name: /^Retry/ })).toBeNull();
    });

    describe("a held retry", () => {
      const WAITS = "Waits for `test (6)` and `lint` to pass on `main`.";
      const held = () => retryDraft({ state: "held", reason: WAITS });

      it("shows the Director line, what it waits for in the plain tone, the retry with its checks, and Then", async () => {
        fakeDaemon({});
        const drawer = await peekAs(stuckCard(held()));
        const part = partOf(drawer)!;
        expect(part.getAttribute("data-director-peek")).toBe("held");
        const text = part.textContent!;
        const order = ["Director", "held", WAITS, "RETRY DRAFT", REASON, "test (6)", "lint", "Then"];
        let at = -1;
        for (const piece of order) {
          const next = text.indexOf(piece, at + 1);
          expect(next, piece).toBeGreaterThan(at);
          at = next;
        }
        expect(within(part).getByText(WAITS).className).not.toContain("--flow-err");
        expect(rowsOf(part)).toEqual([
          ["test (6)", "failing on the default branch at 1ab261f"],
          ["lint", "failing on the default branch at 1ab261f"],
          ["Then", "comments on #42, sets factory:ready"],
        ]);
      });

      it("has Retry and Leave in the foot, and Retry posts the item's send at once", async () => {
        const daemon = fakeDaemon({ "POST /api/attention/:id/send": ok, "POST /api/attention/:id/retry": ok });
        const drawer = await peekAs(stuckCard(held()));
        const foot = footOf(drawer);
        expect(within(foot).getByRole("button", { name: "Leave" })).toBeDefined();
        fireEvent.click(within(foot).getByRole("button", { name: RETRY_NAME }));
        await waitFor(() => expect(posted(daemon, "/api/attention/r1/send")).toBe(true));
        expect(posted(daemon, "/api/attention/r1/retry")).toBe(false);
      });

      it("Leave in the foot posts the item's leave", async () => {
        const daemon = fakeDaemon({ "POST /api/attention/:id/leave": ok });
        const drawer = await peekAs(stuckCard(held()));
        fireEvent.click(within(footOf(drawer)).getByRole("button", { name: "Leave" }));
        await waitFor(() => expect(posted(daemon, "/api/attention/r1/leave")).toBe(true));
        await waitFor(() => expect(partOf(drawer)).toBeNull());
      });
    });
  });
});

describe("flow peek arbiter ruling", () => {
  const ruling = (extra: Partial<RunRuling> = {}): RunRuling => ({ k: 2, ids: ["f1", "f2"], machine: "forge", workspace: "fac/42-1-a2", ...extra });
  const arbiterPeek = (rule: RunRuling | undefined) => peek(runCard({ step: "pr-open", ...(rule && { ruling: rule }) }, "gate"));

  it("shows the part in progress with its heading, rows and no Rules as without a login", async () => {
    const { drawer } = await arbiterPeek(ruling());
    const part = within(drawer).getByRole("region", { name: "Director ruling" });
    expect(within(part).getByText("DIRECTOR · RULING")).toBeDefined();
    const rows = Object.fromEntries(within(part).getAllByRole("term").map((dt) => [dt.textContent, dt.nextElementSibling?.textContent]));
    expect(rows).toEqual({ Ruling: "2", Disputed: "f1, f2", Session: "fac/42-1-a2 · forge" });
    expect(within(part).getByText("Ruling in progress")).toBeDefined();
    expect(within(part).queryByText("unverified text from the Director's session")).toBeNull();
    expect(within(part).queryByRole("link")).toBeNull();
  });

  it("shows Rules as when the login is known", async () => {
    const { drawer } = await arbiterPeek(ruling({ login: "arb-bot" }));
    const part = within(drawer).getByRole("region", { name: "Director ruling" });
    expect(within(part).getByText("Rules as").nextElementSibling?.textContent).toBe("arb-bot");
  });

  it("lists each finding with its ruling as a word and its reason, and links the comment in a new tab", async () => {
    const findings = [
      { id: "f1", ruling: "wrong", reason: "the code does it" },
      { id: "f2", ruling: "stands", reason: "no test" },
      { id: "f3", ruling: "unsure", reason: "cannot tell" },
    ];
    const { drawer } = await arbiterPeek(ruling({ findings, comment: "https://github.com/o/r/pull/7#issuecomment-9" }));
    const part = within(drawer).getByRole("region", { name: "Director ruling" });
    expect(within(part).queryByText("Ruling in progress")).toBeNull();
    expect(within(part).getByText("unverified text from the Director's session")).toBeDefined();
    const items = within(part).getAllByRole("listitem");
    expect(items).toHaveLength(3);
    expect(items[0].textContent).toContain("f1");
    expect(items[0].textContent).toContain("Wrong");
    expect(items[0].textContent).toContain("the code does it");
    expect(items[1].textContent).toContain("Stands");
    expect(items[2].textContent).toContain("Unsure");
    expect(items[2].textContent).toContain("cannot tell");
    const link = within(part).getByRole("link", { name: "Comment on the pull request" });
    expect(link.getAttribute("href")).toBe("https://github.com/o/r/pull/7#issuecomment-9");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.querySelector('[data-icon="external-link"]')).not.toBeNull();
  });

  it("says the Director could not rule, and not that it is ruling, when it could not", async () => {
    const { drawer } = await arbiterPeek(ruling({ could_not_rule: true }));
    const part = within(drawer).getByRole("region", { name: "Director ruling" });
    expect(within(part).getByText("The Director could not rule")).toBeDefined();
    expect(within(part).queryByText("Ruling in progress")).toBeNull();
  });

  it("shows no Session row for a ruling found on an earlier attempt's comment", async () => {
    const { drawer } = await arbiterPeek(ruling({ machine: "", workspace: "", findings: [{ id: "f1", ruling: "wrong", reason: "r" }] }));
    const part = within(drawer).getByRole("region", { name: "Director ruling" });
    const rows = Object.fromEntries(within(part).getAllByRole("term").map((dt) => [dt.textContent, dt.nextElementSibling?.textContent]));
    expect(rows).toEqual({ Ruling: "2", Disputed: "f1, f2" });
  });

  it("shows no link when the ruling has no comment", async () => {
    const { drawer } = await arbiterPeek(ruling({ findings: [{ id: "f1", ruling: "wrong", reason: "r" }] }));
    expect(within(drawer).queryByText("Comment on the pull request")).toBeNull();
  });

  it("shows no part for a card with no ruling", async () => {
    const { drawer } = await arbiterPeek(undefined);
    expect(within(drawer).queryByRole("region", { name: "Director ruling" })).toBeNull();
    expect(within(drawer).queryByText("DIRECTOR · RULING")).toBeNull();
  });
});

describe("flow peek waiting for the Director's token", () => {
  const studio: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };
  const forge: MachineView = { ...studio, id: "m-forge", name: "forge", acting: true };

  async function peekWith(card: Placed, machines: MachineView[]) {
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />
        </Shell.Provider>,
        { connected: true, machines },
      ),
      "/",
    );
    return screen.getByRole("complementary");
  }

  it("shows the waiting line above its glance rows", async () => {
    const drawer = await peekWith(runCard({ activity: "waiting_for_director_token" }, "building"), [studio, forge]);
    const line = within(drawer).getByText("Waiting: the Director's token is not set on forge");
    const issue = within(drawer).getByText("Issue");
    expect(line.compareDocumentPosition(issue) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("shows no waiting line for another activity", async () => {
    const drawer = await peekWith(runCard({ activity: "ruling" }, "building"), [studio, forge]);
    expect(within(drawer).queryByText(/token is not set/)).toBeNull();
  });
});

describe("flow peek with the merge queue on", () => {
  const PR = "https://github.com/o/r/pull/7";
  const queued = (queue: RunQueue) => runCard({ run: "o__r__42__1", step: "pr-open", pr_url: PR, queue }, "merge", { prUrl: PR });

  it("takes a waiting card out of the queue, with Merge next and Open PR beside it", async () => {
    const daemon = fakeDaemon({ "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] } satisfies Changes) }, json(200, {}));
    const { drawer } = await peek(queued({ state: "waiting", head: "1".repeat(40), place: 2 }));
    expect(within(drawer).getByText("2 in the queue")).toBeDefined();
    expect(within(drawer).queryByRole("button", { name: "Merge" })).toBeNull();
    expect(within(drawer).getByRole("button", { name: "Merge next" })).toBeDefined();
    expect(within(drawer).getByRole("link", { name: "Open PR" })).toBeDefined();
    fireEvent.click(within(drawer).getByRole("button", { name: "Take out of the queue" }));
    await within(drawer).findByRole("button", { name: "Taken out" });
    expect(daemon.calls.map((c) => [c.method, c.url, c.body])).toEqual([["POST", "/api/factory/runs/o__r__42__1/queue", { do: "take-out" }]]);
  });
});

describe("flow peek and the recently viewed cards", () => {
  beforeEach(() => localStorage.clear());

  const header = () => screen.getByRole("heading", { level: 2 }).previousElementSibling as HTMLElement;
  const pill = () => header().querySelector("[data-stage-pill]") as HTMLElement;
  const dot = () => /bg-\(--flow-\w+\)/.exec(pill().querySelector("[data-stage-dot]")?.className ?? "")?.[0];
  const kept = () => (JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]") as { id: string }[]).map((entry) => entry.id);
  const other = placed({ key: "w9", title: "other", workspaces: [{ workspace: view({ id: "w9", name: "other" }), machine: studio }] });

  it.each([
    ["need", "Need you", "bg-(--flow-accent)"],
    ["next", "Up next", "bg-(--flow-muted)"],
    ["building", "Building", "bg-(--flow-accent)"],
    ["gate", "Gate", "bg-(--flow-warn)"],
    ["merge", "Ready for merge", "bg-(--flow-ok)"],
  ] as const)("shows a card in %s as %s with that stage's dot", async (column, name, color) => {
    await peek(placed({ column }));
    expect(pill().textContent).toBe(name);
    expect(dot()).toBe(color);
  });

  it("says where the card moved from while it is open, and follows the card's stage", async () => {
    const card = runCard({}, "building");
    recordViewed(card, card.title);
    let move: (column: Column) => void = () => {};
    function Moving() {
      const [column, setColumn] = useState<Column>("gate");
      useEffect(() => {
        move = setColumn;
      }, []);
      return <FlowPeek card={runCard({}, column)} projects={projects} here={ME} onClose={() => {}} />;
    }
    await renderApp(
      withFleet(
        <Shell.Provider value={noShell}>
          <Moving />
        </Shell.Provider>,
        { connected: true },
      ),
      "/",
    );
    expect(pill().textContent).toBe("Gate moved from Building");
    act(() => move("merge"));
    expect(pill().textContent).toBe("Ready for merge moved from Building");
    act(() => move("building"));
    expect(pill().textContent).toBe("Building");
  });

  it.each(["Attach", "Open workspace"])("puts the card first when you open its terminal with %s", async (name) => {
    const card = runCard({}, "gate");
    recordViewed(runCard({}, "building"), card.title);
    recordViewed(other, other.title);
    const { drawer } = await peek(card);
    expect(kept()).toEqual(["w9", "p0#42"]);
    fireEvent.click(within(drawer).getByRole("link", { name }));
    expect(kept()).toEqual(["p0#42", "w9"]);
  });

  it("puts the card first when you open the session that needs you", async () => {
    const waiting = sessionRow("waiting_for_you");
    const item: AttentionItem = { id: "i1", kind: "session_waiting", project: null, machine: ME, machine_name: "foundry-studio", what: "Asks", todo: "answer", terminal: "t1", issue_url: null, pr_url: null, retryable: false };
    const card = placed({ column: "need", terminals: [waiting], lead: waiting, items: [item] });
    recordViewed(card, card.title);
    recordViewed(other, other.title);
    const { drawer } = await peek(card);
    fireEvent.click(within(drawer).getByRole("link", { name: "Open" }));
    expect(kept()).toEqual(["k", "w9"]);
  });

  it("leaves the order alone when you follow a link that opens no terminal", async () => {
    const card = runCard({}, "gate");
    recordViewed(card, card.title);
    recordViewed(other, other.title);
    const { drawer } = await peek(card);
    const issue = within(drawer).getAllByRole("link", { name: "#42" })[0];
    issue.addEventListener("click", (event) => event.preventDefault());
    fireEvent.click(issue);
    expect(kept()).toEqual(["w9", "p0#42"]);
  });
});
