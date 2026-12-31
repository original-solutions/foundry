/// <reference lib="dom" />
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { diff, FACES, FONT_FACES, missingFonts, SHOT, size, TEST_CSS, THRESHOLD } from "./visual";

interface Fixture {
  now: number;
  snapshot: { protocol: number } & Record<string, unknown>;
  factory: unknown[];
  api: Record<string, unknown>;
}

interface Guard {
  check: () => void;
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
const fonts = path.resolve(import.meta.dirname, "../src/fonts");
const renders = path.resolve(import.meta.dirname, "../test-results/plugins-visual");
const REFERENCE = "http://reference.test";
const MAX_DIFF_PIXELS = 100;

const TARGETS: Target[] = [
  { layer: "Page Head", testId: "plugins-head" },
  { layer: "Built in Section", testId: "plugins-built-in" },
];

function appUrl(): string {
  const url = process.env.FOUNDRY_E2E_URL;
  if (!url) throw new Error("FOUNDRY_E2E_URL is not set: the e2e global setup serves the app");
  return url;
}

function referenceHtml(theme: string): string {
  const html = readFileSync(path.join(references, `plugins-${theme}.html`), "utf8");
  const stripped = html.replace(/<link\s+rel="preconnect"[^>]*>\s*/g, "").replace(/<link\s+href="https:\/\/fonts\.googleapis\.com\/[^>]*>\s*/g, "");
  if (/fonts\.(googleapis|gstatic)\.com/.test(stripped)) throw new Error(`the ${theme} plugins reference still names Google Fonts after stripping its links`);
  return stripped.replace("</head>", `<style>${FONT_FACES}</style></head>`);
}

function referenceAnswer(pathname: string): { body: string | Buffer; contentType: string } | undefined {
  const page = /^\/plugins-(dark|light)\.html$/.exec(pathname);
  if (page) return { body: referenceHtml(page[1]), contentType: "text/html; charset=utf-8" };
  const face = FACES.find(([, , file]) => pathname === `/fonts/${file}`);
  if (face) return { body: readFileSync(path.join(fonts, face[2])), contentType: "font/woff2" };
  return undefined;
}

async function own(page: Page): Promise<Guard> {
  const app = new URL(appUrl());
  const unanswered: string[] = [];
  await page.route(
    () => true,
    async (route) => {
      const url = new URL(route.request().url());
      if (url.origin === REFERENCE) {
        const answer = referenceAnswer(url.pathname);
        if (answer) return route.fulfill({ status: 200, ...answer });
      }
      if (url.origin === app.origin) {
        if (!url.pathname.startsWith("/api/")) return route.continue();
        const key = `${route.request().method()} ${url.pathname}`;
        if (url.search === "" && key in fixture.api) return route.fulfill({ status: 200, json: fixture.api[key] });
      }
      unanswered.push(url.href);
      return route.abort("blockedbyclient");
    },
  );
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        ws.send(JSON.stringify(fixture.snapshot));
        for (const status of fixture.factory) ws.send(JSON.stringify({ type: "factory_status", protocol: fixture.snapshot.protocol, status }));
        return;
      }
      unanswered.push(url.href);
      void ws.close({ code: 1008, reason: "not in the fixture" });
    },
  );
  return {
    check: () => {
      if (unanswered.length > 0) throw new Error(unanswered.map((url) => `unanswered request: ${url}`).join("\n"));
    },
  };
}

const test = base.extend<{ guard: Guard }>({
  guard: async ({ page }, provide) => {
    const guard = await own(page);
    await provide(guard);
    guard.check();
  },
});

test.use({ viewport: { width: 1440, height: 1180 }, deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fixture.now);
});

async function settle(page: Page, guard: Guard) {
  await page.addStyleTag({ content: TEST_CSS });
  guard.check();
  expect(await missingFonts(page), "fonts that are not loaded").toEqual([]);
  await page.mouse.move(0, 0);
  guard.check();
}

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
  await settle(page, guard);
}

async function writeRenders(page: Page, stem: string, app: Buffer, reference: Buffer) {
  writeFileSync(path.join(renders, `${stem}-app.png`), app);
  writeFileSync(path.join(renders, `${stem}-reference.png`), reference);
  if (size(app) !== size(reference)) return;
  const { count, png } = await diff(page, app, reference);
  writeFileSync(path.join(renders, `${stem}-diff.png`), png);
  writeFileSync(path.join(renders, `${stem}-diff.txt`), `${count}\n`);
}

async function compare(page: Page, theme: Theme, { testId }: Target, reference: Shot) {
  const info = test.info();
  expect(info.config.updateSnapshots, "the update-snapshots mode, which may not overwrite a reference").toBe("none");
  const stem = `${theme}-${testId}`;
  const file = info.snapshotPath(`${stem}.png`, { kind: "screenshot" });
  expect(path.dirname(file), "the snapshot directory").toBe(renders);
  mkdirSync(renders, { recursive: true });
  writeFileSync(file, reference.png);

  const element = page.getByTestId(testId);
  await expect(element, `the app's ${testId}`).toHaveCount(1);
  const app = await element.screenshot(SHOT);
  await test.step(`write ${testId} renders`, () => writeRenders(page, stem, app, reference.png));
  expect(size(app), `the ${theme} ${testId} size against its reference`).toBe(size(reference.png));
  await expect.soft(element, `the app's ${theme} ${testId} against its reference`).toHaveScreenshot(`${stem}.png`, { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS });
  expect(await lines(element), `the ${theme} ${testId} text, line by line`).toEqual(reference.text);
}

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: the Plugins page's head and its Built in section match the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme);
    await openPlugins(page, guard, theme);
    for (const [i, target] of TARGETS.entries()) await compare(page, theme, target, shots[i]);
  });
}
