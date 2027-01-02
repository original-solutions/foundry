/// <reference lib="dom" />
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import type { FactoryConfig } from "../src/generated/rest";
import type { DirectorSettings, ProjectFactory } from "../src/generated/wire";
import { gateView } from "../src/review-gate-fixtures";
import { appUrl, fromApi, own, REFERENCE, settle, SHOT, size, snapshotOf, TEST_CSS, themedPages, THRESHOLD, writeRenders, type Api, type Guard, type Served, type Snapshot } from "./visual";

type Theme = "dark" | "light";

type Board = "workflow" | "mobile-workflow";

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
const references = path.resolve(import.meta.dirname, "../../docs/specs/workflow");
const renders = path.resolve(import.meta.dirname, "../test-results/workflow-visual");
const MAX_DIFF_PIXELS = 100;

const PROJECT = "a25c26ea-1811-5562-97c2-aa8a948769b8";
const NAME = "os-people-hub";
const FACTORY: ProjectFactory = { on: true, logins: ["alex"], paused: false, priority: "normal", merge_queue: "auto", release_manager: true };
const ISSUES = "The issues of acme/os-people-hub on GitHub.";

const CONFIG: FactoryConfig = { text: "factory:\n  gate: []\n", head: "0ef2bb0af0ef2bb0af0ef2bb0af0ef2bb0af0ef2", branch: "main", errors: [], gate: { commands: 5, in_ci: false }, review: "shadow" };
const DIRECTOR: Partial<DirectorSettings> = { needs_info: "draft", stuck_retry: "draft", answers_per_issue: 2, paused: false };

const api: Api = {
  ...fleet.api,
  "GET /api/review-gate/settings": gateView(),
  "GET /api/factory": { ...(fleet.api["GET /api/factory"] as object), projects: [{ id: PROJECT, name: NAME, factory: FACTORY, writer: null, status: null }] },
  [`GET /api/projects/${PROJECT}/factory-config`]: CONFIG,
};

const snapshot: Snapshot = {
  ...fleet.snapshot,
  settings: {
    ...fleet.snapshot.settings,
    projects: [{ id: PROJECT, name: NAME, repo: "https://github.com/acme/os-people-hub" }],
    project_factory: { [PROJECT]: FACTORY },
    director: DIRECTOR,
  },
};

const BOARDS: Record<Board, { viewport: { width: number; height: number }; keep: Keep }> = {
  workflow: {
    viewport: { width: 1416, height: 1024 },
    keep: {
      drop: [
        "acme-security Reviewer",
        "acme-licences Reviewer",
        "Add Row",
        "Issue Host/Change Button",
        "Issues/Divider",
        "Take Tickets",
        "Ticket Note",
      ],
      hide: ["Build Stage/Change Button/chevron-down icon", "Council Reviewer/Remove Button"],
      words: [
        ["tc-roadmap · Platform roadmap", "GitHub Issues"],
        ["Connected as Tom · tickets start with ISS-", ISSUES],
      ],
    },
  },
  "mobile-workflow": {
    viewport: { width: 390, height: 1397 },
    keep: {
      drop: ["acme-security Row", "acme-licences Row", "Add a reviewer Button", "Review Note", "tc-roadmap Row/chevron-right icon", "Take tickets"],
      hide: [],
      words: [
        ["tc-roadmap", "GitHub Issues"],
        ["Platform roadmap · connected as Tom", ISSUES],
      ],
    },
  },
};

const served: Served = { pages: themedPages(references, ["workflow", "mobile-workflow"]), answer: fromApi(api), events: [snapshot] };

const test = base.extend<{ guard: Guard }>({
  guard: async ({ page }, provide) => {
    const guard = await own(page, served);
    await provide(guard);
    guard.check();
  },
});

test.use({ deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fleet.now);
});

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

test("a request or socket the fixture does not answer fails the test with its URL", async ({ page }) => {
  const guard = await own(page, served);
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
          await region.getByRole("link", { name: "Change build workflow", exact: true }).evaluate((link) => {
            link.querySelector("svg")!.style.visibility = "hidden";
          });
        }
        const name = `${board}-${theme}.png`;
        snapshotOf(renders, name, reference.png);
        const app = await region.screenshot(SHOT);
        await test.step("write the renders", () => writeRenders(page, renders, `${board}-${theme}`, app, reference.png));
        expect(size(app), `the ${theme} page's size against its reference`).toBe(size(reference.png));
        await expect.soft(region, `the app's ${theme} page against its reference`).toHaveScreenshot(name, { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS });
        expect(await lines(region), `the ${theme} page's text`).toEqual(reference.text);
      });
    }
  });
}
