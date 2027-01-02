import { describe, expect, it } from "vitest";
import type { AnyRecord, SessionState, Shipping } from "./api";
import type { AttentionItem } from "./attention/attention";
import { archivesAtOnce, nothingRuns } from "./ends";
import { fleet, locate, settledSessions, withFactory } from "./fleet";
import { flowBoard, type FlowBoard, type FlowInput } from "./flow/place";
import type { ReviewSession } from "./generated/wire";
import { destinations } from "./jump";
import { factoryStatus, liveRun, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

const RUN = "fac/12-1";
const SETTINGS = settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }], projects: [{ id: "p1", name: "demo", repo: "https://github.com/o/r" }] });
const REVIEW: ReviewSession = { pull_request: 41, round: 3, persona: "security", head: "abc", panel: [{ id: "security", name: "Security" }] };

function reviewer(id: string, terminalId: string, state: SessionState, review: Partial<ReviewSession> = {}): AnyRecord {
  const made = session(ME, id, "gate", terminalId, state, { name: "Security · pull request 41" });
  if (made.kind !== "session") throw new Error("not a session");
  return { ...made, body: { ...made.body, conversation: `c-${id}`, review: { ...REVIEW, ...review } } };
}

const live = (state: SessionState = "working"): AnyRecord[] => [terminal(ME, "rt", "gate"), reviewer("r1", "rt", state)];
const closed = (): AnyRecord[] => [terminal(ME, "rt", "gate", "exited", { deleted: true }), reviewer("r1", "rt", "finished", { outcome: "finished", findings: 2, end: { open: 2 } })];
const place = (extra: AnyRecord[], name = "fac/12-1-g1"): AnyRecord[] => [sample(ME, 1), workspace(ME, "gate", name), ...extra];
const machinesOf = (records: AnyRecord[]) => fleet(records, SETTINGS, {}, [ME]);
const builder = (): AnyRecord[] => [terminal(ME, "bt", "gate"), session(ME, "b1", "gate", "bt", "idle")];

function board(records: AnyRecord[], extra: Partial<FlowInput> = {}): FlowBoard {
  const said = { p1: { ...factoryStatus("p1", {}).p1, runs: [liveRun({ run: RUN, step: "building", pr_url: "https://github.com/o/r/pull/41", workspaces: ["gate"] })] } };
  return flowBoard({
    machines: withFactory(machinesOf(records), "statuses" in extra ? extra.statuses : said),
    statuses: said,
    attention: [],
    hostSessions: [],
    hostWorkspaces: [],
    prs: {},
    projects: SETTINGS.projects,
    projectFactory: {},
    versions: new Map(),
    records,
    synced: true,
    onHost: {},
    ...extra,
  });
}

const cards = (records: AnyRecord[]) => Object.values(board(records).columns).flat();

describe("a pull request's review on its card", () => {
  const review = (found: FlowBoard) => Object.values(found.columns).flat().map((c) => [c.key, c.review?.line]);

  it("is on the card of its run, while it runs and after", () => {
    expect(review(board(place([...builder(), ...live()])))).toEqual([[RUN, "Review · round 3 · no findings yet"]]);
    expect(review(board(place([...builder(), ...closed()])))).toEqual([[RUN, "Review · round 3 · 2 findings"]]);
  });

  it("is on the card of the run whose pull request it read, when its workspace is gone", () => {
    const records = [workspace(ME, "next", "fac/12-1"), ...place(closed()).map((r) => (r.kind === "workspace" ? { ...r, deleted: true } : r))];
    const runs = [liveRun({ run: RUN, step: "building", pr_url: "https://github.com/o/r/pull/41", workspaces: ["next"] })];
    expect(review(board(records, { statuses: { p1: { ...factoryStatus("p1", {}).p1, runs } } }))).toEqual([[RUN, "Review · round 3 · 2 findings"]]);
  });

  it("is on no card of another pull request or project", () => {
    const at = (pr_url: string, project = "p1") => ({ [project]: { ...factoryStatus(project, {})[project], runs: [liveRun({ run: "fac/13-1", step: "building", pr_url, workspaces: [] })] } });
    for (const statuses of [at("https://github.com/o/r/pull/42"), at("https://github.com/o/s/pull/41", "p2")]) expect(review(board(place(closed()), { statuses }))).toEqual([["fac/13-1", undefined]]);
  });
});

describe("a review's sessions are in no other list", () => {
  it("leaves them out of a workspace's sessions and shells", () => {
    const [machine] = machinesOf(place([...builder(), ...live()]));
    expect(machine.workspaces[0].sessions.map((s) => s.id)).toEqual(["b1"]);
    expect(machine.workspaces[0].shells).toEqual([]);
    expect(machine.workspaces[0].reviewers?.map((s) => [s.id, s.name])).toEqual([["r1", "Security"]]);
  });

  it("leaves a closed one out of a machine's settled sessions", () => {
    const [machine] = machinesOf(place(closed()));
    expect(machine.settled).toEqual([]);
    expect(machine.workspaces[0].reviewers).toBeUndefined();
    expect(machine.workspaces[0].ended).toBeUndefined();
  });

  it("keeps a closed one readable by its own terminal", () => {
    expect(settledSessions(place(closed()), 0).map((s) => s.id)).toEqual(["r1"]);
  });

  it("still finds a live one by its terminal", () => {
    expect(locate(machinesOf(place(live())), "rt")).toMatchObject({ session: "r1", name: "Security", label: "Working" });
  });

  it("leaves them out of a card's terminal rows and its lead", () => {
    const [card] = cards(place([...builder(), ...live("waiting_for_you")]));
    expect(card.terminals.map((t) => t.terminal)).toEqual(["bt"]);
    expect(card.lead?.terminal).toBe("bt");
  });

  it("leaves them out of the column rule", () => {
    const manual = place(live("working"), "fix login");
    const pr = { number: 41, url: "https://github.com/o/r/pull/41", state: "open" as const, draft: false };
    const found = board(manual, { statuses: undefined, prs: { gate: { pr } as unknown as Shipping } });
    expect(found.columns.merge.map((c) => c.key)).toEqual(["gate"]);
    expect(found.columns.building).toEqual([]);
    for (const state of ["waiting_for_you", "stuck", "failed", "idle"] as const) expect(Object.values(board(place(live(state)), { statuses: undefined }).columns).flat()).toEqual([]);
  });

  it("raises nothing in Need you for one that waits for a person", () => {
    const item: AttentionItem = { id: "session_waiting:r1", kind: "session_waiting", project: null, machine: ME, machine_name: "studio", what: "waits", todo: "", terminal: "rt", issue_url: null, pr_url: null, retryable: false };
    const found = board(place([...builder(), ...live("waiting_for_you")]), { attention: [item] });
    expect(found.columns.need).toEqual([]);
    expect(Object.values(found.columns).flat()).toHaveLength(1);
  });

  it("leaves them out of Jump to, live and closed", () => {
    for (const records of [place([...builder(), ...live()]), place([...builder(), ...closed()])]) {
      const found = destinations(machinesOf(records));
      expect(JSON.stringify(found.map((d) => [d.title, "terminal" in d ? d.terminal : ""]))).not.toMatch(/Security|rt/);
      expect(found.filter((d) => d.kind === "terminal")).toHaveLength(1);
    }
  });

  it("does not offer to archive a workspace where one is open", () => {
    const keys = (records: AnyRecord[]) => destinations(machinesOf(records)).map((d) => d.key);
    expect(keys(place([]))).toContain("archive:gate");
    expect(keys(place(live()))).not.toContain("archive:gate");
  });

  it("does not archive at once while one runs", () => {
    const busy = machinesOf(place(live()))[0].workspaces[0];
    expect(nothingRuns(busy)).toBe(false);
    expect(archivesAtOnce(busy, false)).toBe(false);
    expect(nothingRuns(machinesOf(place(live("finished")))[0].workspaces[0])).toBe(true);
  });
});
