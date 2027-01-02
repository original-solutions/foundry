import { readFileSync } from "node:fs";
import path from "node:path";
import { runsUnasked } from "../src/scheduleApi";
import { compareSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

const BRISBANE = "Australia/Brisbane";
const HOUR = 60 * 60 * 1000;
const midnight = Date.parse("2026-12-10T00:00:00+10:00");
const now = Date.parse("2026-12-10T14:20:00+10:00");

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & { settings: Record<string, unknown> };

const id = (at: number, kind: string) => `${String(at + 1).padStart(8, "0")}-0000-4000-8000-${kind.padStart(12, "0")}`;
const projects = ["TC Supplier Portal v2", "os-people-hub", "acme-web", "acme-api", "foundry"].map((name, at) => ({ id: id(at, "b"), name, repo: `https://github.com/example/acme-${at + 1}` }));

const schedules = [
  { project: projects[1]!, hour: 8 },
  { project: projects[4]!, hour: 9 },
  { project: projects[0]!, hour: 12 },
].map(({ project, hour }, at) => ({
  id: id(at, "c"),
  project: project.id,
  base: "main",
  name: `refactor-${at + 1}`,
  model: "opus",
  prompt: "/refactor-until-happy, then open a PR",
  when: { every: "day", hour, minute: 0 },
  zone: BRISBANE,
  paused: false,
  armed: midnight - 48 * HOUR,
  fired: midnight + hour * HOUR,
}));

const drawn = {
  now,
  api: { ...fleet.api, "GET /api/schedules": { schedules: schedules.map((one) => ({ ...one, next: midnight + (24 + one.when.hour) * HOUR })) } },
  snapshot: { ...snapshot, settings: { ...snapshot.settings, projects, schedules: Object.fromEntries(schedules.map((one) => [one.id, one])) } },
} as unknown as { now: number; api: Api; snapshot: Snapshot };

const test = settingsTest({ frames: ["schedules"], ...drawn });

for (const theme of themes) {
  test(`${theme}: Settings → Schedules matches the drawn page`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "schedules",
      open: "/settings/schedules",
      reference: { remove: ["Run history  →"] },
      app: (pane) => ({
        remove: [...schedules.map((_, at) => pane.locator("[data-details]").nth(at)), pane.getByText(runsUnasked, { exact: true })],
      }),
    });
  });
}
