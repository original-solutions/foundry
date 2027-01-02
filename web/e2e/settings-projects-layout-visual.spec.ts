import { expect, type Locator, type Page } from "@playwright/test";
import { drawnProjects, longProjects, ownProjects, projectId } from "./settings-projects-fixture";
import { openSettings, settingsTest } from "./settings-visual";

const test = settingsTest({ frames: [], ...drawnProjects });
const longTest = settingsTest({ frames: [], ...longProjects });
const ownTest = settingsTest({ frames: [], ...ownProjects });
const PHONE = { width: 390, height: 844 };
const OPEN = `/settings/projects#project:${projectId("mypick")}`;
const ADDRESSES = { list: "/settings/projects", "open project": OPEN };

const CELL = "button[data-opens] > span, td, th";

const sideways = (page: Page) =>
  page.evaluate(() => {
    const content = document.querySelector("[data-testid=settings-content]")!;
    const scrolls = (one: Element) => one === document.documentElement || ["auto", "scroll"].includes(getComputedStyle(one).overflowX);
    return [document.documentElement, document.body, content, ...content.querySelectorAll("*")].filter((one) => one.scrollWidth > one.clientWidth && scrolls(one)).map((one) => `${one.tagName} ${one.className}`);
  });

const cells = (pane: Locator) =>
  pane.evaluate((content, CELL) => {
    const shown = (one: Element) => one.getClientRects().length > 0;
    const edges = (one: Element) => {
      const { left, right } = one.getBoundingClientRect();
      return [Math.round(left), Math.round(right)];
    };
    return [...new Set([...content.querySelectorAll(CELL)].filter(shown).map((one) => edges(one).join("–")))];
  }, CELL);

const spilled = (pane: Locator) =>
  pane.evaluate((content, CELL) => {
    const clip = (one: Element) => {
      let [left, right] = [-Infinity, Infinity];
      for (let up: Element | null = one; up && up !== content; up = up.parentElement) {
        if (getComputedStyle(up).overflowX === "visible") continue;
        const box = up.getBoundingClientRect();
        [left, right] = [Math.max(left, box.left), Math.min(right, box.right)];
      }
      return { left, right };
    };
    const wrong: string[] = [];
    for (const cell of content.querySelectorAll(CELL)) {
      const box = cell.getBoundingClientRect();
      if (box.width === 0) continue;
      const walker = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const parent = node.parentElement!;
        if (!node.textContent?.trim() || parent.closest("option, .sr-only") || parent.closest(CELL) !== cell) continue;
        const range = document.createRange();
        range.selectNodeContents(node);
        const { left, right } = clip(parent);
        for (const drawn of range.getClientRects()) if (Math.min(drawn.right, right) > box.right + 1 || Math.max(drawn.left, left) < box.left - 1) wrong.push(node.textContent);
      }
    }
    return wrong;
  }, CELL);

const widths = [1440, 1024];
const places = new Map<string, string[]>();

test.describe.configure({ mode: "serial" });

for (const width of widths) {
  for (const [name, address] of Object.entries(ADDRESSES)) {
    test(`${width}: the cells of the ${name} hold the drawn text`, async ({ page, guard }) => {
      await page.setViewportSize({ width, height: 1100 });
      const pane = await openSettings(page, guard, "light", address);
      const drawn = await cells(pane);
      expect(drawn.length).toBeGreaterThan(3);
      expect(await spilled(pane)).toEqual([]);
      expect(await sideways(page)).toEqual([]);
      places.set(`${width} ${name}`, drawn);
    });

    longTest(`${width}: longer text stays in the cells of the ${name}, and no column moves`, async ({ page, guard }) => {
      await page.setViewportSize({ width, height: 1100 });
      const pane = await openSettings(page, guard, "light", address);
      expect(await spilled(pane)).toEqual([]);
      expect(await sideways(page)).toEqual([]);
      expect(await cells(pane)).toEqual(places.get(`${width} ${name}`));
    });
  }
}

for (const [name, address] of Object.entries(ADDRESSES)) {
  longTest(`390: longer text in the ${name} scrolls nothing sideways`, async ({ page, guard }) => {
    await page.setViewportSize(PHONE);
    await openSettings(page, guard, "light", address);
    expect(await sideways(page)).toEqual([]);
  });
}

for (const width of [800, 900]) {
  for (const [name, address] of Object.entries(ADDRESSES)) {
    longTest(`${width}: longer text in the ${name} stays in its place and scrolls nothing sideways`, async ({ page, guard }) => {
      await page.setViewportSize({ width, height: 1100 });
      const pane = await openSettings(page, guard, "light", address);
      expect(await spilled(pane)).toEqual([]);
      expect(await sideways(page)).toEqual([]);
    });
  }

  test(`${width}: an open project has one way back to the list`, async ({ page, guard }) => {
    await page.setViewportSize({ width, height: 1100 });
    const pane = await openSettings(page, guard, "light", OPEN);
    const back = page.getByRole("button", { name: "All projects" }).filter({ visible: true });
    await expect(back).toHaveCount(1);
    await back.click();
    await expect(pane.getByRole("button", { name: "Edit MyPick" })).toBeVisible();
  });
}

ownTest("1440: an override with no column is cut before the project's name is", async ({ page, guard }) => {
  await page.setViewportSize({ width: 1440, height: 1100 });
  const pane = await openSettings(page, guard, "light", ADDRESSES.list);
  const cut = (text: Locator) => text.evaluate((one) => one.scrollWidth > one.clientWidth);
  expect(await cut(pane.getByText("GitHub login: tomkaczocha, Council review: Advises", { exact: true }).first())).toBe(true);
  const { text, box } = await pane.getByText("TC Supplier Portal v2", { exact: true }).evaluate((one) => {
    const range = document.createRange();
    range.selectNodeContents(one);
    return { text: range.getBoundingClientRect().width, box: one.getBoundingClientRect().width };
  });
  expect(box).toBeGreaterThanOrEqual(text - 0.01);
});

test("text typed in Factory config stays when the window crosses between the two layouts", async ({ page, guard }) => {
  await page.setViewportSize({ width: 1440, height: 1100 });
  const pane = await openSettings(page, guard, "light", OPEN);
  const config = pane.getByRole("textbox", { name: "Factory config" });
  await config.fill("typed: true");
  for (const width of [900, 390, 1440]) {
    await page.setViewportSize({ width, height: 1100 });
    await expect(config).toHaveValue("typed: true");
  }
});

test("the open menu and the new name typed in it stay when the window crosses between the two layouts", async ({ page, guard }) => {
  await page.setViewportSize({ width: 1440, height: 1100 });
  const pane = await openSettings(page, guard, "light", OPEN);
  await pane.getByRole("button", { name: /^More for / }).click();
  await page.getByRole("button", { name: /^Rename / }).click();
  const typed = page.getByRole("textbox", { name: /name/i });
  await typed.fill("a new name");
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 1100 });
    await expect(typed).toBeVisible();
    await expect(typed).toHaveValue("a new name");
  }
});
