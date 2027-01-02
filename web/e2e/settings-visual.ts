/// <reference lib="dom" />
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { gateView } from "../src/review-gate-fixtures";
import { appUrl, fromApi, own, REFERENCE, settle, SHOT, size, snapshotOf, TEST_CSS, themedPages, THRESHOLD, writeRenders, type Api, type Guard, type Snapshot } from "./visual";

export type Theme = "light" | "dark";

export const themes: Theme[] = ["light", "dark"];

export const MAX_DIFF_PIXELS = 100;

const SETTINGS_DESIGN = path.resolve(import.meta.dirname, "../../docs/specs/settings-design");
const renders = path.resolve(import.meta.dirname, "../test-results/settings-visual");
const WINDOW = { width: 1440, height: 1024 };
const UNCOLOURED = "data-uncoloured";
const STYLE = `${TEST_CSS}
[${UNCOLOURED}] { background-color: #ccc !important }
[${UNCOLOURED}], [${UNCOLOURED}] * { color: #000 !important }`;

interface Leave<Part> {
  remove?: Part[];
  blank?: Part[];
  unlabel?: Part[];
  unfill?: Part[];
  uncolour?: Part[];
}

export interface Comparison {
  theme: Theme;
  frame: string;
  open: string | ((page: Page, guard: Guard, theme: Theme) => Promise<Locator>);
  name?: string;
  layer?: string;
  height?: number;
  covers?: boolean;
  reference?: Leave<string>;
  app?: (pane: Locator) => Leave<Locator>;
  hover?: (pane: Locator) => Locator;
  timeout?: number;
}

export function settingsTest({ frames, api: drawnApi, snapshot: drawnSnapshot, events = [], now, references = SETTINGS_DESIGN }: { frames: string[]; api: Api; snapshot: Snapshot; events?: unknown[]; now: number; references?: string }) {
  const test = base.extend<{ api: Api; snapshot: Snapshot; guard: Guard }>({
    api: [drawnApi, { option: true }],
    snapshot: [drawnSnapshot, { option: true }],
    guard: async ({ page, api, snapshot }, provide) => {
      const guard = await own(page, { pages: themedPages(references, frames), answer: fromApi({ "GET /api/review-gate/settings": gateView(), ...api }), events: [snapshot, ...events] });
      await provide(guard);
      guard.check();
    },
  });
  test.use({ deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU", viewport: WINDOW });
  test.beforeEach(async ({ page }) => {
    await page.clock.setFixedTime(now);
  });
  return test;
}

export async function openSettings(page: Page, guard: Guard, theme: Theme, address: string): Promise<Locator> {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.goto(`${appUrl()}${address}`);
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.addStyleTag({ content: STYLE });
  await settle(page, guard);
  return page.getByTestId("settings-content");
}

export async function openReference(page: Page, guard: Guard, theme: Theme, frame: string, layer = "Page"): Promise<Locator> {
  await page.goto(`${REFERENCE}/${frame}-${theme}.html`);
  await page.addStyleTag({ content: STYLE });
  const found = page.locator(`[data-pencil-name="${layer}"]`);
  await expect(found, `the ${theme} ${frame} reference's ${layer} layer`).toHaveCount(1);
  await settle(page, guard);
  return found;
}

export function leaveOut(page: Page, { remove = [], blank = [], unlabel = [], unfill = [], uncolour = [] }: Leave<string>): Promise<string[]> {
  return page.evaluate(
    ({ remove, blank, unlabel, unfill, uncolour, mark }) => {
      const wrong: string[] = [];
      const find = (path: string) => {
        const [, layers = path, nth = "1", count = "1"] = /^(.*)#(\d+) of (\d+)$/.exec(path) ?? [];
        const names = layers.split(/(?<! )\/(?! )/);
        const up = names.at(-1) === "..";
        const matches = [
          ...document.querySelectorAll<HTMLElement>(
            (up ? names.slice(0, -1) : names)
              .map((name) => `:is([data-pencil-name="${name}"],[data-icon-name="${name}"])`)
              .join(" "),
          ),
        ];
        const outermost = matches.filter((layer) => !matches.some((other) => other !== layer && other.contains(layer)));
        const found = up ? outermost.flatMap((layer) => layer.parentElement ?? []) : outermost;
        if (found.length !== Number(count)) wrong.push(`${path}: ${found.length}`);
        return found.length === Number(count) ? found[Number(nth) - 1] : undefined;
      };
      const removed = remove.map(find);
      const blanked = blank.map(find);
      const unlabelled = unlabel.map(find);
      const unfilled = unfill.map(find);
      const uncoloured = uncolour.map(find);
      for (const layer of removed) layer?.remove();
      for (const layer of blanked) layer?.style.setProperty("visibility", "hidden", "important");
      for (const layer of unlabelled) layer?.style.setProperty("color", "transparent", "important");
      for (const layer of unfilled) layer?.style.setProperty("background", "none", "important");
      for (const layer of uncoloured) layer?.setAttribute(mark, "");
      return wrong;
    },
    { remove, blank, unlabel, unfill, uncolour, mark: UNCOLOURED },
  );
}

async function leaveOutOfApp({ remove = [], blank = [], unlabel = [], unfill = [], uncolour = [] }: Leave<Locator>) {
  for (const part of [...remove, ...blank, ...unlabel, ...unfill, ...uncolour]) await expect(part, "a part of the app the test leaves out").toHaveCount(1);
  for (const part of blank) await part.evaluate((element) => (element as HTMLElement).style.setProperty("visibility", "hidden", "important"));
  for (const part of unlabel) await part.evaluate((element) => (element as HTMLElement).style.setProperty("color", "transparent", "important"));
  for (const part of unfill) await part.evaluate((element) => (element as HTMLElement).style.setProperty("background", "none", "important"));
  for (const part of remove) await part.evaluate((element) => (element as HTMLElement).style.setProperty("display", "none", "important"));
  for (const part of uncolour) await part.evaluate((element, mark) => element.setAttribute(mark, ""), UNCOLOURED);
}

export function shownLines(region: Locator, covers = false): Promise<string[]> {
  return region.evaluate((element, covers) => {
    const frame = element.getBoundingClientRect();
    const blocks = new Map<Element, string>();
    const within = (box: DOMRect) => {
      const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
      return box.width > 0 && box.height > 0 && x >= frame.left && x <= frame.right && y >= frame.top && y <= frame.bottom;
    };
    const onlyRead = (node: Element | null): boolean => {
      for (let at = node; at; at = at.parentElement) {
        const box = at.getBoundingClientRect();
        if (getComputedStyle(at).overflow !== "visible" && box.width <= 1 && box.height <= 1) return true;
      }
      return false;
    };
    const shown = (node: Element) => node.checkVisibility({ visibilityProperty: true, opacityProperty: true }) && getComputedStyle(node).color !== "rgba(0, 0, 0, 0)" && !onlyRead(node);
    const add = (parent: Element, text: string) => {
      let block = parent;
      while (block.parentElement && getComputedStyle(block).display === "inline") block = block.parentElement;
      blocks.set(block, (blocks.get(block) ?? "") + text);
    };
    const walker = document.createTreeWalker(covers ? element : document.body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (node instanceof HTMLInputElement || node instanceof HTMLTextAreaElement || node instanceof HTMLSelectElement) {
        if (["checkbox", "radio", "hidden", "range"].includes(node.type) || !within(node.getBoundingClientRect()) || !shown(node)) continue;
        blocks.set(node, node instanceof HTMLSelectElement ? (node.selectedOptions[0]?.text ?? "") : node.value || node.placeholder);
      } else if (node instanceof Text && node.parentElement && !node.parentElement.closest("select, textarea, script, style")) {
        const range = document.createRange();
        range.selectNodeContents(node);
        if (within(range.getBoundingClientRect()) && shown(node.parentElement)) add(node.parentElement, getComputedStyle(node.parentElement).textTransform === "uppercase" ? node.data.toUpperCase() : node.data);
      }
    }
    return [...blocks.values()]
      .map((line) => line.replace(/\s+/g, " ").trim())
      .filter((line) => line !== "")
      .sort();
  }, covers);
}

export async function fitWindow(page: Page, pane: Locator, wanted: { width: number; height: number }) {
  for (let tries = 0; tries < 3; tries++) {
    const box = (await pane.boundingBox())!;
    const [wider, taller] = [Math.round(wanted.width - box.width), Math.round(wanted.height - box.height)];
    if (wider === 0 && taller === 0) return;
    const window = page.viewportSize()!;
    await page.setViewportSize({ width: window.width + wider, height: window.height + taller });
  }
}

export async function compareSettings(page: Page, guard: Guard, { theme, frame, open, name = frame, layer = "Page", height, covers, reference = {}, app, hover, timeout }: Comparison) {
  await page.setViewportSize(WINDOW);
  const drawn = await openReference(page, guard, theme, frame, layer);
  expect(await leaveOut(page, reference), "the layers the reference does not hold exactly once").toEqual([]);
  if (height !== undefined) await drawn.evaluate((element, px) => (element as HTMLElement).style.setProperty("height", `${px}px`), height);
  const expected = { png: await drawn.screenshot(SHOT), text: await shownLines(drawn, covers), box: (await drawn.boundingBox())! };

  const pane = typeof open === "string" ? await openSettings(page, guard, theme, open) : await open(page, guard, theme);
  await expect(pane, "the part of the app to compare").toHaveCount(1);
  await fitWindow(page, pane, expected.box);
  await leaveOutOfApp(app?.(pane) ?? {});
  await settle(page, guard);
  await hover?.(pane).hover();

  const stem = `${name}-${theme}`;
  snapshotOf(renders, `${stem}.png`, expected.png);
  const actual = await pane.screenshot(SHOT);
  await base.step("write the renders", () => writeRenders(page, renders, stem, actual, expected.png));
  expect(size(actual), `the ${theme} page's size against the ${frame} frame`).toBe(size(expected.png));

  const failures: string[] = [];
  const collect = async (check: () => Promise<void>) => {
    try {
      await check();
    } catch (error) {
      failures.push((error as Error).message);
    }
  };
  await collect(() => expect(pane, `the ${theme} page against the ${frame} frame`).toHaveScreenshot(`${stem}.png`, { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS, ...(timeout !== undefined && { timeout }) }));
  await collect(async () => expect(await shownLines(pane, covers), `the ${theme} page's text against the ${frame} frame`).toEqual(expected.text));
  if (failures.length > 0) throw new Error(failures.join("\n\n"));
}
