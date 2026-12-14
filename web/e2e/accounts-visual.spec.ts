/// <reference lib="dom" />
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { diff, FACES, FONT_FACES, missingFonts, SHOT, size, TEST_CSS, THRESHOLD } from "./visual";

interface Fixture {
  now: number;
  snapshot: { protocol: number };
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

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as Fixture;
const references = path.resolve(import.meta.dirname, "../../docs/specs/ai-accounts");
const fonts = path.resolve(import.meta.dirname, "../src/fonts");
const renders = path.resolve(import.meta.dirname, "../test-results/accounts-visual");
const REFERENCE = "http://reference.test";
const WIDTH = 1492;
const HEIGHT = 1064;
const MAX_DIFF_PIXELS = 100;

const TARGETS: Target[] = [
  { layer: "Settings Main", testId: "settings-main" },
  { layer: "AI accounts Nav Item", testId: "ai-accounts-nav-item" },
];

const MAIN = TARGETS[0];

function appUrl(): string {
  const url = process.env.FOUNDRY_E2E_URL;
  if (!url) throw new Error("FOUNDRY_E2E_URL is not set: the e2e global setup serves the app");
  return url;
}

function referenceHtml(theme: Theme): string {
  const html = readFileSync(path.join(references, `accounts-${theme}.html`), "utf8");
  const stripped = html.replace(/<link\s+rel="preconnect"[^>]*>\s*/g, "").replace(/<link\s+href="https:\/\/fonts\.googleapis\.com\/[^>]*>\s*/g, "");
  if (/fonts\.(googleapis|gstatic)\.com/.test(stripped)) throw new Error(`the ${theme} accounts reference still names Google Fonts after stripping its links`);
  return stripped.replace("</head>", `<style>${FONT_FACES}</style></head>`);
}

function referenceAnswer(pathname: string): { body: string | Buffer; contentType: string } | undefined {
  const page = /^\/accounts-(dark|light)\.html$/.exec(pathname);
  if (page) return { body: referenceHtml(page[1] as Theme), contentType: "text/html; charset=utf-8" };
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
      if (url.origin === app.origin && !url.pathname.startsWith("/api/")) return route.continue();
      if (url.origin === REFERENCE) {
        const answer = referenceAnswer(url.pathname);
        if (answer) return route.fulfill({ status: 200, ...answer });
      }
      unanswered.push(url.href);
      return route.abort("blockedbyclient");
    },
  );
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const key = `${request.method()} ${url.pathname}`;
    if (url.origin === app.origin && url.search === "" && key in fixture.api) return route.fulfill({ status: 200, json: fixture.api[key] });
    unanswered.push(url.href);
    return route.abort("blockedbyclient");
  });
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        ws.send(JSON.stringify(fixture.snapshot));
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

test.use({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fixture.now);
});

async function settle(page: Page, guard: Guard) {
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

async function referenceShots(page: Page, guard: Guard, theme: Theme): Promise<Map<Target, Shot>> {
  await page.goto(`${REFERENCE}/accounts-${theme}.html`);
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  const shots = new Map<Target, Shot>();
  for (const target of TARGETS) {
    const element = page.locator(`[data-pencil-name="${target.layer}"]`);
    await expect(element, `the ${theme} reference's ${target.layer} layer`).toHaveCount(1);
    shots.set(target, { png: await element.screenshot(SHOT), text: await lines(element) });
  }
  return shots;
}

async function openAccounts(page: Page, guard: Guard, theme: Theme) {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.getByTestId("ai-accounts-nav-item").click();
  await expect(page.getByTestId(MAIN.testId)).toContainText("old@example.com");
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
}

function snapshotOf(theme: Theme, target: Target, reference: Buffer): string {
  const info = test.info();
  expect(info.config.updateSnapshots, "the update-snapshots mode, which may not overwrite a reference").toBe("none");
  const name = `accounts-${theme}-${target.testId}.png`;
  const file = info.snapshotPath(name, { kind: "screenshot" });
  expect(path.dirname(file), "the snapshot directory").toBe(renders);
  mkdirSync(renders, { recursive: true });
  writeFileSync(file, reference);
  return name;
}

async function writeRenders(page: Page, stem: string, app: Buffer, reference: Buffer) {
  mkdirSync(renders, { recursive: true });
  writeFileSync(path.join(renders, `${stem}-app.png`), app);
  writeFileSync(path.join(renders, `${stem}-reference.png`), reference);
  if (size(app) !== size(reference)) return;
  const { count, png } = await diff(page, app, reference);
  writeFileSync(path.join(renders, `${stem}-diff.png`), png);
  writeFileSync(path.join(renders, `${stem}-diff.txt`), `${count}\n`);
}

const MATCH = { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS };

test("a request or socket the fixture does not answer fails the test with its URL", async ({ page }) => {
  const guard = await own(page);
  await page.goto(`${appUrl()}/settings/accounts`);
  await expect(page.getByTestId(MAIN.testId)).toContainText("alex@acme.dev");
  const api = `${appUrl()}/api/not-in-the-fixture`;
  const elsewhere = "https://elsewhere.invalid/script.js";
  const socket = `${appUrl().replace(/^http/, "ws")}/api/not-a-socket`;
  await page.evaluate(
    async ({ api, elsewhere, socket }) => {
      await fetch(api).catch(() => undefined);
      await fetch(elsewhere).catch(() => undefined);
      await new Promise<void>((resolve) => {
        const ws = new WebSocket(socket);
        ws.onclose = () => resolve();
        ws.onerror = () => resolve();
      });
    },
    { api, elsewhere, socket },
  );
  expect(guard.check).toThrow(`unanswered request: ${api}`);
  expect(guard.check).toThrow(`unanswered request: ${elsewhere}`);
  expect(guard.check).toThrow(`unanswered request: ${socket}`);
});

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: the AI accounts page and its nav item match the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme);
    await openAccounts(page, guard, theme);
    for (const target of TARGETS) {
      const reference = shots.get(target)!;
      const name = snapshotOf(theme, target, reference.png);
      const element = page.getByTestId(target.testId);
      await expect(element, `the app's ${target.testId}`).toHaveCount(1);
      const app = await element.screenshot(SHOT);
      await test.step(`write ${target.testId} renders`, () => writeRenders(page, `accounts-${theme}-${target.testId}`, app, reference.png));
      expect(size(app), `the ${theme} ${target.testId} size against its reference`).toBe(size(reference.png));
      await expect.soft(element, `the app's ${theme} ${target.testId} against its reference`).toHaveScreenshot(name, MATCH);
      expect(await lines(element), `the ${theme} ${target.testId} text, line by line`).toEqual(reference.text);
    }
  });
}

const CONTROLS: [string, (page: Page) => Promise<void>][] = [
  [
    "the account row border colour set to the accent colour",
    (page) =>
      page.evaluate(() => {
        const root = document.documentElement;
        root.style.setProperty("--set-border", getComputedStyle(root).getPropertyValue("--set-accent"));
      }),
  ],
  [
    "the first account row's padding raised by 4 px",
    async (page) => {
      const row = page.getByRole("list", { name: "Claude accounts" }).getByRole("listitem").first();
      await expect(row).toHaveCSS("padding", "14px");
      await row.evaluate((element) => {
        (element as HTMLElement).style.padding = "18px";
      });
    },
  ],
  [
    "At limit changed to Ready on the second identity's foundry-w4 chip",
    async (page) => {
      const chip = page.getByRole("list", { name: "Claude accounts" }).getByRole("listitem").nth(1).getByTestId("machine-chip").filter({ hasText: "foundry-w4" });
      const word = chip.getByText("At limit", { exact: true });
      await expect(word).toHaveCount(1);
      await word.evaluate((element) => {
        element.textContent = "Ready";
      });
    },
  ],
];

for (const [change, apply] of CONTROLS) {
  test(`negative control: the comparison fails with ${change}`, async ({ page, guard }) => {
    const reference = (await referenceShots(page, guard, "dark")).get(MAIN)!;
    const name = snapshotOf("dark", MAIN, reference.png);
    await openAccounts(page, guard, "dark");
    await apply(page);
    await settle(page, guard);
    const element = page.getByTestId(MAIN.testId);
    const shot = await element.screenshot(SHOT);
    const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
    test.info().annotations.push({ type: "diff pixels", description: `${change}: ${count}` });
    console.log(`negative control, ${change}: ${count} diff pixels`);
    await expect(element, `the app with ${change}`).not.toHaveScreenshot(name, MATCH);
  });
}
