import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator, type Page } from "@playwright/test";
import { compareSettings, leaveOut, openReference, openSettings, settingsTest, themes, type Theme } from "./settings-visual";
import type { Api, Guard, Snapshot } from "./visual";

interface Named {
  id: string;
  name: string;
}

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & { settings: Record<string, unknown> & { machines: Named[]; projects: Named[] } };
const machines = snapshot.settings.machines;
const me = machines[0]!.id;
const web = snapshot.settings.projects[0]!;

const run = (issue: number, over: object = {}) => ({
  run: `example__acme-web__${issue}__1`,
  title: `Task ${issue}`,
  step: "building",
  machine: machines[(issue - 1) % machines.length]!.id,
  gate_retries_used: 0,
  minutes_used: 52,
  workspaces: [],
  sessions: [],
  holds_slot: true,
  holds_gate: false,
  relaunching: false,
  ...over,
});
const runs = [
  ...Array.from({ length: 12 }, (_, at) => run(at + 1)),
  ...Array.from({ length: 3 }, (_, at) => run(at + 13, { step: "gate", holds_gate: true })),
  run(16, { stop_requested: true, minutes_used: 140 }),
];
const ready = Array.from({ length: 46 }, (_, at) => ({ issue: at + 100, title: `Task ${at + 100}`, reason: "ready", run: null, ...(at >= 12 && { blocked_by: [{ repo: "example/acme-web", number: 1 }] }) }));

const factoryAnswer = (paused: boolean) => ({
  settings: { paused, model: "opus", effort: "high", max_runs: 20, max_gates: 5, pool: "defer_bulk", poll_seconds: 30, feedback_seconds: 600 },
  projects: [
    {
      id: web.id,
      name: web.name,
      factory: { on: true, logins: ["alex"], login: "alex", paused: false, priority: "normal" },
      writer: me,
      status: { project: web.id, pass: 3, holds: true, generation: 7, not_holding: null, idle: null, owner_ignored: false, ready, feedback_waiting: [], runs, held_up: [], gate_infra: [], finished: [], foreign: [], credential: { kind: "app" } },
    },
  ],
});

const drawn = (paused: boolean) =>
  ({
    now: fleet.now,
    api: { ...fleet.api, "GET /api/factory": factoryAnswer(paused) },
    snapshot: {
      ...snapshot,
      settings: {
        ...snapshot.settings,
        limits: Object.fromEntries(machines.map((one) => [one.id, { max_sessions: 16 / machines.length, max_load_per_core: 2, min_free_disk: 10 }])),
      },
      online: machines.map((one) => one.id),
      status: Object.fromEntries(machines.map((one) => [one.id, "online"])),
    },
  }) as unknown as { now: number; api: Api; snapshot: Snapshot };

const on = settingsTest({ frames: ["factory"], ...drawn(false) });
const off = settingsTest({ frames: ["factory-off"], ...drawn(true) });

const reference = {
  remove: ["Build agent  →", "Related settings/Review Gate", "Related settings/arrow-up-right#3 of 3"],
  blank: ["Segmented"],
};

const ADDED = ", or none is enabled";
const openFactory = async (page: Page, guard: Guard, theme: Theme) => {
  const pane = await openSettings(page, guard, theme, "/settings/factory");
  await pane.getByText(ADDED).evaluate((help, added) => {
    const words = help.firstChild as Text;
    const range = document.createRange();
    range.setStart(words, words.data.indexOf(added));
    range.setEnd(words, words.data.indexOf(added) + added.length);
    range.surroundContents(document.createElement("span"));
  }, ADDED);
  return pane;
};

const app = (pane: Locator) => ({
  remove: [pane.getByRole("region", { name: "Build agent" }), pane.getByRole("region", { name: "Status" }), pane.getByText("The exception is a new model or effort"), pane.getByText(ADDED, { exact: true })],
  blank: [pane.getByRole("radiogroup", { name: "Effort" })],
});

for (const theme of themes) {
  on(`${theme}: Settings → Factory matches the drawn one`, async ({ page, guard }) => {
    await compareSettings(page, guard, { theme, frame: "factory", open: openFactory, reference, app });
  });

  off(`${theme}: Settings → Factory with claiming off matches the drawn one`, async ({ page, guard }) => {
    await compareSettings(page, guard, { theme, frame: "factory-off", open: openFactory, reference, app });
  });

  on(`${theme}: the five effort levels keep the drawn control's height and type`, async ({ page, guard }) => {
    const look = (control: Locator) =>
      control.evaluate((element) => {
        const chosen = [...element.querySelectorAll<HTMLElement>("*")].find((node) => node.childElementCount === 0 && node.textContent?.trim() === "high")!;
        const { fontSize, fontWeight, fontFamily, color } = getComputedStyle(chosen);
        return { height: Math.round(element.getBoundingClientRect().height), fontSize, fontWeight, fontFamily: fontFamily.split(",")[0]!.replace(/["']/g, "").replace(/ Variable$/, ""), color };
      });
    await openReference(page, guard, theme, "factory");
    const expected = await look(page.locator('[data-pencil-name="Segmented"]'));
    const pane = await openSettings(page, guard, theme, "/settings/factory");
    const effort = pane.getByRole("radiogroup", { name: "Effort" });
    await expect(effort.getByRole("radio")).toHaveText(["low", "medium", "high", "xhigh", "max"]);
    expect(await look(effort)).toEqual(expected);
  });
}

on("the harness refuses a numbered layer when the frame holds another count", async ({ page, guard }) => {
  await openReference(page, guard, "light", "factory");
  expect(await leaveOut(page, { remove: ["Related settings/arrow-up-right#1 of 2", "Related settings/arrow-up-right"] })).toEqual(["Related settings/arrow-up-right#1 of 2: 3", "Related settings/arrow-up-right: 3"]);
  expect(await leaveOut(page, { blank: ["Related settings/arrow-up-right#3 of 3"] })).toEqual([]);
  await expect(page.locator('[data-pencil-name="arrow-up-right"]').nth(2)).toBeHidden();
  await expect(page.locator('[data-pencil-name="arrow-up-right"]').nth(1)).toBeVisible();
});
