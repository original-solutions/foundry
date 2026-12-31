import { cleanup, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { type AnyRecord, type Briefs, type FactoryStatus, type HostSession, machineQuery } from "../api";
import { apply, emptyState, fleet, type FleetState, type MachineView, withFactory } from "../fleet";
import { JumpPalette } from "../JumpPalette";
import { Shell, type ShellValue } from "../pages";
import { TerminalActions } from "../TerminalMenu";
import { factoryStatus, heldUp, liveRun, ME, OTHER, session, settings, terminal, workspace } from "../test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "../test-utils";
import { FlowCard } from "./FlowCard";
import { FlowPeek } from "./FlowPeek";
import { flowBoard, type FlowCard as Placed } from "./place";

vi.mock("../TerminalPane", () => ({ TerminalPane: () => null }));

const RUN = "o__r__12__1";
const SETTINGS = settings({
  machines: [
    { id: ME, name: "studio", address: "a", key: "" },
    { id: OTHER, name: "mini", address: "b", key: "" },
  ],
  projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }],
});

type Ran = { id: string; provider?: string; model: string; row: string; heading: string };

const RAN: Ran[] = [
  { id: "s1", provider: "claude", model: "opus", row: "claude", heading: "Claude said" },
  { id: "s2", provider: "codex", model: "claude-tuned-gpt", row: "codex", heading: "Codex said" },
  { id: "s3", provider: "antigravity", model: "gemini-4-neon-low", row: "antigravity", heading: "Antigravity said" },
  { id: "s4", model: "codex-looking", row: "claude", heading: "Claude said" },
  { id: "s5", provider: "newcomer", model: "newer-model", row: "newcomer", heading: "newcomer said" },
];

const briefs: Briefs = Object.fromEntries(RAN.map(({ id }) => [id, { title: null, now: null, said: `Words of ${id}` }]));

function by(provider: string | undefined, record: AnyRecord, extra: Record<string, unknown> = {}): AnyRecord {
  return { ...record, body: { ...record.body, ...(provider && { provider }), ...extra } } as AnyRecord;
}

const working: AnyRecord[] = [
  workspace(ME, "w1", "fac/12-1"),
  ...RAN.flatMap(({ id, provider, model }, i) => [
    terminal(ME, `t-${id}`, "w1", "running", { version: i + 1 }),
    by(provider, session(ME, id, "w1", `t-${id}`, "idle", { model, version: i + 1 })),
  ]),
];

const building = { ...factoryStatus("p1", {}).p1, runs: [liveRun({ run: RUN, step: "building", workspaces: ["w1"] })] };
const stuck = { ...factoryStatus("p1", {}).p1, held_up: [heldUp({ run: RUN, kind: "stuck", workspaces: ["w1"] })] };

function heard(records: AnyRecord[], status?: FactoryStatus): FleetState {
  const state = apply(emptyState, { type: "state", protocol: 1, records, settings: SETTINGS, online: [ME, OTHER] });
  return status ? apply(state, { type: "factory_status", protocol: 1, status }) : state;
}

const seen = (state: FleetState): MachineView[] => withFactory(fleet(state.records, state.settings, briefs, state.online), state.factory);

function placedCard(state: FleetState, key: string, relays: Pick<Parameters<typeof flowBoard>[0], "hostSessions" | "hostWorkspaces"> = { hostSessions: [], hostWorkspaces: [] }): Placed {
  const board = flowBoard({
    machines: seen(state),
    statuses: state.factory,
    attention: [],
    ...relays,
    prs: {},
    projects: state.settings.projects,
    projectFactory: {},
    versions: new Map(state.records.flatMap((r): [string, number][] => (r.kind === "session" || r.kind === "terminal" ? [[r.body.id, r.version]] : []))),
    records: state.records,
    synced: state.synced,
    onHost: {},
  });
  const found = Object.values(board.columns).flat().filter((card) => card.key === key);
  expect(found).toHaveLength(1);
  return found[0];
}

const shell: ShellValue = {
  openJump: () => {},
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

const rowTexts = (list: HTMLElement) => within(list).getAllByRole("listitem").map((row) => row.textContent ?? "");

async function cardRows(card: Placed, machines: MachineView[]) {
  await renderApp(<Shell.Provider value={shell}>{withFleet(<FlowCard card={card} now={Date.now()} projects={SETTINGS.projects} machines={machines} typical={undefined} />, { machines })}</Shell.Provider>);
  const texts = rowTexts(screen.getByRole("article"));
  cleanup();
  return texts;
}

async function peekRows(card: Placed, machines: MachineView[], label = "Terminals") {
  await renderApp(withFleet(<Shell.Provider value={shell}><FlowPeek card={card} projects={SETTINGS.projects} here={ME} onClose={() => {}} /></Shell.Provider>, { machines }));
  const texts = rowTexts(screen.getByRole("list", { name: label }));
  cleanup();
  return texts;
}

const startsWith = (names: string[]) => names.map((name) => expect.stringMatching(new RegExp(`^${name}`)));

let wide: boolean;

beforeEach(() => {
  wide = true;
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query === "(min-width: 768px)" && wide, addEventListener: () => {}, removeEventListener: () => {} }));
  fakeDaemon({
    "POST /api/sessions/:id/trail": () => json(200, { steps: [] }),
    "/api/sessions/:id/trail": () => json(200, { steps: [] }),
    "/api/workspaces/:id/changes": () => json(200, { base: "main", commits: [], files: [] }),
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("a session is named by its own provider", () => {
  it("on its row of a Flow card and of the card's peek", async () => {
    const state = heard(working, building);
    const card = placedCard(state, RUN);
    const expected = startsWith(RAN.map(({ row, model }) => `${row}${model}`));
    expect(await cardRows(card, seen(state))).toEqual(expected);
    expect(await peekRows(card, seen(state))).toEqual(expected);
  });

  it.each(RAN)("in the jump palette's preview of $id, run by $provider", async ({ id, model, heading }) => {
    const machines = seen(heard(working, building));
    const view = await renderApp(<JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} />);
    view.client.setQueryData(machineQuery.queryKey, ME);
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: model } });
    const peek = await within(dialog).findByRole("region", { name: `Preview of fac/12-1 / ${model}` });
    expect(within(peek).getByText(`Words of ${id}`)).toBeDefined();
    expect(within(peek).getAllByText(/ said$/).map((h) => h.textContent)).toEqual([heading]);
  });

  it.each(RAN)("in the preview beside a phone's actions for $id, run by $provider", async ({ id, model, heading }) => {
    wide = false;
    const machines = seen(heard(working, building));
    const view = await renderApp(
      withFleet(
        <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
          <JumpPalette machines={machines} open onOpenChange={() => {}} onCreate={() => {}} />
        </TerminalActions>,
        { machines },
      ),
    );
    view.client.setQueryData(machineQuery.queryKey, ME);
    const dialog = await screen.findByRole("dialog", { name: "Jump to" });
    fireEvent.click(within(dialog).getByRole("button", { name: `Actions for fac/12-1 / ${model}` }));
    const peek = within(dialog).getByRole("region", { name: `Preview of fac/12-1 / ${model}` });
    expect(within(peek).getByText(`Words of ${id}`)).toBeDefined();
    expect(within(peek).getAllByText(/ said$/).map((h) => h.textContent)).toEqual([heading]);
  });

  it.each(RAN)("on the row a stuck run keeps of ended session $id, run by $provider", async ({ id, provider, model, row }) => {
    const ended = [
      workspace(ME, "w1", "fac/12-1"),
      terminal(ME, `t-${id}`, "w1", "exited", { deleted: true }),
      by(provider, session(ME, id, "w1", `t-${id}`, "failed", { model, since: Date.now() - 60_000 }), { conversation: `c-${id}`, run: RUN }),
    ];
    const state = heard(ended, stuck);
    const card = placedCard(state, RUN);
    expect(card.terminals).toMatchObject([{ settled: true }]);
    expect(await cardRows(card, seen(state))).toEqual(startsWith([`${row}${model}`]));
    expect(await peekRows(card, seen(state))).toEqual(startsWith([`${row}${model}`]));
  });
});

describe("a session with no model of its own", () => {
  it("shows its provider once on its row of a Flow card and of the card's peek, not again as its model", async () => {
    const state = heard([workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1"), by("grok", session(ME, "s1", "w1", "t1", "idle", { model: "" }))], building);
    const card = placedCard(state, RUN);
    expect(await cardRows(card, seen(state))).toEqual([expect.stringMatching(/^grokIdle/)]);
    expect(await peekRows(card, seen(state))).toEqual([expect.stringMatching(/^grokIdle/)]);
  });

  it("shows its provider once on the Done row of a run in Ready for merge", async () => {
    const merging = { ...building, runs: [liveRun({ run: RUN, step: "pr-open", workspaces: ["w1"] })] };
    const state = heard([workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1"), by("grok", session(ME, "s1", "w1", "t1", "idle", { model: "" }))], merging);
    expect(await cardRows(placedCard(state, RUN), seen(state))).toEqual([expect.stringMatching(/^grokDone/)]);
  });

  it("shows its provider beside gate in a gate workspace, live and ended", async () => {
    const gating = { ...building, runs: [liveRun({ run: RUN, step: "building", workspaces: ["w1"], gating: true, holds_gate: true })] };
    const at = (terminals: AnyRecord[]) => heard([workspace(ME, "w1", "fac/12-1"), workspace(ME, "g1", "fac/12-1-g1"), ...terminals], gating);
    const running = at([terminal(ME, "tg", "g1"), by("grok", session(ME, "sg", "g1", "tg", "working", { model: "" }))]);
    expect(await cardRows(placedCard(running, RUN), seen(running))).toEqual(startsWith(["gategrok"]));
    const over = at([terminal(ME, "tg", "g1", "exited", { deleted: true }), by("grok", session(ME, "sg", "g1", "tg", "finished", { model: "" }))]);
    expect(await cardRows(placedCard(over, RUN), seen(over))).toEqual(startsWith(["gategrok"]));
  });
});

describe("a row that is not named by a provider", () => {
  it("reads gate in a gate workspace, whichever agent runs there", async () => {
    const records = [...working, workspace(ME, "g1", "fac/12-1-g1"), terminal(ME, "tg", "g1"), by("codex", session(ME, "sg", "g1", "tg", "working", { model: "opus", version: 90 }))];
    const state = heard(records, { ...building, runs: [liveRun({ run: RUN, step: "building", workspaces: ["w1"], gating: true, holds_gate: true })] });
    const card = placedCard(state, RUN);
    const gate = { terminals: card.terminals.filter((t) => t.terminal === "tg") };
    expect(await cardRows({ ...card, ...gate }, seen(state))).toEqual(startsWith(["gateopus"]));
    expect(await peekRows({ ...card, ...gate }, seen(state))).toEqual(startsWith(["gateopus"]));
  });

  it("reads a seat's own name, and leaves the shadow council's row as it was", async () => {
    const records = [...working, workspace(ME, "x1", "fac/12-1-s1"), terminal(ME, "tx", "x1"), by("codex", session(ME, "sx", "x1", "tx", "working", { model: "opus", name: "intent", version: 90 }))];
    const state = heard(records, building);
    const card = placedCard(state, RUN);
    expect((await cardRows(card, seen(state))).filter((text) => text.startsWith("shadow"))).toEqual([expect.stringMatching(/^shadow council 1Working/)]);
    expect(await peekRows(card, seen(state), "Shadow council 1")).toEqual(startsWith(["intentopus"]));
  });

  it("reads claude for a relay, which has no session record", async () => {
    const relay: HostSession = {
      session: "vs1",
      generation: 1,
      owner: OTHER,
      workspace: "vw1",
      project: "p1",
      task: { kind: "manual" },
      state: "working",
      offset: 0,
      prompts: 0,
      steps: { launch: 0, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "person" },
      power: "running",
    };
    const state = heard([]);
    const card = placedCard(state, "vw1", { hostSessions: [relay], hostWorkspaces: [{ workspace: "vw1", owner: OTHER, name: "far task", project: "p1", branch: "b", source: "main", power: "running" }] });
    expect(await cardRows(card, seen(state))).toEqual(startsWith(["claude"]));
  });
});
