import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator } from "@playwright/test";
import { REVIEW_PERSONAS_SINCE } from "../src/generated/limits";
import { gateView } from "../src/review-gate-fixtures";
import { compareSettings, openSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & { settings: { machines: { id: string }[] } };
const protocol = Math.max(REVIEW_PERSONAS_SINCE, snapshot.protocol as number);

const SECURITY = `# Security

**Who could use this change to get something they should not have?**

How to work:

1. Find each place where this change takes in something another person controls: a request, a file name, a message, text from a web page, a model's output, a value an earlier step stored.
2. Follow each one to where it has an effect: a query, a shell command, a path, a page, a log line, a model's prompt, a permission decision.
3. Look hardest at who may see another company's records.`;

const SHARED = `You are one reviewer of a pull request. Other reviewers work beside you, each with their own question. Stay with yours.

**What you can do.** You can read the repository at the pull request's head with Read, Grep and Glob. You cannot run anything, so never say that a test passes or fails.

**What you were given.** Your message files hold the whole change. On a later round they also hold what is new since the last one.`;

const frames = [
  { frame: "settings-prompt", row: "Security", edited: { security: SECURITY } as Record<string, string> },
  { frame: "settings-shared", row: "Shared rules", edited: { security: SECURITY, shared: SHARED } },
];

const rowOf = (pane: Locator, name: string) => pane.getByRole("button", { name: new RegExp(`^${name}`) });

for (const { frame, row, edited } of frames) {
  const test = settingsTest({
    frames: [frame],
    references: path.resolve(import.meta.dirname, "../../docs/specs/review-gate"),
    now: fleet.now,
    api: { ...fleet.api, "GET /api/review-gate/settings": gateView({ built_in: true, edited }) },
    snapshot: { ...snapshot, protocol, protocols: Object.fromEntries(snapshot.settings.machines.map((one) => [one.id, protocol])) } as Snapshot,
  });

  for (const theme of themes) {
    test(`${theme}: Settings → Review Gate with ${row} open matches its frame`, async ({ page, guard }) => {
      await compareSettings(page, guard, {
        theme,
        frame,
        open: async (page, guard, theme) => {
          const pane = await openSettings(page, guard, theme, "/settings/review-gate");
          await rowOf(pane, row).click();
          await page.mouse.move(0, 0);
          await rowOf(pane, row).evaluate((button) => button.blur());
          return pane;
        },
      });
    });

    test(`${theme}: on a phone the page with ${row} open is in the drawn order and does not scroll sideways`, async ({ page, guard }, info) => {
      await page.setViewportSize({ width: 390, height: 1024 });
      const pane = await openSettings(page, guard, theme, "/settings/review-gate");
      await rowOf(pane, row).click();
      const parts = [
        pane.getByRole("heading", { name: "Review Gate" }),
        pane.getByRole("switch", { name: "Built-in review" }),
        pane.getByRole("heading", { name: "Personas" }),
        pane.getByRole("list", { name: "Personas" }),
        rowOf(pane, "Shared rules"),
        rowOf(pane, "Checker"),
      ];
      const tops = await Promise.all(parts.map(async (part) => (await part.boundingBox())!.y));
      expect(tops).toEqual([...tops].sort((a, b) => a - b));
      await expect(parts[0]!).toHaveCSS("font-size", "26px");
      await expect(parts[0]!).toHaveCSS("font-weight", "400");
      expect((await pane.getByRole("button", { name: "Reset to default" }).boundingBox())!.height).toBeGreaterThanOrEqual(44);
      expect(await pane.evaluate((one) => one.scrollWidth - one.clientWidth)).toBe(0);
      await page.setViewportSize({ width: 390, height: 2000 });
      await page.screenshot({ path: info.outputPath(`${frame}-390-${theme}.png`) });
    });
  }
}
