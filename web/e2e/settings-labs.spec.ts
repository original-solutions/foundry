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
  factory: { ready: Waiting[] }[];
  api: Record<string, unknown>;
}

const url = (at: string) => `${process.env.FOUNDRY_E2E_URL}${at}`;

const BLOCKER = "Rates come from one table";
const FREED = "Invoices read the new rates";
const HELD = "The rates page prints";
const BUILDING = "A clearance's number and state live on its document";
const OTHER = "Old rates can be exported";
const SAMPLES = ["API reference access rules", "Publish the API reference", "Test guest access"];

function rates(): Board {
  const board = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;
  const [first] = board.factory[0].ready;
  const waiting = (issue: number, title: string, ...blockers: number[]): Waiting => ({ ...first, issue, title, ...(blockers.length > 0 && { reason: "ready", blocked_by: blockers.map((number) => ({ number })) }) });
  board.factory.forEach((status) => (status.ready = []));
  board.factory[0].ready = [waiting(3101, BLOCKER), waiting(3102, OTHER), waiting(3103, HELD, 3101, 3102), waiting(3104, FREED, 3101)];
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

        await page.getByRole("link", { name: "Open the board" }).click();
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
        await page.getByRole("link", { name: "Open the board" }).click();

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
      await page.getByRole("link", { name: "Open Up next" }).click();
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
      await page.getByRole("link", { name: "Open Up next" }).click();
      await expect(entry(page, BLOCKER)).toBeInViewport();
      await expect(entry(page, BLOCKER)).toContainText("unlocks 2");
      await expect(entry(page, BLOCKER).getByRole("list")).toHaveCount(0);
      await expect(labs).toHaveCount(0);
    });
  });
}
