import { readFileSync } from "node:fs";
import path from "node:path";
import type { Api, Snapshot } from "./visual";

interface Named {
  id: string;
  name: string;
}

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & { settings: Record<string, unknown> & { projects: Named[] }; held: Record<string, object>; protocol: number };
const project = snapshot.settings.projects[0]!;
const NO_TOKEN = "foundry-w4";

const machines = ["trilogy-mac", "personal-mac", "foundry-w1", "foundry-w2", "foundry-w3", NO_TOKEN, "foundry-w5"].map((name, at) => {
  const id = `${String(at + 1).padStart(8, "0")}-0000-4000-8000-00000000000a`;
  return { id, name, address: `100.64.0.${at + 30}`, key: id.replace(/-/g, "").repeat(2) };
});

const run = (issue: number, vcpu: number) => ({
  run: `example__acme-web__${issue}__1`,
  parts: { owner: "example", repo: "acme-web", issue, attempt: 1 },
  title: `Issue ${issue}`,
  step: "building",
  machine: machines[0]!.id,
  gate_retries_used: 0,
  minutes_used: 0,
  workspaces: [],
  sessions: [],
  holds_slot: false,
  holds_gate: false,
  relaunching: false,
  host: { kind: "vims", workspace: `acme-web-${issue}`, unreachable: false, workspaces: [{ name: `acme-web-${issue}`, role: "build", vcpu, power: "running" }] },
});

const each = <T>(value: T) => Object.fromEntries(machines.map(({ id }) => [id, value]));

export const vimsPage = (runs: [issue: number, vcpu: number][], limit = 8) => ({
  now: fleet.now,
  api: fleet.api,
  snapshot: {
    ...snapshot,
    settings: {
      ...snapshot.settings,
      machines,
      priority: machines.map(({ id }) => id),
      host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: limit } },
      project_host: { [project.id]: { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "t", gate_template: "g" } },
    },
    online: machines.map(({ id }) => id),
    status: each("online"),
    protocols: each(snapshot.protocol),
    held: Object.fromEntries(machines.map(({ id, name }) => [id, { logins: [], skill: true, default: null, gateway: null, vims: name !== NO_TOKEN }])),
    accounts: [],
  } as unknown as Snapshot,
  events: [
    {
      type: "factory_status",
      protocol: snapshot.protocol,
      status: { project: project.id, pass: 3, holds: true, generation: 7, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs: runs.map(([issue, vcpu]) => run(issue, vcpu)), held_up: [], gate_infra: [], finished: [], foreign: [], credential: null },
    },
  ],
});
