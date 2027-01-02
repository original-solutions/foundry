import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator } from "@playwright/test";
import { compareSettings, openSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };

const waiting = (issue: number, title: string, after: number[] = []) => ({ issue, title, reason: "ready", run: null, blocked_by: after.map((number) => ({ number })), blockers_read: true });

const factory = {
  project: (fleet.snapshot as unknown as { settings: { projects: { id: string }[] } }).settings.projects[0]!.id,
  pass: 1,
  holds: true,
  generation: 1,
  not_holding: null,
  idle: null,
  owner_ignored: false,
  ready: [waiting(2411, "API reference access rules"), waiting(2424, "Publish the API reference", [2411]), waiting(2427, "Test guest access", [2411])],
  feedback_waiting: [],
  runs: [],
  held_up: [],
  gate_infra: [],
  finished: [],
  foreign: [],
  credential: null,
};

const test = settingsTest({
  frames: ["labs", "labs-on"],
  now: fleet.now,
  api: fleet.api,
  snapshot: fleet.snapshot,
  events: [{ type: "factory_status", protocol: (fleet.snapshot as unknown as { protocol: number }).protocol, status: factory }],
});

const second = "Click away to close";

const toggle = (pane: Locator) => pane.getByRole("switch", { name: "What this unlocks" });

async function turnOn(pane: Locator) {
  await toggle(pane).click();
  await expect(toggle(pane)).toBeChecked();
  await toggle(pane).blur();
  await pane.page().mouse.move(0, 0);
}

const box = async (part: Locator) => (await part.boundingBox())!;

async function expectDrawn(pane: Locator, name: string, part: Locator, drawn: { x: number; width: number; height?: number }) {
  const { x, width, height } = await box(part);
  const edge = (await box(pane)).x;
  const close = (is: number, drawn: number, what: string) => expect(Math.abs(is - drawn), `${name}: ${what} is ${is}, drawn ${drawn}`).toBeLessThanOrEqual(1);
  close(x - edge, drawn.x, "left");
  close(width, drawn.width, "width");
  if (drawn.height !== undefined) close(height, drawn.height, "height");
}

const oneExperiment = (count: string) => ({
  reference: { blank: [count, "Try new features in this browser. Every "] },
  app: (pane: Locator) => ({
    remove: [pane.getByRole("region", { name: second }), pane.getByRole("region", { name: "On every machine" })],
    blank: [pane.getByText(/^\d of 2 enabled$/), pane.getByText(/^Try new features before they change Foundry for everyone\./)],
  }),
});

for (const theme of themes) {
  test(`${theme}: Settings → Labs matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, { theme, frame: "labs", open: "/settings/labs", ...oneExperiment("0 of 1 enabled") });
  });

  test(`${theme}: Settings → Labs with the experiment on matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "labs-on",
      ...oneExperiment("1 of 1 enabled"),
      open: async (page, guard, theme) => {
        const pane = await openSettings(page, guard, theme, "/settings/labs");
        await turnOn(pane);
        return pane;
      },
    });
  });

  test(`${theme}: on a phone the page has the drawn order and sizes and does not scroll sideways`, async ({ page, guard }, info) => {
    await page.setViewportSize({ width: 390, height: 1050 });
    const pane = await openSettings(page, guard, theme, "/settings/labs");
    const card = pane.getByRole("region", { name: "What this unlocks" });
    const drawing = card.locator("[data-drawing]");
    const sample = (issue: string) => drawing.locator(`[data-sample="${issue}"]`);
    const open = card.getByRole("link", { name: "Open the board" });
    const parts = {
      heading: pane.getByRole("heading", { name: "Labs", exact: true }),
      intro: pane.getByText(/^Try new features before they change Foundry for everyone\./),
      place: card.getByText("UP NEXT", { exact: true }),
      toggle: toggle(pane),
      title: card.getByRole("heading", { name: "What this unlocks" }),
      help: card.getByText(/^See which waiting issues can start/),
      preview: card.getByText("PREVIEW", { exact: true }),
      blocker: sample("#2411"),
      when: drawing.getByText("When #2411 finishes"),
      first: sample("#2424"),
      second: sample("#2427"),
      state: card.getByText("Off by default"),
      hint: card.getByText(/^Turn on to see/),
      open,
      next: pane.getByRole("region", { name: second }),
      note: pane.getByText(/^Your choice applies only to this browser\./),
    };
    const tops: number[] = [];
    for (const part of Object.values(parts)) tops.push((await box(part)).y);
    expect(tops).toEqual([...tops].sort((a, b) => a - b));

    await expectDrawn(pane, "card", card, { x: 16, width: 358 });
    await expectDrawn(pane, "switch", parts.toggle, { x: 310, width: 48, height: 28 });
    await expectDrawn(pane, "preview", card.getByTestId("labs-preview"), { x: 32, width: 326, height: 428 });
    await expectDrawn(pane, "#2411", parts.blocker, { x: 46, width: 298, height: 78 });
    await expectDrawn(pane, "#2424", parts.first, { x: 96, width: 247, height: 78 });
    await expectDrawn(pane, "#2427", parts.second, { x: 96, width: 247, height: 78 });
    await expectDrawn(pane, "Open the board", open, { x: 32, width: 326, height: 44 });

    const looks: [Locator, string, string][] = [
      [parts.heading, "26px", "700"],
      [parts.intro, "14px", "400"],
      [parts.place, "12px", "700"],
      [parts.title, "19px", "400"],
      [parts.help, "14px", "400"],
      [parts.preview, "12px", "600"],
      [parts.when, "13px", "400"],
      [parts.state, "15px", "400"],
      [parts.hint, "13px", "400"],
      [parts.open, "14px", "600"],
    ];
    for (const [part, size, weight] of looks) {
      await expect(part).toHaveCSS("font-size", size);
      await expect(part).toHaveCSS("font-weight", weight);
    }
    expect(await pane.evaluate((one) => one.scrollWidth - one.clientWidth)).toBe(0);
    await page.screenshot({ path: info.outputPath(`labs-390-${theme}.png`) });
  });
}

test("the sample's words stay inside their boxes and the page does not scroll sideways at any width", async ({ page, guard }) => {
  const pane = await openSettings(page, guard, "light", "/settings/labs");
  for (const width of [320, 720, 860, 1024, 1200, 1920]) {
    await page.setViewportSize({ width, height: 1024 });
    await expect(toggle(pane)).toBeVisible();
    for (const issue of ["#2411", "#2424", "#2427"]) {
      const at = `${issue} at ${width} wide`;
      const spill = await pane.locator(`[data-sample="${issue}"]`).evaluate((one) => {
        const words = document.createRange();
        words.selectNodeContents(one);
        const inner = words.getBoundingClientRect();
        const outer = one.getBoundingClientRect();
        return { sideways: Math.max(outer.left - inner.left, inner.right - outer.right), down: inner.bottom - outer.bottom, width: outer.width };
      });
      expect(spill.sideways, at).toBeLessThanOrEqual(0);
      expect(spill.down, at).toBeLessThanOrEqual(0);
      expect(spill.width, at).toBeGreaterThan(170);
    }
    expect(await pane.evaluate((one) => one.scrollWidth - one.clientWidth), `at ${width} wide`).toBe(0);
  }
});
