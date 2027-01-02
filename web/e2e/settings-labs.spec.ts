import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type BrowserContext, type Locator, type Page } from "@playwright/test";

interface Waiting {
  issue: number;
  title: string;
  blocked_by?: { number: number }[];
  [key: string]: unknown;
}

interface Board {
  now: number;
  snapshot: { protocol: number; records: unknown[] };
  factory: { ready: Waiting[]; runs?: { run: string; step: string }[] }[];
  api: Record<string, unknown>;
}

const url = (at: string) => `${process.env.FOUNDRY_E2E_URL}${at}`;

const BLOCKER = "Rates come from one table";
const FREED = "Invoices read the new rates";
const HELD = "The rates page prints";
const BUILDING = "A clearance's number and state live on its document";
const OTHER = "Old rates can be exported";
const SAMPLES = ["API reference access rules", "Publish the API reference", "Test guest access"];

const openBoard = (page: Page, experiment = "What this unlocks") => page.getByRole("region", { name: experiment }).getByRole("link", { name: "Open the board" });

function rates(): Board {
  const board = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;
  const [first] = board.factory[0].ready;
  const waiting = (issue: number, title: string, ...blockers: number[]): Waiting => ({ ...first, issue, title, ...(blockers.length > 0 && { reason: "ready", blocked_by: blockers.map((number) => ({ number })) }) });
  board.factory.forEach((status) => (status.ready = []));
  board.factory[0].ready = [waiting(3101, BLOCKER), waiting(3102, OTHER), waiting(3103, HELD, 3101, 3102), waiting(3104, FREED, 3101)];
  return board;
}

const RUNNING = "Searching Claims narrows the list by bill number";
const RUNNING_ISSUE = 2403;
const LATER = "The list of saved searches keeps the order each person gave it in every browser";
const SOON = "Saved searches open from the Claims page";
const ABSENT = 3999;
const GATED = "Demo reseed shows BIL-2026-00374 on the Late tab";
const GATED_ISSUE = 2404;

function running(): Board {
  const board = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;
  const [first] = board.factory[0].ready;
  const waiting = (issue: number, title: string, ...blockers: number[]): Waiting => ({ ...first, issue, title, reason: "ready", blocked_by: blockers.map((number) => ({ number })) });
  board.factory.forEach((status) => (status.ready = []));
  board.factory.slice(1).forEach((status) => (status.runs = []));
  board.factory[0].ready = [{ ...first, issue: 3201, title: OTHER }, waiting(3202, LATER, RUNNING_ISSUE, ABSENT), waiting(3203, SOON, RUNNING_ISSUE)];
  return board;
}

async function serve(page: Page, board: Board) {
  const app = new URL(url("/"));
  const asked: string[] = [];
  await page.route("**/*", (route) => (new URL(route.request().url()).origin === app.origin ? route.continue() : route.abort("blockedbyclient")));
  await page.route("**/api/**", (route) => {
    const key = `${route.request().method()} ${new URL(route.request().url()).pathname}`;
    asked.push(key);
    return key in board.api ? route.fulfill({ status: 200, json: board.api[key] }) : route.abort("blockedbyclient");
  });
  const { protocol } = board.snapshot;
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const at = new URL(ws.url());
      if (at.host !== app.host || at.pathname !== "/api/events") return void ws.close({ code: 1000, reason: "exited" });
      ws.onMessage(() => {});
      ws.send(JSON.stringify(board.snapshot));
      for (const status of board.factory) ws.send(JSON.stringify({ type: "factory_status", protocol, status }));
    },
  );
  await page.clock.setFixedTime(board.now);
  return asked;
}

const picture = (what: Locator | Page, name: string) => what.screenshot({ path: test.info().outputPath(`${name}.png`) });

const upNext = (page: Page) => page.getByRole("region", { name: "Up next", exact: true });
const entry = (page: Page, title: string) => upNext(page).getByRole("article", { name: title, exact: true });
const names = (page: Page, title: string) => entry(page, title).getByRole("list", { name: /^Unlocked by/ }).getByRole("listitem");
const experiment = (page: Page) => page.getByRole("switch", { name: "What this unlocks" });

async function namesShown(page: Page) {
  await expect(names(page, BLOCKER)).toHaveText([`#3104${FREED}`, `#3103${HELD}still after #3102`]);
  await expect(names(page, OTHER)).toHaveText([`#3103${HELD}still after #3101`]);
  for (const sample of SAMPLES) await expect(page.getByText(sample)).toHaveCount(0);
}

const sideways = (page: Page) =>
  page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("main, main *, html, body")]
      .filter((e) => !e.closest("nav") && e.scrollWidth > e.clientWidth + 1 && ["auto", "scroll", "visible"].includes(getComputedStyle(e).overflowX) && e.clientWidth > 0)
      .map((e) => `${e.tagName} ${e.className}`),
  );

const building = (page: Page) => page.getByRole("region", { name: "Building", exact: true });
const runner = (page: Page) => building(page).getByRole("article", { name: RUNNING, exact: true });
const unlocked = (page: Page) => runner(page).getByRole("list", { name: `Unlocked by #${RUNNING_ISSUE}` });
const toStage = (page: Page, name: RegExp) => page.getByRole("navigation", { name: "Stages" }).getByRole("button", { name }).click();

async function runnerNames(page: Page) {
  await expect(runner(page)).toBeInViewport();
  await expect(runner(page).getByText("unlocks 2", { exact: true })).toBeVisible();
  await expect(unlocked(page).getByRole("listitem")).toHaveText([`#3203${SOON}`, `#3202${LATER}still after #${ABSENT}`]);
}

async function runnerBare(page: Page) {
  await expect(runner(page)).toBeInViewport();
  await expect(runner(page).getByText(/^unlocks/)).toHaveCount(0);
  await expect(page.getByRole("list", { name: /^Unlocked by/ })).toHaveCount(0);
}

const spills = (card: Locator) =>
  card.evaluate((root) =>
    [root, ...root.querySelectorAll("*")]
      .filter((e) => e.clientWidth > 0 && e.scrollWidth > e.clientWidth + 1 && getComputedStyle(e).overflowX !== "hidden" && getComputedStyle(e).display !== "inline")
      .map((e) => `${e.tagName} ${e.getAttribute("class")}`),
  );

const overlaps = (card: Locator) =>
  card.evaluate((root) => {
    const edge = root.getBoundingClientRect();
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const seen: { node: Node; text: string; box: DOMRect }[] = [];
    const wrong: string[] = [];
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const text = node.textContent?.trim() ?? "";
      const holder = node.parentElement;
      if (text === "" || !holder || holder.closest(".sr-only") || !holder.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      const clip = getComputedStyle(holder).overflowX === "hidden" ? holder.getBoundingClientRect() : edge;
      for (const drawn of range.getClientRects()) {
        const left = clip === edge ? drawn.left : Math.max(drawn.left, clip.left);
        const right = clip === edge ? drawn.right : Math.min(drawn.right, clip.right);
        const box = new DOMRect(left, drawn.top, Math.max(right - left, 0), drawn.height);
        if (box.width < 1 || box.height < 1) continue;
        if (box.left < edge.left || box.right > edge.right + 0.5) wrong.push(`${text} leaves the card`);
        for (const other of seen) {
          const across = Math.min(box.right, other.box.right) - Math.max(box.left, other.box.left);
          const down = Math.min(box.bottom, other.box.bottom) - Math.max(box.top, other.box.top);
          if (other.node !== node && across > 1 && down > 3) wrong.push(`${text} over ${other.text}`);
        }
        seen.push({ node, text, box });
      }
    }
    return wrong;
  });

const LOOKS = [
  { name: "wide", viewport: { width: 1440, height: 1100 }, colorScheme: "dark" },
  { name: "light", viewport: { width: 1440, height: 1100 }, colorScheme: "light" },
  { name: "phone", viewport: { width: 390, height: 844 }, colorScheme: "dark" },
  { name: "light phone", viewport: { width: 390, height: 844 }, colorScheme: "light" },
] as const;

for (const { name, viewport, colorScheme } of LOOKS) {
  test.describe(name, () => {
    test.use({ viewport, colorScheme });
    const phone = viewport.width < 768;

    if (!phone) {
      test("Click away to close turns on with no reload, and then a click on empty space closes the peek", async ({ page }) => {
        await serve(page, rates());
        await page.goto(url("/settings/labs"));
        const clickAway = page.getByRole("switch", { name: "Click away to close" });
        await expect(clickAway).not.toBeChecked();
        await clickAway.scrollIntoViewIfNeeded();
        await picture(page, "1-off");
        const loads: string[] = [];
        page.on("load", () => loads.push(page.url()));

        await openBoard(page, "Click away to close").click();
        const peek = page.getByRole("complementary", { name: `Peek at ${BUILDING}` });
        const card = page.getByRole("article", { name: BUILDING, exact: true });
        await card.click();
        await expect(peek).toBeVisible();
        const column = (await upNext(page).boundingBox())!;
        const space = { x: column.x + column.width / 2, y: 900 };
        await page.mouse.click(space.x, space.y);
        await expect(peek).toBeVisible();

        await page.keyboard.press("ControlOrMeta+k");
        await page.getByRole("combobox").fill("click away");
        await page.getByRole("option", { name: /Click away to close/ }).click();
        await expect(page).toHaveURL(url("/settings/labs#clickAway"));
        await expect(clickAway).toBeFocused();
        await page.keyboard.press("Space");
        await expect(clickAway).toBeChecked();
        await expect(page.getByText("1 of 2 enabled")).toBeVisible();
        await picture(page, "2-on");
        await openBoard(page, "Click away to close").click();

        await card.click();
        await expect(peek).toBeVisible();
        const words = (await peek.getByText(BUILDING).first().boundingBox())!;
        await page.mouse.move(words.x + words.width - 4, words.y + words.height / 2);
        await page.mouse.down();
        await page.mouse.move(words.x + 10, words.y + words.height / 2, { steps: 4 });
        await page.mouse.move(space.x, space.y, { steps: 8 });
        await page.mouse.up();
        expect(await page.evaluate(() => getSelection()?.toString().length)).toBeGreaterThan(3);
        await expect(peek).toBeVisible();
        await picture(page, "3-selected");

        await page.mouse.click(space.x, space.y, { button: "right" });
        await expect(peek).toBeVisible();
        await page.mouse.click(space.x, space.y);
        await expect(peek).toHaveCount(0);
        await expect(card).toHaveAttribute("aria-current", "true");
        await expect(card).not.toBeFocused();
        await picture(page, "4-closed");
        await page.keyboard.press("Space");
        await expect(peek).toBeVisible();
        expect(loads).toEqual([]);
      });
    }

    test("the switch in Labs names what each blocker unlocks in Up next, in this browser only", async ({ page, browser }) => {
      await serve(page, rates());
      await page.goto(url("/"));
      if (phone) await page.getByRole("navigation", { name: "Stages" }).getByRole("button", { name: /^Up next/ }).click();
      await expect(entry(page, BLOCKER)).toContainText("unlocks 2");
      await expect(upNext(page).getByText(FREED)).toHaveCount(0);
      await expect(upNext(page).getByText(HELD)).toHaveCount(0);
      await expect(page.getByRole("link", { name: "Labs settings" })).toHaveCount(0);

      await page.goto(url("/settings/labs"));
      await expect(page.getByText("0 of 2 enabled")).toBeVisible();
      await expect(page.getByText("After #2411", { exact: true })).toBeVisible({ visible: !phone });
      await expect(page.getByText("When #2411 finishes", { exact: true })).toBeVisible({ visible: phone });
      expect(await sideways(page)).toEqual([]);
      await picture(page, "1-off");

      await experiment(page).check();
      await expect(page.getByText("1 of 2 enabled")).toBeVisible();
      expect(await page.evaluate(() => localStorage.getItem("foundry.labs"))).toBe('{"unlocks":true}');
      await picture(page, "2-on");
      await openBoard(page).click();
      await expect(page).toHaveURL(url("/"));
      await expect(entry(page, BLOCKER)).toBeInViewport();
      await namesShown(page);
      await picture(page, "3-names");

      await names(page, BLOCKER).first().getByText(FREED).click();
      await expect(entry(page, BLOCKER)).not.toHaveAttribute("aria-current", "true");
      await expect(page).toHaveURL(url("/"));

      await page.reload();
      await namesShown(page);

      const other: BrowserContext = await browser.newContext({ viewport, colorScheme });
      const second = await other.newPage();
      await serve(second, rates());
      await second.goto(url("/"));
      if (phone) await second.getByRole("navigation", { name: "Stages" }).getByRole("button", { name: /^Up next/ }).click();
      await expect(entry(second, BLOCKER)).toContainText("unlocks 2");
      await expect(entry(second, BLOCKER).getByRole("list")).toHaveCount(0);
      await expect(upNext(second).getByText(FREED)).toHaveCount(0);
      await other.close();

      const labs = page.getByRole("link", { name: "Labs settings" });
      if (phone) await page.getByRole("navigation", { name: "Stages" }).getByRole("button", { name: /^Up next/ }).click();
      await labs.click();
      await expect(page).toHaveURL(url("/settings/labs"));
      await experiment(page).uncheck();
      await openBoard(page).click();
      await expect(entry(page, BLOCKER)).toBeInViewport();
      await expect(entry(page, BLOCKER)).toContainText("unlocks 2");
      await expect(entry(page, BLOCKER).getByRole("list")).toHaveCount(0);
      await expect(labs).toHaveCount(0);
    });

    test("the switch names what a running issue unlocks on its Building card, and Labs opens that column", async ({ page }) => {
      await serve(page, running());
      await page.goto(url("/"));
      if (phone) await toStage(page, /^Building/);
      await runnerBare(page);

      await page.goto(url("/settings/labs"));
      await expect(page.getByText("Turn on to see the issue names below each blocker on the board.")).toBeVisible();
      await experiment(page).check();
      await expect(page.getByText(`Open the board to see the issues under #${RUNNING_ISSUE}.`)).toBeVisible();
      await openBoard(page).click();
      await expect(page).toHaveURL(url("/"));
      await runnerNames(page);
      expect(await overlaps(runner(page))).toEqual([]);
      expect(await spills(runner(page))).toEqual([]);
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
      await picture(page, "building-names");

      await unlocked(page).getByText(SOON).click();
      await expect(runner(page)).not.toHaveAttribute("aria-current", "true");
      await expect(page).toHaveURL(url("/"));

      await page.goto(url("/settings/labs"));
      await experiment(page).uncheck();
      await page.goto(url("/"));
      if (phone) await toStage(page, /^Building/);
      await runnerBare(page);
    });
  });
}

for (const colorScheme of ["dark", "light"] as const) {
  test.describe(`the narrowest desktop columns, ${colorScheme}`, () => {
    test.use({ viewport: { width: 768, height: 1000 }, colorScheme });

    test("hold a card with the pill and long names with no overlap and no sideways scroll", async ({ page }) => {
      const board = running();
      board.factory[0].ready.push({ ...board.factory[0].ready[1], issue: 3204, blocked_by: [{ number: GATED_ISSUE }] });
      await serve(page, board);
      await page.goto(url("/settings/labs"));
      await experiment(page).check();
      await openBoard(page).click();
      await runnerNames(page);
      expect(await overlaps(runner(page))).toEqual([]);
      expect(await spills(runner(page))).toEqual([]);
      const gated = page.getByRole("region", { name: "Gate", exact: true }).getByRole("article", { name: GATED, exact: true });
      await expect(gated.getByText("unlocks 1", { exact: true })).toBeVisible();
      await expect(gated.getByRole("link", { name: /^PR / })).toBeVisible();
      expect(await overlaps(gated)).toEqual([]);
      expect(await spills(gated)).toEqual([]);
      await picture(page, "narrow");
      await picture(runner(page), "narrow-card");
    });
  });
}
