import { readFileSync } from "node:fs";
import path from "node:path";
import { BUILDER_SINCE } from "../src/generated/limits";
import type { Api, Snapshot } from "./visual";

interface Named {
  id: string;
  name: string;
}

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const base = fleet.snapshot as Snapshot & { settings: Record<string, unknown> & { machines: Named[] }; held: Record<string, object> };
const overview = fleet.api["GET /api/factory"] as { settings: object };
const protocol = Math.max(BUILDER_SINCE, (base as unknown as { protocol: number }).protocol);
const me = base.settings.machines[0]!.id;
const LOGIN = "tomkaczocha";

const running = (id: string, at: number, gate: boolean) => ({
  run: `${id.slice(0, 8)}__${at}__1__1`,
  title: `Issue ${at}`,
  step: "building",
  machine: me,
  gate_retries_used: 0,
  minutes_used: 12,
  holds_slot: !gate,
  holds_gate: gate,
  workspaces: [],
  sessions: [],
  relaunching: false,
  gating: gate,
});
const queued = (issue: number, blockedBy?: number) => ({ issue, title: `Issue ${issue}`, reason: "ready", run: null, blocked_by: blockedBy ? [{ number: blockedBy }] : [], blockers_read: true });

const DRAWN = [
  { name: "TC Supplier Portal v2", at: 3, building: 8, gating: 2 },
  { name: "os-people-hub", at: 5, building: 3, ready: [41, 42, 43, 44].map((issue) => queued(issue)) },
  { name: "mypick", at: 2, building: 1, ready: [51, 52].map((issue) => queued(issue)), priority: "high" },
  { name: "laravel-capabilities", at: 2, building: 1, priority: "high" },
  { name: "replymate", at: 7, ready: [queued(97, 73)] },
  { name: "tc-llm-bridge", at: 3 },
  { name: "foundry", at: 3, idle: "can't read the GitHub repo" },
  { name: "mesoprep", at: 3, idle: "the repo has no .dw/config.yml", config_missing: true },
].map(({ at, ...one }, index) => ({ ...one, id: `${String(index + 1).padStart(8, "0")}-0000-4000-8000-${String(at).padStart(12, "0")}` }));

const entry = (one: (typeof DRAWN)[number] & { building?: number; gating?: number; ready?: object[]; idle?: string; config_missing?: boolean; priority?: string }) => ({
  id: one.id,
  name: one.name,
  factory: { on: true, logins: [LOGIN], login: LOGIN, paused: false, priority: one.priority ?? "normal", follows: { login: true, on: true, priority: one.priority === undefined } },
  writer: me,
  status: {
    project: one.id,
    pass: 3,
    holds: true,
    generation: 7,
    not_holding: null,
    idle: one.idle ?? null,
    config_missing: one.config_missing ?? false,
    owner_ignored: false,
    ready: one.ready ?? [],
    feedback_waiting: [],
    runs: [...Array.from({ length: one.building ?? 0 }, (_, at) => running(one.id, at + 1, false)), ...Array.from({ length: one.gating ?? 0 }, (_, at) => running(one.id, at + 101, true))],
    held_up: [],
    gate_infra: [],
    finished: [],
    foreign: [],
    credential: { kind: "app", slug: "foundry-app" },
  },
});

const entries = DRAWN.map(entry);

export const PROJECTS = DRAWN.map(({ id, name }) => ({ id, name }));

export const projectId = (name: string) => PROJECTS.find((one) => one.name === name)!.id;

const machineSettings = { ...overview.settings, project_defaults: { login: LOGIN, on: true, priority: "normal" } };

export const drawnProjects = {
  now: fleet.now,
  api: { ...fleet.api, ...Object.fromEntries(PROJECTS.flatMap(({ id }) => [[`GET /api/projects/${id}/merge-queue`, { open: true, waits_for: [], refused: "" }], [`GET /api/projects/${id}/factory-config`, { text: "", head: "0123456", branch: "main" }]])), "GET /api/factory": { ...overview, settings: machineSettings, projects: entries } },
  snapshot: {
    ...base,
    protocol,
    settings: {
      ...base.settings,
      projects: entries.map(({ id, name }) => ({ id, name, repo: `https://github.com/tomkaczocha/${name.toLowerCase().replaceAll(" ", "-")}` })),
      project_factory: Object.fromEntries(entries.map(({ id, factory }) => [id, factory])),
      factory: machineSettings,
    },
    held: Object.fromEntries(Object.entries(base.held).map(([id, held]) => [id, { ...held, logins: [LOGIN], default: LOGIN }])),
  },
  events: entries.map(({ status }) => ({ type: "factory_status", protocol, status })),
} as unknown as { now: number; api: Api; snapshot: Snapshot; events: object[] };

const LONG = "a-very-long-project-name-that-no-cell-of-the-table-could-ever-hold-on-one-line";
const LONG_LOGIN = "a-login-of-thirty-nine-characters-in-all";
const LONG_MODEL = "a-model-whose-full-name-no-chip-could-hold-20270101[1m]";
const WORDS = "the login cannot read the repo's issues, its pull requests or its checks, and nothing starts until it can";

export const longProjects = {
  ...drawnProjects,
  snapshot: {
    ...drawnProjects.snapshot,
    settings: {
      ...(drawnProjects.snapshot as unknown as { settings: object }).settings,
      projects: entries.map(({ id, name }) => ({ id, name: `${name} ${LONG}`, repo: `https://github.com/tomkaczocha/${name.toLowerCase().replaceAll(" ", "-")}` })),
      project_factory: Object.fromEntries(entries.map(({ id, factory }) => [id, { ...factory, model: LONG_MODEL, login: LONG_LOGIN, logins: [LONG_LOGIN], council_gate: "advises", follows: { ...factory.follows, login: false } }])),
    },
  },
  events: entries.map(({ status }) => ({ type: "factory_status", protocol, status: { ...status, idle: WORDS, config_missing: status.config_missing } })),
} as unknown as typeof drawnProjects;

export const ownProjects = {
  ...drawnProjects,
  snapshot: {
    ...drawnProjects.snapshot,
    settings: {
      ...(drawnProjects.snapshot as unknown as { settings: object }).settings,
      project_factory: Object.fromEntries(entries.map(({ id, factory }) => [id, { ...factory, council_gate: "advises", follows: { ...factory.follows, login: false } }])),
    },
  },
} as unknown as typeof drawnProjects;
