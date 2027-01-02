import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator } from "@playwright/test";
import { compareSettings, leaveOut, MAX_DIFF_PIXELS, openReference, settingsTest, themes, type Comparison } from "./settings-visual";
import { THRESHOLD, type Api, type Snapshot } from "./visual";

const FRAME = "factory";
const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const test = settingsTest({ frames: [FRAME], ...fleet });

const again = (name: string, change: (page: Locator) => Promise<unknown>): Pick<Comparison, "frame" | "name" | "open" | "timeout"> => ({
  frame: FRAME,
  name,
  timeout: 2_000,
  open: async (page, guard, theme) => {
    const drawn = await openReference(page, guard, theme, FRAME);
    await change(page.locator("body"));
    return drawn;
  },
});

const layer = (body: Locator, name: string) => body.locator(`[data-pencil-name="${name}"]`);

test("the harness holds the threshold and the limit of the other pixel tests", () => {
  const workflow = readFileSync(path.join(import.meta.dirname, "workflow-visual.spec.ts"), "utf8");
  expect(THRESHOLD).toBe(0.1);
  expect(workflow).toContain(`const MAX_DIFF_PIXELS = ${MAX_DIFF_PIXELS};`);
});

test.describe("the layers to leave out", () => {
  const named = (name: string, inside: string) => `<div data-pencil-name="${name}">${inside}</div>`;

  test("a button and the words in it share a name, and the button is the one that goes", async ({ page }) => {
    await page.setContent(named("Page", named("Open", named("Open", "Open")) + named("Close", "Close")));
    expect(await leaveOut(page, { remove: ["Open"] })).toEqual([]);
    await expect(page.locator("body")).toHaveText("Close");
    await expect(page.locator('[data-pencil-name="Open"]')).toHaveCount(0);
  });

  test("a row that shares its name with its neighbours goes by a layer inside it", async ({ page }) => {
    await page.setContent(named("Grid", named("Row", named("First", "First")) + named("Row", named("Second", "Second"))));
    expect(await leaveOut(page, { remove: ["Second/.."] })).toEqual([]);
    await expect(page.locator("body")).toHaveText("First");
    await expect(page.locator('[data-pencil-name="Row"]')).toHaveCount(1);
  });

  test("two layers of one name side by side are still refused", async ({ page }) => {
    await page.setContent(named("Row", "First") + named("Row", "Second"));
    expect(await leaveOut(page, { remove: ["Row"] })).toEqual(["Row: 2"]);
  });
});

for (const theme of themes) {
  test.describe(theme, () => {
    test("a reference compared with itself passes", async ({ page, guard }) => {
      await compareSettings(page, guard, { theme, ...again("itself", async () => undefined) });
    });

    test("the same reference with one box moved by 2px fails on its pixels", async ({ page, guard }) => {
      const moved = again("moved", (body) => layer(body, "Claiming switch").evaluate((box) => ((box as HTMLElement).style.transform = "translateX(2px)")));
      await expect(compareSettings(page, guard, { theme, ...moved })).rejects.toThrow(/pixels .*are different/);
    });

    test("the same reference with one word changed fails on its text", async ({ page, guard }) => {
      const reworded = again("reworded", (body) => body.locator('[data-pencil-name="Claiming state"]').evaluate((line) => (line.textContent = "Off")));
      await expect(compareSettings(page, guard, { theme, ...reworded })).rejects.toThrow(/page's text against the factory frame/);
    });

    test("a layer to remove that the reference does not hold exactly once fails", async ({ page, guard }) => {
      const itself = again("removed", async () => undefined);
      const without = (reference: Comparison["reference"]) => compareSettings(page, guard, { theme, ...itself, reference });
      await expect(without({ remove: ["No such layer"] })).rejects.toThrow(/No such layer: 0/);
      await expect(without({ remove: ["Nav Sub"] })).rejects.toThrow(/Nav Sub: 8/);
      await expect(without({ blank: ["No such layer"] })).rejects.toThrow(/No such layer: 0/);
      await expect(without({ blank: ["Nav Sub#1 of 9"] })).rejects.toThrow(/Nav Sub#1 of 9: 8/);
    });

    test("a number picks one of several layers that share a name", async ({ page, guard }) => {
      const drawn = await openReference(page, guard, theme, FRAME);
      const layers = page.locator('[data-pencil-name="Nav Sub"]');
      await expect(layers).toHaveCount(8);
      const words = await layers.allTextContents();
      expect(await leaveOut(page, { remove: ["Nav Sub#2 of 8"] })).toEqual([]);
      expect(await layers.allTextContents()).toEqual(words.filter((_, at) => at !== 1));
      await expect(drawn).toBeVisible();
    });

    test("a box and the text inside it that share one layer name are left out as one layer", async ({ page, guard }) => {
      const both = (body: Locator) => body.evaluate((root) => [...root.querySelectorAll('[data-pencil-name="Claiming switch"]')].forEach((box) => box.firstElementChild?.setAttribute("data-pencil-name", "Claiming switch")));
      await openReference(page, guard, theme, FRAME);
      const body = page.locator("body");
      await both(body);
      await expect(layer(body, "Claiming switch")).toHaveCount(2);
      expect(await leaveOut(page, { remove: ["Claiming switch"] })).toEqual([]);
      await expect(layer(body, "Claiming switch")).toHaveCount(0);
    });

    test.describe("a layer compared without its colours", () => {
      const switched = (change: (box: HTMLElement) => void) => ({
        ...again("uncoloured", (body) => layer(body, "Claiming switch").evaluate(change)),
        theme,
        reference: { uncolour: ["Claiming switch"] },
        app: (pane: Locator) => ({ uncolour: [layer(pane.page().locator("body"), "Claiming switch")] }),
      });
      const recolour = (box: HTMLElement) => (box.style.backgroundColor = "#FF0000");

      test("passes in another colour, which fails without it", async ({ page, guard }) => {
        await compareSettings(page, guard, switched(recolour));
        await expect(compareSettings(page, guard, { ...switched(recolour), reference: {}, app: undefined })).rejects.toThrow(/pixels .*are different/);
      });

      test("still fails when it is moved by 2px", async ({ page, guard }) => {
        await expect(compareSettings(page, guard, switched((box) => (box.style.transform = "translateX(2px)")))).rejects.toThrow(/pixels .*are different/);
      });

      test("still fails when its words change", async ({ page, guard }) => {
        const words = { uncolour: ["Claiming state"] };
        const reworded = again("uncoloured-words", (body) => layer(body, "Claiming state").evaluate((line) => (line.textContent = "Off")));
        await expect(compareSettings(page, guard, { theme, ...reworded, reference: words, app: (pane) => ({ uncolour: [layer(pane.page().locator("body"), "Claiming state")] }) })).rejects.toThrow(/page's text against the factory frame/);
      });

      test("is refused when the reference does not hold it exactly once", async ({ page, guard }) => {
        await expect(compareSettings(page, guard, { theme, ...again("uncoloured-missing", async () => undefined), reference: { uncolour: ["No such layer"] } })).rejects.toThrow(/No such layer: 0/);
      });
    });

    test("a page larger than the window is compared in a window its pane fills", async ({ page, guard }) => {
      await compareSettings(page, guard, {
        theme,
        frame: FRAME,
        name: "sized",
        open: async (page, guard, theme) => {
          const drawn = await openReference(page, guard, theme, FRAME);
          await page.setViewportSize({ width: 1300, height: 800 });
          await drawn.evaluate((element) => {
            const sized = element as HTMLElement;
            sized.style.width = "calc(100vw - 260px)";
            sized.style.height = "calc(100vh - 57px)";
          });
          return drawn;
        },
      });
      expect(page.viewportSize()).toEqual({ width: 1440, height: 1024 });
    });
  });
}
