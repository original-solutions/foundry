import { describe, expect, it } from "vitest";
import type { FactoryOverview, FactoryStatus, ProjectFactory } from "./api";
import { readFactory, todoCount } from "./factoryReadout";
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
});
