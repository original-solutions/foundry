/// <reference lib="dom" />
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { appUrl, fromApi, own, REFERENCE, settle, SHOT, size, snapshotOf, TEST_CSS, themedPages, THRESHOLD, writeRenders, type Api, type Guard, type Served } from "./visual";

interface Fixture {
  now: number;
  snapshot: { protocol: number } & Record<string, unknown>;
  factory: unknown[];
  api: Api;
}

type Theme = "dark" | "light";

interface Target {
  layer: string;
  testId: string;
}

interface Shot {
  png: Buffer;
  text: string[];
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/plugins.json"), "utf8")) as Fixture;
const references = path.resolve(import.meta.dirname, "../../docs/specs/plugins");
const renders = path.resolve(import.meta.dirname, "../test-results/plugins-visual");
const MAX_DIFF_PIXELS = 100;

const TARGETS: Target[] = [
  { layer: "Page Head", testId: "plugins-head" },
  { layer: "Built in Section", testId: "plugins-built-in" },
];

const served: Served = {
  pages: themedPages(references, ["plugins"]),
  answer: fromApi(fixture.api),
  events: [fixture.snapshot, ...fixture.factory.map((status) => ({ type: "factory_status", protocol: fixture.snapshot.protocol, status }))],
};

const test = base.extend<{ guard: Guard }>({
  guard: async ({ page }, provide) => {
    const guard = await own(page, served);
    await provide(guard);
    guard.check();
  },
});

test.use({ viewport: { width: 1440, height: 1180 }, deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fixture.now);
});

function lines(locator: Locator): Promise<string[]> {
  return locator.evaluate((element) =>
    (element as HTMLElement).innerText
      .split("\n")
      .map((line) => line.replace(/\s+/g, " ").trim())
      .filter((line) => line !== ""),
  );
}

async function referenceShots(page: Page, guard: Guard, theme: Theme): Promise<Shot[]> {
  await page.goto(`${REFERENCE}/plugins-${theme}.html`);
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  const shots: Shot[] = [];
  for (const { layer } of TARGETS) {
    const element = page.locator(`[data-pencil-name="${layer}"]`);
    await expect(element, `the ${theme} reference's ${layer} layer`).toHaveCount(1);
    shots.push({ png: await element.screenshot(SHOT), text: await lines(element) });
  }
  return shots;
}

async function openPlugins(page: Page, guard: Guard, theme: Theme) {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.getByRole("navigation", { name: "Settings" }).getByRole("link", { name: /^Plugins/ }).click();
  await expect(page.getByTestId("plugins-built-in")).toContainText("4 of 8 vCPU in use");
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
}

async function compare(page: Page, theme: Theme, { testId }: Target, reference: Shot) {
  const stem = `${theme}-${testId}`;
  const name = snapshotOf(renders, `${stem}.png`, reference.png);
  const element = page.getByTestId(testId);
  await expect(element, `the app's ${testId}`).toHaveCount(1);
  const app = await element.screenshot(SHOT);
  await test.step(`write ${testId} renders`, () => writeRenders(page, renders, stem, app, reference.png));
  expect(size(app), `the ${theme} ${testId} size against its reference`).toBe(size(reference.png));
  await expect.soft(element, `the app's ${theme} ${testId} against its reference`).toHaveScreenshot(name, { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS });
  expect(await lines(element), `the ${theme} ${testId} text, line by line`).toEqual(reference.text);
}

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: the Plugins page's head and its Built in section match the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme);
    await openPlugins(page, guard, theme);
    for (const [i, target] of TARGETS.entries()) await compare(page, theme, target, shots[i]);
  });
}
