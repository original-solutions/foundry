import { readFileSync } from "node:fs";
import path from "node:path";
import type { Locator } from "@playwright/test";
import { FLEET_LIMITS_SINCE } from "../src/generated/limits";
import { compareSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & { settings: Record<string, unknown>; accounts: object[] };
const overview = fleet.api["GET /api/factory"] as { settings: object };

const numbered = (at: number, kind: string) => `${String(at).padStart(8, "0")}-0000-4000-8000-${kind.padStart(12, "0")}`;
const GB = 1e9;

type Status = "ready" | "signed_out";
interface Drawn {
  name: string;
  sessions: number;
  load: number;
  own?: number;
  claude: { plan: string; status: Status };
  codex: { email: string; status: Status }[];
  antigravity?: boolean;
}
const team: Drawn["claude"] = { plan: "team", status: "ready" };
const signedIn: Drawn["codex"] = [{ email: "Work", status: "ready" }];
const signedOut: Drawn["codex"] = [
  { email: "Work", status: "signed_out" },
  { email: "Personal", status: "signed_out" },
];
const machines = (
  [
    { name: "trilogy-mac", sessions: 2, load: 2.52, claude: team, codex: signedIn, antigravity: true },
    { name: "personal-mac", sessions: 0, load: 0.4, own: 0, claude: team, codex: signedIn, antigravity: true },
    { name: "foundry-w1", sessions: 3, load: 0.93, own: 3, claude: team, codex: signedIn, antigravity: true },
    { name: "foundry-w2", sessions: 2, load: 0.9, own: 3, claude: team, codex: signedIn },
    { name: "foundry-w3", sessions: 3, load: 0.37, own: 3, claude: team, codex: signedOut },
    { name: "foundry-w4", sessions: 3, load: 0.93, own: 3, claude: team, codex: signedOut },
    { name: "foundry-w5", sessions: 2, load: 0.35, claude: team, codex: signedOut },
  ] satisfies Drawn[] as Drawn[]
).map((one, at) => ({ ...one, id: numbered(at + 1, "a") }));
const here = machines[0]!.id;
const w4 = machines[5]!.id;

const teal = { id: numbered(7, "b"), name: "ops-portal", repo: "https://github.com/example/ops-portal" };
const pink = { id: numbered(6, "b"), name: "trade-suite", repo: "https://github.com/example/trade-suite" };
const run = (project: typeof teal, issue: number, title: string, minutes_used: number, limits_minutes: number) => ({
  run: `${project.name.replace("-", "__")}__${issue}__1`,
  title,
  step: "build",
  machine: w4,
  gate_retries_used: 0,
  minutes_used,
  limits_minutes,
  workspaces: [],
  sessions: [],
  holds_slot: true,
  holds_gate: false,
  relaunching: false,
});
const project = ({ id, name }: typeof teal, runs: object[], held_up: object[]) => ({
  id,
  name,
  factory: { on: true, logins: ["alex"], login: "alex", paused: false, priority: "normal" },
  writer: here,
  status: { project: id, pass: 3, holds: true, generation: 7, not_holding: null, idle: null, owner_ignored: false, ready: [], feedback_waiting: [], runs, held_up, gate_infra: [], finished: [], foreign: [], credential: { kind: "app" } },
});

const everywhere = <T>(value: (one: (typeof machines)[number]) => T) => Object.fromEntries(machines.map((one) => [one.id, value(one)]));
const account = (owner: string, provider: string, at: number, email: string, status: Status, plan?: string) => ({
  ...snapshot.accounts[0],
  id: numbered(at, "d"),
  owner,
  provider,
  identity: `${provider}/${email}`,
  email,
  status,
  ...(plan ? { plan: { subscription: plan } } : { plan: undefined }),
});

const projects = [
  project(teal, [run(teal, 1606, "Assistant answers from in-app help pages", 33, 120)], []),
  project(
    pink,
    [run(pink, 2407, "Compliance case starts with the supplier", 28, 122)],
    [{ run: "trade__suite__2405__1", kind: "stuck", title: "People without reference_prices.manage see prices read-only", reason: "The gate failed.", workspaces: [], pr_url: null, sessions: [], retryable: true, approved_at: null, machine: w4 }],
  ),
];

const drawn = {
  now: fleet.now,
  api: {
    ...fleet.api,
    "GET /api/machine": { id: here },
    "GET /api/factory": {
      ...overview,
      projects,
    },
  },
  snapshot: {
    ...snapshot,
    records: machines.map((one, at) => ({
      kind: "machine_sample",
      owner: one.id,
      version: at + 1,
      deleted: false,
      body: { load_per_core: one.load, free_memory: 32 * GB, free_disk: 387.8 * GB, sessions: one.sessions, update_refused: null, version: "2027.1.1", update_ready: null },
    })),
    settings: {
      ...snapshot.settings,
      machines: machines.map(({ id, name }, at) => ({ id, name, address: `100.64.0.${at + 20}`, key: id.replace(/-/g, "").repeat(2) })),
      priority: machines.map((one) => one.id),
      projects: [pink, teal],
      fleet_limits: { max_sessions: 2, max_load_per_core: 2, min_free_disk: 50 * GB },
      limits: Object.fromEntries(machines.filter((one) => one.own !== undefined).map((one) => [one.id, { max_sessions: one.own, max_load_per_core: 1.7976931348623157e308, min_free_disk: 0 }])),
      accounts: { providers: { codex: { order: ["codex/Work", "codex/Personal"] } } },
      host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8, relay: true } },
    },
    online: machines.map((one) => one.id),
    protocol: FLEET_LIMITS_SINCE,
    status: everywhere(() => "online"),
    capabilities: everywhere(() => ({ machine_settings: true, hosts: true, start_choices: true })),
    protocols: everywhere(() => FLEET_LIMITS_SINCE),
    held: everywhere((one) => ({
      logins: ["tomkaczocha"],
      skill: true,
      default: "tomkaczocha",
      gateway: { key: true, management: true },
      vims: false,
      agents: [{ provider: "codex" }, ...(one.antigravity ? [{ provider: "antigravity", signed_in: true }] : [])],
    })),
    accounts: machines.flatMap((one, at) => [
      account(one.id, "claude", at * 10 + 1, "alex@acme.dev", one.claude.status, one.claude.plan),
      ...one.codex.map((codex, nth) => account(one.id, "codex", at * 10 + 2 + nth, codex.email, codex.status)),
    ]),
  },
} as unknown as { now: number; api: Api; snapshot: Snapshot };

const test = settingsTest({ frames: ["machines", "machine"], ...drawn, events: projects.map(({ status }) => ({ type: "factory_status", protocol: FLEET_LIMITS_SINCE, status })) });

const grokBars = (pane: Locator) => machines.map((one) => pane.getByRole("listitem", { name: one.name, exact: true }).locator('[data-provider="grok"]:visible'));
const signedCounts = (pane: Locator) => machines.map((one) => pane.getByRole("listitem", { name: one.name, exact: true }).locator("[data-signed-in]:visible"));

for (const theme of themes) {
  test(`${theme}: the Machines page matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "machines",
      open: "/settings/machines",
      hover: (pane) => pane.getByRole("listitem", { name: "foundry-w4", exact: true }),
      reference: {
        remove: ["Fleet maintenance  →"],
        blank: machines.map((one) => `${one.name}/${1 + one.codex.filter((codex) => codex.status === "ready").length + (one.antigravity ? 1 : 0)} / 3`),
      },
      app: (pane) => ({
        remove: [...grokBars(pane), pane.getByRole("region", { name: "Credentials" })],
        blank: signedCounts(pane),
      }),
    });
  });

  test(`${theme}: a machine's page matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "machine",
      open: `/settings/machines/${w4}`,
      reference: {
        remove: ["Local credentials  →"],
        blank: ["Session #2405/Progress", "Remove from the fleet. Its s"],
      },
      app: (pane) => ({
        remove: [
          pane.getByRole("group", { name: "New work" }),
          pane.getByRole("button", { name: "Rename foundry-w4" }),
          pane.getByRole("list", { name: "What these controls do" }),
          pane.getByRole("listitem", { name: "Grok", exact: true }),
          pane.getByTestId("kept-notify-webhook"),
          pane.getByTestId("kept-model-gateway"),
          pane.getByTestId("kept-session-keys"),
        ],
        blank: [pane.getByTestId("held-run-time"), pane.getByText("Sessions already running here carry on, outside the fleet.")],
      }),
    });
  });
}
