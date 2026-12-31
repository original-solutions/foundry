/// <reference lib="dom" />
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { diff, FACES, FONT_FACES, missingFonts, SHOT, size, TEST_CSS, THRESHOLD } from "./visual";

type Api = Record<string, unknown>;

type Snapshot = { settings: Record<string, unknown> } & Record<string, unknown>;

type Theme = "dark" | "light";

type Board = "workflow" | "mobile-workflow";

interface Guard {
  check: () => void;
}

interface Shot {
  png: Buffer;
  text: string[];
}

interface Keep {
  drop: string[];
  hide: string[];
  words: [string, string][];
}

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const references = path.resolve(import.meta.dirname, "../../docs/specs/plugins");
const fonts = path.resolve(import.meta.dirname, "../src/fonts");
const renders = path.resolve(import.meta.dirname, "../test-results/workflow-visual");
const REFERENCE = "http://reference.test";
const MAX_DIFF_PIXELS = 100;

const PROJECT = "a25c26ea-1811-5562-97c2-aa8a948769b8";
const NAME = "os-people-hub";
const FACTORY = { on: true, logins: ["alex"], paused: false, priority: "normal", merge_queue: "automatic", release_manager: true };
const ISSUES = "The issues of acme/os-people-hub on GitHub.";

const api: Api = {
  ...fleet.api,
  "GET /api/factory": { ...(fleet.api["GET /api/factory"] as object), projects: [{ id: PROJECT, name: NAME, factory: FACTORY, writer: null, status: null }] },
  [`GET /api/projects/${PROJECT}/factory-config`]: { text: "factory:\n  gate: []\n", head: "0ef2bb0af0ef2bb0af0ef2bb0af0ef2bb0af0ef2", branch: "main", errors: [], gate: { commands: 5, in_ci: false }, review: "shadow" },
};

const snapshot: Snapshot = {
  ...fleet.snapshot,
  settings: {
    ...fleet.snapshot.settings,
    projects: [{ id: PROJECT, name: NAME, repo: "https://github.com/acme/os-people-hub" }],
    project_factory: { [PROJECT]: FACTORY },
    director: { needs_info: "draft", stuck_retry: "draft", answers_per_issue: 2, paused: false },
  },
};

const BOARDS: Record<Board, { viewport: { width: number; height: number }; keep: Keep }> = {
  workflow: {
    viewport: { width: 1440, height: 1024 },
    keep: {
      drop: [
        "Build Stage/Change Button",
        "acme-security Reviewer",
        "acme-licences Reviewer",
        "Add Row",
        "Issue Host/Change Button",
        "Issues/Divider",
        "Take Tickets",
        "Ticket Note",
      ],
      hide: ["Council Reviewer/Remove Button"],
      words: [
        ["tc-roadmap · Platform roadmap", "GitHub Issues"],
        ["Connected as Tom · tickets start with ISS-", ISSUES],
      ],
    },
  },
  "mobile-workflow": {
    viewport: { width: 390, height: 1397 },
    keep: {
      drop: ["Build Row/chevron-right icon", "acme-security Row", "acme-licences Row", "Add a reviewer Button", "Review Note", "tc-roadmap Row/chevron-right icon", "Take tickets"],
      hide: [],
      words: [
        ["tc-roadmap", "GitHub Issues"],
        ["Platform roadmap · connected as Tom", ISSUES],
      ],
    },
  },
};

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
  const page = /^\/(workflow|mobile-workflow)-(dark|light)\.html$/.exec(pathname);
  if (page) return { body: referenceHtml(page[1] as Board, page[2] as Theme), contentType: "text/html; charset=utf-8" };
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
      const request = route.request();
      const url = new URL(request.url());
      const key = `${request.method()} ${url.pathname}`;
      if (url.origin === app.origin && !url.pathname.startsWith("/api/")) return route.continue();
      if (url.origin === app.origin && url.search === "" && key in api) return route.fulfill({ status: 200, json: api[key] });
      const answer = url.origin === REFERENCE ? referenceAnswer(url.pathname) : undefined;
      if (answer) return route.fulfill({ status: 200, ...answer });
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
        ws.send(JSON.stringify(snapshot));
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

test.use({ deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fleet.now);
});

async function settle(page: Page, guard: Guard) {
  guard.check();
  expect(await missingFonts(page), "fonts that are not loaded").toEqual([]);
  await page.mouse.move(0, 0);
  guard.check();
}

async function lines(locator: Locator): Promise<string[]> {
  const text = await locator.innerText();
  return text
    .split("\n")
    .map((line) => line.replace(/\s+/g, " ").trim())
    .filter((line) => line !== "")
    .sort();
}

function leaveOut(content: Locator, keep: Keep): Promise<string[]> {
  return content.evaluate((root, { drop, hide, words }) => {
    const missing: string[] = [];
    const layer = (path: string) => {
      const found = root.querySelectorAll<HTMLElement>(
        path
          .split("/")
          .map((name) => `[data-pencil-name="${name}"]`)
          .join(" "),
      );
      if (found.length !== 1) missing.push(`${path}: ${found.length}`);
      return found[0];
    };
    for (const path of drop) {
      const found = layer(path);
      const above = found?.previousElementSibling as HTMLElement | null | undefined;
      if (/ (Reviewer|Row)$/.test(path) && /^Divider( Row)?$/.test(above?.dataset.pencilName ?? "")) above!.remove();
      found?.remove();
    }
    for (const path of hide) {
      const found = layer(path);
      if (found) found.style.visibility = "hidden";
    }
    for (const [from, to] of words) {
      const found = [...root.querySelectorAll<HTMLElement>("*")].filter((node) => node.childElementCount === 0 && node.textContent.trim() === from);
      if (found.length === 1) found[0]!.textContent = to;
      else missing.push(`${from}: ${found.length}`);
    }
    root.style.height = "auto";
    const line = root.querySelector<HTMLElement>('[data-pencil-name="Stage Line"]');
    if (line) {
      const last = root.querySelector('[data-pencil-name="Recover Stage"]')!.firstElementChild!.getBoundingClientRect();
      line.style.height = `${last.top + last.height / 2 - line.getBoundingClientRect().top}px`;
    }
    return missing;
  }, keep);
}

async function referenceShot(page: Page, guard: Guard, board: Board, theme: Theme): Promise<Shot> {
  await page.goto(`${REFERENCE}/${board}-${theme}.html`);
  await page.addStyleTag({ content: TEST_CSS });
  const content = page.locator('[data-pencil-name="Content"]');
  await expect(content, `the ${theme} ${board} reference's Content layer`).toHaveCount(1);
  expect(await leaveOut(content, BOARDS[board].keep), "the layers and words the reference does not hold once").toEqual([]);
  await settle(page, guard);
  return { png: await content.screenshot(SHOT), text: await lines(content) };
}

async function openWorkflow(page: Page, guard: Guard, theme: Theme): Promise<Locator> {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.goto(`${appUrl()}/settings/projects/${PROJECT}/workflow`);
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  const region = page.getByRole("region", { name: `${NAME} · Workflow`, exact: true });
  await expect(region.getByRole("heading", { name: "Review", exact: true })).toBeVisible();
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  return region;
}

function snapshotOf(name: string, reference: Buffer) {
  const info = test.info();
  expect(info.config.updateSnapshots, "the update-snapshots mode, which may not overwrite a reference").toBe("none");
  const file = info.snapshotPath(name, { kind: "screenshot" });
  expect(path.dirname(file), "the snapshot directory").toBe(renders);
  mkdirSync(renders, { recursive: true });
  writeFileSync(file, reference);
}

async function writeRenders(page: Page, stem: string, app: Buffer, reference: Buffer) {
  writeFileSync(path.join(renders, `${stem}-app.png`), app);
  writeFileSync(path.join(renders, `${stem}-reference.png`), reference);
  if (size(app) !== size(reference)) return;
  const { count, png } = await diff(page, app, reference);
  writeFileSync(path.join(renders, `${stem}-diff.png`), png);
  writeFileSync(path.join(renders, `${stem}-diff.txt`), `${count}\n`);
}

test("a request or socket the fixture does not answer fails the test with its URL", async ({ page }) => {
  const guard = await own(page);
  await page.goto(`${appUrl()}/settings/projects/${PROJECT}/workflow`);
  await expect(page.getByRole("region", { name: `${NAME} · Workflow`, exact: true })).toBeVisible();
  guard.check();
  const missing = `${appUrl()}/api/not-in-the-fixture`;
  const elsewhere = "https://elsewhere.invalid/script.js";
  await page.evaluate(
    async (urls) => {
      for (const url of urls) await fetch(url).catch(() => undefined);
    },
    [missing, elsewhere],
  );
  expect(guard.check).toThrow(`unanswered request: ${missing}`);
  expect(guard.check).toThrow(`unanswered request: ${elsewhere}`);
});

for (const board of ["workflow", "mobile-workflow"] as const) {
  test.describe(board, () => {
    test.use({ viewport: BOARDS[board].viewport });

    for (const theme of ["dark", "light"] as const) {
      test(`${theme}: a project set up as drawn matches the ${board} reference`, async ({ page, guard }) => {
        const reference = await referenceShot(page, guard, board, theme);
        const region = await openWorkflow(page, guard, theme);
        if (board === "workflow") {
          await region.getByRole("link", { name: "Open Council", exact: true }).evaluate((link) => {
            link.style.visibility = "hidden";
          });
        }
        const name = `${board}-${theme}.png`;
        snapshotOf(name, reference.png);
        const app = await region.screenshot(SHOT);
        await test.step("write the renders", () => writeRenders(page, `${board}-${theme}`, app, reference.png));
        expect(size(app), `the ${theme} page's size against its reference`).toBe(size(reference.png));
        await expect.soft(region, `the app's ${theme} page against its reference`).toHaveScreenshot(name, { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS });
        expect(await lines(region), `the ${theme} page's text`).toEqual(reference.text);
      });
    }
  });
}
