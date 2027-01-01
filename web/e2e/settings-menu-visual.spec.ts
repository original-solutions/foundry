import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator } from "@playwright/test";
import { ANTIGRAVITY_SINCE } from "../src/generated/limits";
import { compareSettings, openSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

const BRISBANE = "Australia/Brisbane";
const DAY = 24 * 60 * 60 * 1000;

interface Named {
  id: string;
  name: string;
}

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & {
  settings: Record<string, unknown> & { machines: Named[]; projects: Named[]; accounts: { providers: Record<string, unknown> } };
  held: Record<string, object>;
  accounts: { id: string; owner: string; provider: string; identity: string; email: string; status: string }[];
};
const overview = fleet.api["GET /api/factory"] as { settings: object; projects: (Named & { status: object | null })[] };
const me = snapshot.settings.machines[0]!.id;

const numbered = (count: number, kind: string) => Array.from({ length: count }, (_, at) => `${String(at + 1).padStart(8, "0")}-0000-4000-8000-${kind.padStart(12, "0")}`);

const machines = [
  ...snapshot.settings.machines,
  ...numbered(7 - snapshot.settings.machines.length, "a").map((id, at) => ({ id, name: `foundry-w${at + 6}`, address: `100.64.0.${at + 30}`, key: id.replace(/-/g, "").repeat(2) })),
];
const projects = [...snapshot.settings.projects, ...numbered(8 - snapshot.settings.projects.length, "b").map((id, at) => ({ id, name: `acme-${at + 2}`, repo: `https://github.com/example/acme-${at + 2}` }))];
const schedules = numbered(3, "c").map((id, at) => ({
  id,
  project: projects[0]!.id,
  base: "main",
  name: `sweep-${at + 1}`,
  model: "opus",
  prompt: "Sweep the docs",
  when: { every: "day", hour: 8 + at, minute: 0 },
  zone: BRISBANE,
  paused: false,
  armed: fleet.now,
  fired: null,
}));
const tomorrow = (hour: number) => {
  const midnight = Math.floor((fleet.now + 10 * 60 * 60 * 1000) / DAY) * DAY - 10 * 60 * 60 * 1000;
  return midnight + DAY + hour * 60 * 60 * 1000;
};
const skills = ["babysit-prs", "council", "factory-build", "factory-issue", "release-safe", "review-gate", "test-tests"];
const lessons = numbered(3, "d").map((id, at) => ({ id, skill: skills[at]!, text: "Run the suite once for green first.", session: id, project: null, at: fleet.now, exported: false }));

const project = ({ id, name }: Named, stopped: boolean) => ({
  id,
  name,
  factory: { on: true, logins: ["alex"], login: "alex", paused: false, priority: "normal" },
  writer: me,
  status: { project: id, pass: 3, holds: true, generation: 7, not_holding: null, idle: stopped ? "no machine has room" : null, owner_ignored: false, ready: [], feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: { kind: "app" } },
});

const drawn = {
  now: fleet.now,
  api: {
    ...fleet.api,
    "GET /api/factory": { ...overview, projects: projects.map((one, at) => project(one, at < 2)) },
    "GET /api/schedules": { schedules: schedules.map((one) => ({ ...one, next: tomorrow(one.when.hour) })) },
  },
  snapshot: {
    ...snapshot,
    settings: {
      ...snapshot.settings,
      machines,
      projects,
      schedules: Object.fromEntries(schedules.map((one) => [one.id, one])),
      lessons: Object.fromEntries(lessons.map((one) => [one.id, one])),
      host: { vims: { kind: "vims", login: "acme", vcpu_limit: 8 } },
      council: { members: [{}, { model: "opus" }, { model: "sonnet" }] },
    },
    online: machines.map((one) => one.id),
    protocol: Math.max(ANTIGRAVITY_SINCE, snapshot.protocol as number),
    status: Object.fromEntries(machines.map((one) => [one.id, "online"])),
    protocols: Object.fromEntries(machines.map((one) => [one.id, Math.max(ANTIGRAVITY_SINCE, snapshot.protocol as number)])),
    held: {
      ...snapshot.held,
      [me]: { ...snapshot.held[me], hub: skills.map((name) => ({ name, description: "A skill" })), agents: [{ provider: "antigravity", signed_in: true }] },
    },
    accounts: [
      ...snapshot.accounts.map((one) => ({ ...one, status: one.status === "at_limit" ? "ready" : one.status })),
      { ...snapshot.accounts[0]!, id: numbered(1, "e")[0]!, provider: "codex", identity: "codex/alex@acme.dev" },
    ],
  },
} as unknown as { now: number; api: Api; snapshot: Snapshot };

const test = settingsTest({ frames: ["factory"], ...drawn });

const caption = (menu: Locator, entry: string) => menu.locator("a", { has: menu.page().getByText(entry, { exact: true }) }).locator(":scope > span").last();

for (const theme of themes) {
  test(`${theme}: the Settings menu matches the drawn one`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "factory",
      name: "menu",
      layer: "Settings Nav",
      open: async (page, guard, theme) => {
        await openSettings(page, guard, theme, "/settings/factory");
        const menu = page.getByRole("navigation", { name: "Settings" });
        await expect(menu.getByRole("link", { name: /^Schedules/ })).toContainText("next 08:00 tomorrow");
        await expect(menu.getByRole("link", { name: /^Projects/ })).toContainText("2 stopped");
        await expect(menu.getByRole("link", { name: /^Review Gate/ })).toContainText("10 of 11 personas");
        return menu;
      },
      reference: {
        remove: ["Council gate link", "Workflow integrations navigation"],
        blank: ["Director Nav Item/Nav Sub", "Review Gate navigation/PR approval"],
      },
      app: (menu) => ({ remove: [menu.getByText("2 to do", { exact: true })], blank: [caption(menu, "Director"), caption(menu, "Review Gate")] }),
    });
  });
}
