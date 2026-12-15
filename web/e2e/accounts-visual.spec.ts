/// <reference lib="dom" />
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { diff, FACES, FONT_FACES, missingFonts, SHOT, size, TEST_CSS, THRESHOLD } from "./visual";

type Api = Record<string, unknown>;

interface Fixture {
  now: number;
  signIn: { machine: string; sign_in: string; terminal: string; bytes: string; duplicate: unknown };
  snapshot: { protocol: number };
  api: Api;
}

interface Guard {
  check: () => void;
}

type Theme = "dark" | "light";

type Board = "accounts" | "add-account" | "new-session";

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

const PICK: Target = { layer: "Add Claude account Modal", testId: "add-claude-account-modal" };
const SIGNED_IN: Target = { layer: "Signed in Modal", testId: "signed-in-modal" };
const ALREADY: Target = { layer: "Already signed in Modal", testId: "already-signed-in-modal" };

const DIALOG: Target = { layer: "New Session Dialog", testId: "new-session-dialog" };
const PICKER: Target = { layer: "Model Picker Popover", testId: "model-picker-popover" };
const MENU: Target = { layer: "Account Menu", testId: "account-menu" };
const PROMPT = "Fix the login redirect so people land back on the page they came from after signing in. Add a test for the expired-session case.";

const OUTCOME = `POST /api/machines/${fixture.signIn.machine}/accounts/sign-in/${fixture.signIn.sign_in}`;
const DUPLICATE: Api = { ...fixture.api, [OUTCOME]: fixture.signIn.duplicate };

function appUrl(): string {
  const url = process.env.FOUNDRY_E2E_URL;
  if (!url) throw new Error("FOUNDRY_E2E_URL is not set: the e2e global setup serves the app");
  return url;
}

function referenceHtml(board: Board, theme: Theme): string {
  const html = readFileSync(path.join(references, `${board}-${theme}.html`), "utf8");
  const stripped = html.replace(/<link\s+rel="preconnect"[^>]*>\s*/g, "").replace(/<link\s+href="https:\/\/fonts\.googleapis\.com\/[^>]*>\s*/g, "");
  if (/fonts\.(googleapis|gstatic)\.com/.test(stripped)) throw new Error(`the ${theme} ${board} reference still names Google Fonts after stripping its links`);
  return stripped.replace("</head>", `<style>${FONT_FACES}</style></head>`);
}

function referenceAnswer(pathname: string): { body: string | Buffer; contentType: string } | undefined {
  const page = /^\/(accounts|add-account|new-session)-(dark|light)\.html$/.exec(pathname);
  if (page) return { body: referenceHtml(page[1] as Board, page[2] as Theme), contentType: "text/html; charset=utf-8" };
  const face = FACES.find(([, , file]) => pathname === `/fonts/${file}`);
  if (face) return { body: readFileSync(path.join(fonts, face[2])), contentType: "font/woff2" };
  return undefined;
}

async function own(page: Page, api: Api = fixture.api): Promise<Guard> {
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
    if (url.origin === app.origin && url.search === "" && key in api) return route.fulfill({ status: 200, json: api[key] });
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
      if (url.host === app.host && url.pathname === `/api/terminals/${encodeURIComponent(fixture.signIn.terminal)}` && url.searchParams.get("machine") === fixture.signIn.machine) {
        let ended = false;
        ws.onMessage(() => {
          if (ended) return;
          ended = true;
          ws.send(Buffer.from(fixture.signIn.bytes, "utf8"));
          void ws.close({ code: 1000, reason: "exited" });
        });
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

const test = base.extend<{ api: Api; guard: Guard }>({
  api: [fixture.api, { option: true }],
  guard: async ({ page, api }, provide) => {
    const guard = await own(page, api);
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
  return locator.evaluate((element) => {
    const swaps = [...element.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("textarea, input")].map((area) => {
      const stand = document.createElement("div");
      stand.textContent = area.value || area.placeholder;
      area.replaceWith(stand);
      return () => stand.replaceWith(area);
    });
    const text = (element as HTMLElement).innerText;
    for (const restore of swaps) restore();
    return text
      .split("\n")
      .map((line) => line.replace(/\s+/g, " ").trim())
      .filter((line) => line !== "");
  });
}

async function referenceShots(page: Page, guard: Guard, theme: Theme, board: Board = "accounts", targets: Target[] = TARGETS): Promise<Map<Target, Shot>> {
  await page.goto(`${REFERENCE}/${board}-${theme}.html`);
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  const shots = new Map<Target, Shot>();
  for (const target of targets) {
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

async function openPick(page: Page, guard: Guard, theme: Theme) {
  await openAccounts(page, guard, theme);
  await page.getByRole("button", { name: "Add Claude account", exact: true }).click();
  const modal = page.getByTestId(PICK.testId);
  await modal.getByRole("radio", { name: "foundry-w5", exact: true }).click();
  await expect(modal.getByRole("radio", { name: "foundry-w5", exact: true })).toHaveAttribute("aria-checked", "true");
  await settle(page, guard);
  return modal;
}

async function openDialog(page: Page, theme: Theme) {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("dialog", { name: "Jump to" }).waitFor();
  await page.keyboard.type("fix-login");
  await page.keyboard.press("Tab");
  await page.getByRole("option", { name: /^New session in main/ }).click();
  const dialog = page.getByTestId(DIALOG.testId);
  await expect(dialog).toBeVisible();
  await dialog.getByRole("textbox", { name: "Prompt" }).fill(PROMPT);
  await page.addStyleTag({ content: TEST_CSS });
  return dialog;
}

async function openPicker(page: Page, guard: Guard, theme: Theme) {
  const dialog = await openDialog(page, theme);
  await dialog.getByRole("button", { name: "Claude · opus · auto" }).click();
  await expect(page.getByTestId(PICKER.testId)).toBeVisible();
  await page.getByTestId(PICKER.testId).getByRole("radio", { name: "high", exact: true }).click();
  await expect(dialog.getByRole("button", { name: "Claude · opus · high" })).toBeVisible();
  await settle(page, guard);
  return dialog;
}

async function openMenu(page: Page, guard: Guard, theme: Theme) {
  const dialog = await openDialog(page, theme);
  await dialog.getByRole("button", { name: /^Account / }).click();
  await expect(page.getByTestId(MENU.testId)).toBeVisible();
  await settle(page, guard);
}

async function signIn(page: Page, guard: Guard, theme: Theme, result: Target) {
  const modal = await openPick(page, guard, theme);
  await modal.getByRole("button", { name: "Open sign-in terminal", exact: true }).click();
  await expect(page.getByTestId(result.testId)).toBeVisible();
  await settle(page, guard);
}

async function compare(page: Page, theme: Theme, target: Target, reference: Shot) {
  const name = snapshotOf(theme, target, reference.png);
  const element = page.getByTestId(target.testId);
  await expect(element, `the app's ${target.testId}`).toHaveCount(1);
  const app = await element.screenshot(SHOT);
  await test.step(`write ${target.testId} renders`, () => writeRenders(page, `accounts-${theme}-${target.testId}`, app, reference.png));
  expect(size(app), `the ${theme} ${target.testId} size against its reference`).toBe(size(reference.png));
  await expect.soft(element, `the app's ${theme} ${target.testId} against its reference`).toHaveScreenshot(name, MATCH);
  expect(await lines(element), `the ${theme} ${target.testId} text, line by line`).toEqual(reference.text);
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
    for (const target of TARGETS) await compare(page, theme, target, shots.get(target)!);
  });

  test(`${theme}: the Add Claude account modal with foundry-w5 picked matches the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme, "add-account", [PICK]);
    await openPick(page, guard, theme);
    await compare(page, theme, PICK, shots.get(PICK)!);
  });

  test(`${theme}: the Signed in modal matches the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme, "add-account", [SIGNED_IN]);
    await signIn(page, guard, theme, SIGNED_IN);
    await compare(page, theme, SIGNED_IN, shots.get(SIGNED_IN)!);
  });
}

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: the New session dialog matches the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme, "new-session", [DIALOG]);
    await openPicker(page, guard, theme);
    await compare(page, theme, DIALOG, shots.get(DIALOG)!);
  });

  test(`${theme}: the Model picker popover matches the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme, "new-session", [PICKER]);
    await openPicker(page, guard, theme);
    await compare(page, theme, PICKER, shots.get(PICKER)!);
  });

  test(`${theme}: the Account menu matches the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme, "new-session", [MENU]);
    await openMenu(page, guard, theme);
    await compare(page, theme, MENU, shots.get(MENU)!);
  });
}

test("negative control: the picker comparison fails with the model options set in the accent colour", async ({ page, guard }) => {
  const reference = (await referenceShots(page, guard, "dark", "new-session", [PICKER])).get(PICKER)!;
  const name = snapshotOf("dark", PICKER, reference.png);
  await openPicker(page, guard, "dark");
  const element = page.getByTestId(PICKER.testId);
  await element.getByRole("group", { name: "Models" }).getByRole("button").evaluateAll((nodes) => nodes.forEach((node) => {
    (node as HTMLElement).style.fontWeight = "600";
    (node as HTMLElement).style.color = "#C8F060";
  }));
  await settle(page, guard);
  const shot = await element.screenshot(SHOT);
  const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
  test.info().annotations.push({ type: "diff pixels", description: `picker option restyled: ${count}` });
  console.log(`negative control, picker option restyled: ${count} diff pixels`);
  await expect(element, "the picker with a restyled option").not.toHaveScreenshot(name, MATCH);
});

test.describe("a sign-in the machine already holds", () => {
  test.use({ api: DUPLICATE });

  for (const theme of ["dark", "light"] as const) {
    test(`${theme}: the Already signed in modal matches the reference`, async ({ page, guard }) => {
      const shots = await referenceShots(page, guard, theme, "add-account", [ALREADY]);
      await signIn(page, guard, theme, ALREADY);
      await compare(page, theme, ALREADY, shots.get(ALREADY)!);
    });
  }
});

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

test("negative control: the modal comparison fails with the modal text set to the accent colour", async ({ page, guard }) => {
  const reference = (await referenceShots(page, guard, "dark", "add-account", [PICK])).get(PICK)!;
  const name = snapshotOf("dark", PICK, reference.png);
  const element = await openPick(page, guard, "dark");
  await page.evaluate(() => {
    const root = document.documentElement;
    root.style.setProperty("--set-muted", getComputedStyle(root).getPropertyValue("--set-accent"));
  });
  await settle(page, guard);
  const shot = await element.screenshot(SHOT);
  const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
  test.info().annotations.push({ type: "diff pixels", description: `modal text in the accent colour: ${count}` });
  console.log(`negative control, modal text in the accent colour: ${count} diff pixels`);
  await expect(element, "the modal with its text in the accent colour").not.toHaveScreenshot(name, MATCH);
});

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
