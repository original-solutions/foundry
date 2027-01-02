/// <reference lib="dom" />
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { gateView } from "../src/review-gate-fixtures";
import { appUrl, diff, fromApi, lines, own, REFERENCE, settle, SHOT, size, snapshotOf, TEST_CSS, themedPages, THRESHOLD, writeRenders, type Api, type Guard, type Served } from "./visual";

interface Fixture {
  now: number;
  personal: unknown;
  snapshot: { settings: { council: { members: unknown[] } } & Record<string, unknown> } & Record<string, unknown>;
  api: Api;
}

type Theme = "dark" | "light";
type Board = "council" | "four-members" | "add-member";
type Within = (page: Page) => Locator;

interface Part {
  name: string;
  board: Board;
  layer: string;
  app: Within;
  anyOrder?: boolean;
  leftOut?: LeftOut[];
}

interface LeftOut {
  layers: string[];
  app: Within;
}

interface Shot {
  png: Buffer;
  text: string[];
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/council.json"), "utf8")) as Fixture;
const references = path.resolve(import.meta.dirname, "../../docs/specs/council-decisions");
const renders = path.resolve(import.meta.dirname, "../test-results/council-visual");
const WIDTH = 1440;
const CONTENT = 1100;
const MAX_DIFF_PIXELS = 100;
const QUESTIONS = "Ready for questions";

const { settings } = fixture.snapshot;
const fourMembers = { ...fixture.snapshot, settings: { ...settings, council: { members: [...settings.council.members, fixture.personal] } } };

const council: Within = (page) => page.getByRole("region", { name: "Council", exact: true });
const roster: Within = (page) => page.getByTestId("voting-roster");
const dialog: Within = (page) => page.getByTestId("member-dialog");
const readiness: Within = (page) => page.getByRole("region", { name: QUESTIONS });
const rows: Within = (page) => roster(page).getByRole("listitem");
const codexRows: Within = (page) => rows(page).filter({ has: page.locator("option:checked", { hasText: /^Codex/ }) });
const inRows = (drawn: string[]): LeftOut[] => [
  { layers: drawn.flatMap((account, at) => (account.startsWith("Codex") ? [`Member ${at + 1}/Factory (high)`] : [])), app: (page) => codexRows(page).getByRole("combobox", { name: "Effort" }) },
  { layers: drawn.map((account, at) => `Member ${at + 1}/${account}`), app: (page) => rows(page).getByRole("combobox", { name: "Agent" }) },
  { layers: [], app: (page) => roster(page).getByTestId("runs-on") },
  { layers: ["Agent & account"], app: (page) => roster(page).getByText("Agent", { exact: true }) },
];
const THREE = ["Claude · Work", "Codex · Work", "Claude · Team"];
const inDialog: LeftOut[] = [
  { layers: ["Factory (high)"], app: (page) => dialog(page).getByRole("combobox", { name: "Effort" }) },
  { layers: ["Agent & connected account"], app: (page) => dialog(page).getByText("Agent", { exact: true }) },
  { layers: ["Codex · Personal"], app: (page) => dialog(page).getByRole("combobox", { name: "Agent" }) },
  { layers: [], app: (page) => dialog(page).getByTestId("runs-on") },
  { layers: ["Model on Codex · Personal"], app: (page) => dialog(page).getByText("Model on Codex", { exact: true }) },
  { layers: ["Only models available on this account are listed."], app: (page) => dialog(page).getByText("Only models available on Codex are listed.", { exact: true }) },
];

const HEADER: Part = { name: "page-header", board: "council", layer: "Page Head", app: (page) => council(page).locator("header").first() };
const READY: Part = { name: "readiness", board: "council", layer: "Council readiness", app: readiness };
const ROSTER: Part = { name: "members", board: "council", layer: "Voting roster", app: roster, leftOut: inRows(THREE) };
const FOUR: Part = { ...ROSTER, name: "four-members", board: "four-members", leftOut: inRows([...THREE, "Codex · Work"]) };
const EXAMPLE: Part = { name: "example-vote", board: "council", layer: "Example decision", app: (page) => page.getByTestId("example-vote") };
const DIALOG: Part = { name: "add-member", board: "add-member", layer: "Add member dialog", app: dialog, anyOrder: true, leftOut: inDialog };

function served(snapshot: unknown): Served {
  return { pages: themedPages(references, ["council", "four-members", "add-member", "mobile-council", "mobile-add-member"]), answer: fromApi({ "GET /api/review-gate/settings": gateView(), ...fixture.api }), events: [snapshot] };
}

const test = base.extend<{ snapshot: unknown; guard: Guard }>({
  snapshot: [fixture.snapshot, { option: true }],
  guard: async ({ page, snapshot }, provide) => {
    const guard = await own(page, served(snapshot));
    await provide(guard);
    guard.check();
  },
});

test.use({ viewport: { width: WIDTH, height: 1260 }, deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fixture.now);
});

async function referenceShot(page: Page, guard: Guard, theme: Theme, { board, layer, leftOut = [] }: Part): Promise<Shot> {
  await page.goto(`${REFERENCE}/${board}-${theme}.html`);
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  const element = page.locator(`[data-pencil-name="${layer}"]`);
  await expect(element, `the ${theme} ${board} reference's ${layer} layer`).toHaveCount(1);
  for (const path of leftOut.flatMap(({ layers }) => layers)) {
    const names = path.split("/");
    const label = names.reduce<Locator>((within, name) => within.locator(`[data-pencil-name="${name}"]`), element);
    await expect(label, `the ${path} label to leave out`).toHaveCount(1);
    await label.evaluate((node) => (node.style.visibility = "hidden"));
  }
  return { png: await element.screenshot(SHOT), text: await lines(element) };
}

async function openCouncil(page: Page, guard: Guard, theme: Theme) {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.goto(`${appUrl()}/settings/council`);
  await expect(readiness(page)).toBeVisible();
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  expect((await council(page).boundingBox())?.width, "the width of the page's content").toBe(CONTENT);
}

async function openDialog(page: Page, guard: Guard, theme: Theme) {
  await openCouncil(page, guard, theme);
  await addCodex(page, guard);
}

async function addCodex(page: Page, guard: Guard) {
  await page.getByRole("button", { name: "Add member", exact: true }).click();
  await dialog(page).getByRole("combobox", { name: "Agent" }).selectOption({ label: "Codex" });
  await dialog(page).getByRole("combobox", { name: "Model on Codex" }).selectOption("gpt-5.4");
  await dialog(page).getByRole("combobox", { name: "Effort" }).selectOption("high");
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await settle(page, guard);
}

async function appShot(page: Page, { name, app, leftOut = [] }: Part): Promise<Shot> {
  const element = app(page);
  await expect(element, `the app's ${name}`).toHaveCount(1);
  for (const { app: part } of leftOut) {
    const labels = await part(page).all();
    expect(labels.length, `the app's labels to leave out of ${name}`).toBeGreaterThan(0);
    for (const label of labels)
      await label.evaluate((node) => {
        if (node instanceof HTMLSelectElement) node.selectedOptions[0].text = "";
        else (node as HTMLElement).style.visibility = "hidden";
      });
  }
  return { png: await element.screenshot(SHOT), text: await lines(element) };
}

async function compare(page: Page, theme: Theme, part: Part, reference: Shot) {
  const stem = `council-${theme}-${part.name}`;
  const file = snapshotOf(renders, `${stem}.png`, reference.png);
  const app = await appShot(page, part);
  await writeRenders(page, renders, stem, app.png, reference.png);
  expect(size(app.png), `the ${theme} ${part.name} size against its picture`).toBe(size(reference.png));
  await expect.soft(part.app(page), `the app's ${theme} ${part.name} against its picture`).toHaveScreenshot(file, { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS });
  const read = (text: string[]) => (part.anyOrder ? text.toSorted() : text);
  expect(read(app.text), `the ${theme} ${part.name} text, line by line`).toEqual(read(reference.text));
}

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: the page header, the members table and the example vote match the pictures`, async ({ page, guard }) => {
    const parts = [HEADER, READY, ROSTER, EXAMPLE];
    const shots: Shot[] = [];
    for (const part of parts) shots.push(await referenceShot(page, guard, theme, part));
    await openCouncil(page, guard, theme);
    for (const [at, part] of parts.entries()) await compare(page, theme, part, shots[at]);
  });

  test(`${theme}: the Add member dialog matches the picture`, async ({ page, guard }) => {
    const shot = await referenceShot(page, guard, theme, DIALOG);
    await openDialog(page, guard, theme);
    await compare(page, theme, DIALOG, shot);
  });

  test.describe("with four members", () => {
    test.use({ snapshot: fourMembers });

    test(`${theme}: the members table matches the picture`, async ({ page, guard }) => {
      const shot = await referenceShot(page, guard, theme, FOUR);
      await openCouncil(page, guard, theme);
      await compare(page, theme, FOUR, shot);
    });
  });
}

test.describe("on a phone", () => {
  const SLACK = 3;

  test.use({ viewport: { width: 390, height: 844 } });

  async function placed(scope: Locator, anchor: string): Promise<Record<string, { x: number; y: number }>> {
    return scope.evaluate((root, first) => {
      const found: [string, DOMRect][] = [];
      const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        const start = walk.currentNode;
        while (walk.currentNode.nextSibling?.nodeType === Node.TEXT_NODE) walk.nextNode();
        const range = document.createRange();
        range.setStartBefore(start);
        range.setEndAfter(walk.currentNode);
        const text = range.toString().trim().replace(/\s+/g, " ");
        if (!text || start.parentElement?.closest("option")) continue;
        found.push([text, range.getBoundingClientRect()]);
      }
      const from = found.find(([text]) => text === first)![1];
      const middle = (box: DOMRect) => box.top + box.height / 2;
      return Object.fromEntries(found.map(([text, box]) => [text, { x: box.left, y: middle(box) - middle(from) }]));
    }, anchor);
  }

  async function follows(page: Page, guard: Guard, board: string, anchor: string, texts: string[], open: () => Promise<Locator>) {
    await page.goto(`${REFERENCE}/${board}.html`);
    await settle(page, guard);
    const drawn = await placed(page.locator("body"), anchor);
    const app = await placed(await open(), anchor);
    for (const text of texts) {
      expect(drawn[text], `${text} in the picture`).toBeDefined();
      expect(app[text], `${text} in the app`).toBeDefined();
      expect.soft(Math.abs(app[text].x - drawn[text].x), `how far ${text} is from its place across: ${app[text].x} for ${drawn[text].x}`).toBeLessThanOrEqual(SLACK);
      expect.soft(Math.abs(app[text].y - drawn[text].y), `how far ${text} is from its place down: ${app[text].y} for ${drawn[text].y}`).toBeLessThanOrEqual(SLACK);
    }
  }

  const sideways = (page: Page) => page.evaluate(() => [...document.querySelectorAll(":not(nav)")].filter((node) => node.scrollWidth > node.clientWidth && ["auto", "scroll"].includes(getComputedStyle(node).overflowX)).length + Math.max(0, document.documentElement.scrollWidth - innerWidth));

  async function phone(page: Page, guard: Guard, theme: Theme) {
    await page.goto(`${appUrl()}/settings/council`);
    await page.evaluate((name) => localStorage.setItem("foundry.theme", name), theme);
    await page.reload();
    await expect(readiness(page)).toBeVisible();
    await page.addStyleTag({ content: TEST_CSS });
    await settle(page, guard);
  }

  for (const theme of ["dark", "light"] as const) {
    test(`${theme}: the page follows its picture with no sideways scroll`, async ({ page, guard }) => {
      const texts = [QUESTIONS, "3 members · 2 providers", "Each member votes on the same question.", "Voting members", "01", "02", "03", "Example vote", "Should the demo seed keep the original bill amounts?", "Director / #2384", "3 yes · 0 no", "All three members voted independently.", "Keep the bill amounts", "Raise the seeded funding to cover them."];
      await follows(page, guard, `mobile-council-${theme}`, "3 members · 2 providers", texts, async () => {
        await phone(page, guard, theme);
        return council(page);
      });
      expect(await sideways(page), "parts that scroll sideways").toBe(0);
      await page.screenshot({ path: path.join(renders, `phone-council-${theme}.png`), fullPage: true });
    });

    test(`${theme}: the Add member dialog follows its picture with no sideways scroll`, async ({ page, guard }) => {
      const texts = ["Add member", "This member votes on every question sent to Council.", "Effort", "Manage AI accounts", "Cancel"];
      await follows(page, guard, `mobile-add-member-${theme}`, "Add member", texts, async () => {
        await phone(page, guard, theme);
        await addCodex(page, guard);
        await dialog(page).getByTestId("runs-on").evaluate((line) => (line.style.display = "none"));
        return dialog(page);
      });
      await dialog(page).getByTestId("runs-on").evaluate((line) => (line.style.display = ""));
      await expect(dialog(page).getByTestId("runs-on"), "the line under the agent").toBeVisible();
      expect(await sideways(page), "parts that scroll sideways").toBe(0);
      await page.screenshot({ path: path.join(renders, `phone-add-member-${theme}.png`) });
    });
  }
});

test("an 8px shift of one selector is past the pixel limit", async ({ page, guard }) => {
  await openCouncil(page, guard, "dark");
  const before = await roster(page).screenshot(SHOT);
  await roster(page).getByRole("combobox", { name: "Model" }).evaluate((select) => ((select.parentElement as HTMLElement).style.transform = "translateX(8px)"));
  const after = await roster(page).screenshot(SHOT);
  expect((await diff(page, after, before)).count).toBeGreaterThan(MAX_DIFF_PIXELS);
});
