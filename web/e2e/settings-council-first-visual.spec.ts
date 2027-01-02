/// <reference lib="dom" />
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Page } from "@playwright/test";
import { COUNCIL_FIRST_SINCE } from "../src/generated/limits";
import type { ProjectFactory } from "../src/generated/wire";
import { compareSettings, openReference, openSettings, settingsTest, themes, type Theme } from "./settings-visual";
import { Answer, settle, type Api, type Guard, type Snapshot } from "./visual";

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/council.json"), "utf8")) as { now: number; snapshot: Snapshot & { settings: object }; api: Api };
const references = path.resolve(import.meta.dirname, "../../docs/specs/council-decisions");
const renders = path.resolve(import.meta.dirname, "../test-results/settings-visual");

const PROJECT = "a25c26ea-1811-5562-97c2-aa8a948769b8";
const NAME = "review-gate-v2";
const TITLE = "Ask Council before answering";
const factory = { on: true, logins: ["alex"], login: "alex", paused: false, council_first: true } as ProjectFactory;

const snapshot: Snapshot = {
  ...fixture.snapshot,
  protocol: COUNCIL_FIRST_SINCE,
  settings: { ...fixture.snapshot.settings, projects: [{ id: PROJECT, name: NAME, repo: "https://github.com/acme/review-gate-v2" }], project_factory: { [PROJECT]: factory } },
};
const api: Api = {
  ...fixture.api,
  [`GET /api/projects/${PROJECT}/merge-queue`]: { open: true },
  [`GET /api/projects/${PROJECT}/factory-config`]: new Answer(404, { error: "There is no factory block to show." }),
  "GET /api/factory": { ...(fixture.api["GET /api/factory"] as object), projects: [{ id: PROJECT, name: NAME, factory, writer: null, status: null }] },
};

const test = settingsTest({ frames: ["director-council", "mobile-director-council"], api, snapshot, now: fixture.now, references });

async function openPanel(page: Page, guard: Guard, theme: Theme) {
  await openSettings(page, guard, theme, "/settings/projects");
  await page.getByRole("button", { name: new RegExp(NAME) }).first().click();
  const panel = page.getByTestId("council-first");
  await expect(panel.getByRole("switch", { name: `${TITLE} for ${NAME}` })).toBeChecked();
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await panel.evaluate((element) => {
    const { top } = element.getBoundingClientRect();
    element.parentElement!.style.marginTop = `${Math.ceil(top) - top}px`;
  });
  await settle(page, guard);
  return panel;
}

for (const theme of themes) {
  test(`${theme}: the switch's panel in an open project matches director-council`, ({ page, guard }) => compareSettings(page, guard, { theme, frame: "director-council", layer: "Council assistance", open: openPanel }));
}

test.describe("on a phone", () => {
  const SLACK = 3;
  const LINES = ["Ask Council first", "Check the issue and project files.", "On", "If Council cannot answer, the run waits for you. A second question always comes back to you."];

  test.use({ viewport: { width: 390, height: 844 } });

  const places = async (scope: ReturnType<Page["locator"]>) => {
    const boxes: { x: number; y: number; width: number; height: number }[] = [];
    for (const line of LINES) {
      const box = await scope.getByText(line, { exact: true }).filter({ visible: true }).first().boundingBox();
      expect(box, line).not.toBeNull();
      boxes.push(box!);
    }
    return boxes.map((box) => ({ x: box.x, y: box.y + box.height / 2 - (boxes[0]!.y + boxes[0]!.height / 2) }));
  };

  for (const theme of themes) {
    test(`${theme}: the panel follows mobile-director-council with no sideways scroll`, async ({ page, guard }) => {
      await openReference(page, guard, theme, "mobile-director-council", "Page");
      const drawn = await places(page.locator("body"));
      const panel = await openPanel(page, guard, theme);
      await panel.scrollIntoViewIfNeeded();
      const shown = await places(panel);
      LINES.forEach((line, at) => {
        expect.soft(Math.abs(shown[at]!.x - drawn[at]!.x), `${line}: across ${shown[at]!.x} for ${drawn[at]!.x}`).toBeLessThanOrEqual(SLACK);
        expect.soft(Math.abs(shown[at]!.y - drawn[at]!.y), `${line}: down ${shown[at]!.y} for ${drawn[at]!.y}`).toBeLessThanOrEqual(SLACK);
      });
      expect(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), "sideways scroll").toBeLessThanOrEqual(0);
      await page.screenshot({ path: path.join(renders, `phone-council-first-${theme}.png`) });
    });
  }
});
