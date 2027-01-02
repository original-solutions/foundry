import { expect, type Locator, type Page } from "@playwright/test";
import { drawnProjects, longProjects, ownProjects, projectId } from "./settings-projects-fixture";
import { openReference, openSettings, settingsTest, themes } from "./settings-visual";

const test = settingsTest({ frames: [], ...drawnProjects });
const longTest = settingsTest({ frames: [], ...longProjects });
const ownTest = settingsTest({ frames: [], ...ownProjects });
const phoneTest = settingsTest({ frames: ["mobile-projects", "mobile-project"], ...drawnProjects });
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

interface Measured {
  texts: { name: string; left: number; right: number; middle: number }[];
  boxes: { left: number; top: number; width: number; height: number; radius: number }[];
  icons: { x: number; y: number }[];
}

const measured = (drawing: Locator, title: string): Promise<Measured> =>
  drawing.evaluate((root, title) => {
    const middle = (box: DOMRect) => box.top + box.height / 2;
    const all: [string, number, number, number][] = [];
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const words = node.textContent!.trim();
      if (!words || node.parentElement!.closest("option, .sr-only")) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      const box = range.getBoundingClientRect();
      if (box.width > 0) all.push([words, box.left, box.right, middle(box)]);
    }
    for (const select of root.querySelectorAll("select")) {
      const box = select.getBoundingClientRect();
      const [top, right, bottom, left] = (["paddingTop", "paddingRight", "paddingBottom", "paddingLeft"] as const).map((side) => parseFloat(getComputedStyle(select)[side])) as [number, number, number, number];
      all.push([select.selectedOptions[0]!.label, box.left + left, box.right - right, middle(box) + (top - bottom) / 2]);
    }
    all.sort((one, other) => one[3] - other[3] || one[1] - other[1]);
    const origin = all.find(([words]) => words === title)![3];
    const seen = new Map<string, number>();
    const nth = (words: string) => seen.set(words, (seen.get(words) ?? 0) + 1).get(words);
    const boxes = [...root.querySelectorAll("*")]
      .map((one) => ({ box: one.getBoundingClientRect(), radius: parseFloat(getComputedStyle(one).borderTopLeftRadius) }))
      .filter(({ box, radius }) => box.width > 300 && radius > 4)
      .map(({ box, radius }) => ({ left: box.left, top: box.top - origin, width: box.width, height: box.height, radius }));
    return {
      texts: all.map(([words, left, right, at]) => ({ name: `${words} ${nth(words)}`, left, right, middle: at - origin })),
      boxes: boxes.filter((one, index) => boxes.findIndex((other) => JSON.stringify(other) === JSON.stringify(one)) === index),
      icons: [...root.querySelectorAll("svg")]
        .map((one) => one.getBoundingClientRect())
        .filter((box) => box.width > 0)
        .map((box) => ({ x: box.left + box.width / 2, y: middle(box) - origin })),
    };
  }, title);

interface Phone {
  frame: string;
  title: string;
  address: string;
  ends: number;
  extras: (pane: Locator) => Locator[];
  undrawn: string[];
  unplaced: string[];
  words: Record<string, string>;
  edge: Record<string, "left" | "right" | "row">;
  links: { rows: string[]; fewer: number };
}

const LEFT_OUT = ["12:12 1"];
const PHONES: Phone[] = [
  {
    frame: "mobile-projects",
    title: "Projects",
    address: ADDRESSES.list,
    ends: 1390,
    extras: (pane) => [pane.getByText(/^Priority: /), pane.getByRole("button", { name: /^Create the config/ }).locator("../..")],
    undrawn: ["RE 1", "TL 1", "ME 1"],
    unplaced: ["Settings 1"],
    words: {
      "Add project + 1": "Add project 1",
      "Building the schema · 25 issues 1": "1 building · 2 ready 1",
      "Cannot read the GitHub repo. 1": "Can't read the GitHub repo 1",
      "Missing .dw/config.yml 1": ".dw/config.yml is missing 1",
    },
    edge: {
      "Add project + 1": "left",
      "tomkaczocha 1": "left",
      "Enabled 1": "right",
      "Normal 1": "right",
      "high 1": "right",
      "Building the schema · 25 issues 1": "left",
      "Cannot read the GitHub repo. 1": "left",
      "High 2": "row",
      "replymate 1": "row",
      "Idle · #97 waits on #73 1": "row",
      "tc-llm-bridge 1": "row",
      "Nothing ready 1": "row",
      "mesoprep 1": "row",
      "Missing .dw/config.yml 1": "row",
      "Stopped 2": "row",
    },
    links: { rows: [], fewer: 0 },
  },
  {
    frame: "mobile-project",
    title: "mypick",
    address: OPEN,
    ends: 930,
    extras: (pane) => [
      pane.getByText(/^Factory acts as /).locator(".."),
      pane.getByText("Council review", { exact: true }).locator("../../.."),
      pane.getByText("Build workflow", { exact: true }).locator(".."),
      pane.getByTestId("project-sections"),
    ],
    undrawn: ["Use default 1", "Override 2", "Override 3"],
    unplaced: ["All projects 1", "Enabled 1", "opus 1", "Run settings 1", "Factory config & Vims 1"],
    words: {
      "Inherited from All projects 2": "Enabled · Inherited from All projects 1",
      "Inherited from All projects 3": "opus · Inherited from All projects 1",
      "High · Inherited from All projects 1": "high · Inherited from All projects 1",
      "Override 2": "Override 4",
    },
    edge: { "Inherited from All projects 2": "left", "Inherited from All projects 3": "left", "High · Inherited from All projects 1": "left", "High 1": "right" },
    links: { rows: ["GitHub logins 1", "Factory defaults 1"], fewer: 2 },
  },
];

const LINK_ROW = 54;

const misplaced = (drawn: Measured, app: Measured, { ends, undrawn, unplaced, words, edge, links }: Phone) => {
  const wrong: string[] = [];
  const near = (name: string, actual: number, expected: number, by = 1) => {
    if (!(Math.abs(actual - expected) <= by)) wrong.push(`${name}: ${actual.toFixed(1)}, drawn ${expected.toFixed(1)}`);
  };
  const left = new Map(app.texts.map((text) => [text.name, text]));
  for (const text of drawn.texts.filter(({ name, middle }) => middle < ends && !LEFT_OUT.includes(name) && !unplaced.includes(name))) {
    const name = words[text.name] ?? text.name;
    const found = left.get(name);
    left.delete(name);
    if (!found) {
      wrong.push(`${text.name}: not in the app`);
      continue;
    }
    const sides = edge[text.name];
    near(`${text.name} middle`, found.middle, text.middle - (links.rows.includes(text.name) ? links.fewer * LINK_ROW : 0));
    if (sides !== "row" && sides !== "right") near(`${text.name} left`, found.left, text.left);
    if (sides !== "row" && sides !== "left") near(`${text.name} right`, found.right, text.right);
  }
  wrong.push(...[...left.keys()].filter((name) => !undrawn.includes(name)).map((name) => `${name}: not drawn`));

  const boxes = drawn.boxes.map((box, index) => (index === drawn.boxes.length - 1 ? { ...box, height: box.height - links.fewer * LINK_ROW } : box));
  if (app.boxes.length !== boxes.length) wrong.push(`${app.boxes.length} cards, drawn ${boxes.length}`);
  boxes.forEach((box, index) => {
    for (const side of ["left", "top", "width", "height", "radius"] as const) near(`card ${index + 1} ${side}`, app.boxes[index]?.[side] ?? NaN, box[side], 0.5);
  });

  const last = boxes.at(-1)!;
  for (const icon of drawn.icons.filter(({ y }) => y > 0 && y < last.top + last.height)) {
    if (!app.icons.some(({ x, y }) => Math.abs(x - icon.x) <= 1 && Math.abs(y - icon.y) <= 1)) wrong.push(`no icon at ${icon.x.toFixed(1)}, ${icon.y.toFixed(1)}`);
  }
  return wrong;
};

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

for (const theme of themes) {
  for (const phone of PHONES) {
    phoneTest(`390: the sizes and places of ${phone.frame} are the drawn ones, ${theme}`, async ({ page, guard }) => {
      await page.setViewportSize({ width: PHONE.width, height: 1600 });
      await openReference(page, guard, theme, phone.frame);
      const drawn = await measured(page.locator("body"), phone.title);
      const pane = await openSettings(page, guard, theme, phone.address);
      expect(await sideways(page)).toEqual([]);
      for (const extra of phone.extras(pane)) await extra.evaluate((one) => one.remove());
      expect(misplaced(drawn, await measured(pane, phone.title), phone)).toEqual([]);
    });
  }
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
