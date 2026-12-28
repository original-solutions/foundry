import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import type { FactoryOverview, FactoryStatus, ProjectFactory } from "./api";
import { GITHUB_SPENT, readFactory, todoCount } from "./factoryReadout";
import { ME, OTHER, settings } from "./test-fixtures";

const ON: ProjectFactory = { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" };
const APP = { kind: "app" as const, slug: "foundry-app" };

function status(extra: Partial<FactoryStatus> = {}): FactoryStatus {
  return { project: "p1", pass: 3, holds: true, generation: 7, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: APP, ...extra };
}

const overview = (...statuses: FactoryStatus[]): FactoryOverview => ({
  settings: { paused: false, poll_seconds: 30, feedback_seconds: 300, max_runs: 2, max_gates: 3, model: "opus", effort: "high", pool: "ignore" },
  projects: statuses.map((s, i) => ({ id: `p${i + 1}`, name: `p${i + 1}`, factory: ON, writer: ME, status: s })),
});

const count = (answer: FactoryOverview) => todoCount(readFactory(answer, undefined, settings({}), (id) => id));

describe("todoCount", () => {
  it("adds up every line that needs the reader, across projects", () => {
    const owner = status({ owner_ignored: true, credential: { kind: "login", login: "tom" } });
    expect(count(overview(owner, status({ credential: { kind: "login", login: "tom" } }), status()))).toBe(3);
  });

  it("does not count a project that only waits", () => {
    expect(count(overview(status({ holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 } }), status()))).toBe(0);
  });

  it("counts a fleet pool with no enabled accounts once", () => {
    const empty = status({ pool: { state: "no_accounts" } });
    expect(count(overview(empty, empty))).toBe(1);
  });

  it("does not count, or call shared, a pool that only projects with their factory off report", () => {
    const answer = overview(status({ pool: { state: "no_accounts" } }), status({ pool: { state: "no_accounts" } }));
    const off = { ...answer, projects: answer.projects.map((p) => ({ ...p, factory: { ...ON, on: false } })) };
    const reading = readFactory(off, undefined, settings({}), (id) => id);
    expect(reading.pool).toBeUndefined();
    expect(todoCount(reading)).toBe(0);
  });

  it("keeps the pool line of a project that is off when it differs from the one the running projects share", () => {
    const answer = overview(status({ pool: { state: "free" } }), status({ pool: { state: "free" } }), status({ pool: { state: "spent" } }));
    answer.projects[2].factory = { ...ON, on: false };
    const reading = readFactory(answer, undefined, settings({}), (id) => id);
    expect(reading.pool?.line).toContain("Model pool: free");
    expect(reading.shown[0].facts.routine.join()).not.toContain("Model pool");
    expect(reading.shown[2].facts.routine.join()).toContain("Model pool: spent");
  });
});

describe("dismissed problems", () => {
  const read = (answer: FactoryOverview, ...dismissed: string[]) => readFactory(answer, undefined, settings({ dismissed }), (id) => id);
  const cards = (reading: ReturnType<typeof readFactory>, i = 0) => reading.shown[i].facts.problems.flatMap((p) => p.cards);
  const LOGIN = { kind: "login" as const, login: "tom" };

  it("names each problem by its project and kind, whatever its wording, and each foreign claim by its issue", () => {
    const all = status({
      idle: "Vims has not answered for 547 passes",
      owner_ignored: true,
      credential: LOGIN,
      pool: { state: "no_accounts" },
      to_remove: [{ kind: "vims", run: "r", name: "fac-1-1" }],
      foreign: [
        { issue: 33, title: "Taken", state: "claimed" },
        { issue: 34, title: "Taken too", state: "claimed" },
      ],
    });
    expect(cards(read(overview(all)))).toEqual(["factory_idle:p1", "owner_ignored:p1", "credential_login:p1", "pool_no_accounts:p1", "workspaces_to_remove:p1", "foreign_claim:p1__33", "foreign_claim:p1__34"]);
  });

  it("tells a lease held elsewhere, a missing credential and a missing status apart from an idle factory", () => {
    expect(cards(read(overview(status({ holds: false, not_holding: { kind: "held_by", machine: OTHER, generation: 9 } }))))).toEqual(["lease_elsewhere:p1"]);
    expect(cards(read(overview(status({ holds: false, not_holding: { kind: "no_token", login: "bot" } }))))).toEqual(["factory_idle:p1"]);
    expect(cards(read(overview(status({ credential: null }))))).toEqual(["credential_missing:p1"]);
    const none = overview(status());
    none.projects[0].status = null;
    expect(cards(read(none))).toEqual(["no_status:p1"]);
  });

  it("keeps an idle factory dismissed when a later pass words the reason otherwise", () => {
    const at = (passes: number) => read(overview(status({ idle: `Vims has not answered for ${passes} passes` })), "factory_idle:p1");
    for (const reading of [at(547), at(548)]) {
      expect(reading.shown[0].facts.problems).toEqual([]);
      expect(reading.shown[0].facts.dismissed.map((p) => p.cards)).toEqual([["factory_idle:p1"]]);
      expect(todoCount(reading)).toBe(0);
    }
  });

  it("leaves another problem of the project, and the same problem of another project, as they were", () => {
    const both = status({ owner_ignored: true, credential: LOGIN });
    const reading = read(overview(both, both), "credential_login:p1");
    expect(cards(reading, 0)).toEqual(["owner_ignored:p1"]);
    expect(cards(reading, 1)).toEqual(["owner_ignored:p2", "credential_login:p2"]);
    expect(reading.shown.map((s) => s.standing)).toEqual(["attention", "attention"]);
    expect(todoCount(reading)).toBe(3);
  });

  it("shows a foreign claim that came after the others were dismissed", () => {
    const claims = (...issues: number[]) => status({ foreign: issues.map((issue) => ({ issue, title: "Taken", state: "claimed" })) });
    const reading = read(overview(claims(33, 34)), "foreign_claim:p1__33");
    expect(reading.shown[0].facts.problems.map((p) => p.claims?.map((c) => c.issue))).toEqual([[34]]);
    expect(reading.shown[0].facts.dismissed.map((p) => p.claims?.map((c) => c.issue))).toEqual([[33]]);
    expect(read(overview(claims(33)), "foreign_claim:p1__33").shown[0].facts.problems).toEqual([]);
  });

  it("counts a project as running once all it asked is dismissed, unless it does not run", () => {
    const standing = (one: FactoryStatus, dismissed: string) => read(overview(one), dismissed).shown[0].standing;
    expect(standing(status({ credential: LOGIN }), "credential_login:p1")).toBe("running");
    expect(standing(status({ idle: "Vims has not answered" }), "factory_idle:p1")).toBe("dismissed");
    expect(standing(status({ holds: false, not_holding: { kind: "no_token", login: "bot" } }), "factory_idle:p1")).toBe("dismissed");
  });

  it("lists a project that is off with the others that are off once its leftovers are dismissed", () => {
    const off = overview(status({ owner_ignored: true }));
    off.projects[0].factory = { ...ON, on: false };
    expect(read(off).shown[0].standing).toBe("attention");
    expect(read(off, "owner_ignored:p1").shown[0].standing).toBe("off");
  });
});

describe("GITHUB_SPENT", () => {
  it("is the text the daemon writes into an idle reason while GitHub's limit is spent", () => {
    const daemon = readFileSync(join(import.meta.dirname, "../../crates/foundryd/src/factory/status.rs"), "utf8");
    expect(/pub const SPENT_UNTIL: &str = "([^"]*)";/.exec(daemon)?.[1]).toBe(GITHUB_SPENT);
  });
});
