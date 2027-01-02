import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator } from "@playwright/test";
import { LESSONS_SINCE } from "../src/generated/limits";
import { compareSettings, openSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & { settings: { machines: { id: string }[] }; held: Record<string, object> };
const me = snapshot.settings.machines[0]!.id;
const protocol = Math.max(LESSONS_SINCE, snapshot.protocol as number);

const skills = [
  { name: "refactor-until-happy", description: "Iteratively refactor until multi-dimensional architecture goals are met", lessons: 3, size: "64 KB", drawn: "22 written · waiting for upl" },
  { name: "bold-ux-loop", description: "Run N rounds of one bold UX change each on a live app", lessons: 1, size: "20 KB", drawn: "4 written · waiting for uplo" },
  { name: "docs-sync", description: "Sync project docs to match the code, then open a PR on a docs branch", lessons: 1, size: "28 KB", drawn: "3 written · waiting for uplo" },
  { name: "factory-issue", description: "Use when creating, filing or editing a GitHub or Linear issue", lessons: 1, size: "57 KB", drawn: "1 written · waiting for uplo" },
  { name: "babysit-prs", description: "Work through open pull requests until each is merged", lessons: 0, size: "29 KB", drawn: "no lessons yet" },
  { name: "delete-comment", description: "Sort every code comment in a scope, then delete the excuses", lessons: 0, size: "20 KB", drawn: "no lessons yet" },
  { name: "ux-friction-loop", description: "Walk primary flows as a real user, find friction, fix ranked issues", lessons: 0, size: "113 KB", drawn: "no lessons yet" },
];
const lessons = skills.flatMap(({ name, lessons }) =>
  Array.from({ length: lessons }, (_, at) => ({
    id: `${name}-${at}`,
    skill: name,
    text: "Run the suite once for green first.",
    session: "11111111-1111-4111-8111-111111111111",
    project: null,
    project_name: null,
    at: fleet.now,
    exported: false,
  })),
);

const skillsTest = (writes: { writes_lessons?: true }) =>
  settingsTest({
    frames: ["skills"],
    now: fleet.now,
    api: { ...fleet.api, "GET /api/lessons": { lessons } },
    snapshot: {
      ...snapshot,
      protocol,
      protocols: Object.fromEntries(snapshot.settings.machines.map((one) => [one.id, protocol])),
      held: { [me]: { ...snapshot.held[me], hub: skills.map(({ name, description }) => ({ name, description })), ...writes } },
    } as unknown as Snapshot,
  });

const test = skillsTest({ writes_lessons: true });
const noWriterTest = skillsTest({});

const INTRO = "Named by slash command. Claude sessions use their own machine's skills.";

const sideways = (pane: Locator) => pane.evaluate((one) => one.scrollWidth - one.clientWidth);

async function expectInside(outer: Locator, parts: Locator[]) {
  const frame = (await outer.boundingBox())!;
  for (const part of parts) {
    await part.scrollIntoViewIfNeeded();
    await expect(part).toBeInViewport({ ratio: 1 });
    const box = (await part.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(frame.x);
    expect(box.x + box.width).toBeLessThanOrEqual(frame.x + frame.width);
  }
}

const rowOf = (pane: Locator, name: string) => pane.getByRole("listitem", { name, exact: true });

for (const theme of themes) {
  test(`${theme}: Settings → Skills matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "skills",
      open: async (page, guard, theme) => {
        const pane = await openSettings(page, guard, theme, "/settings/skills");
        await expect(pane.getByRole("region", { name: "Lessons" })).toContainText("6 new lessons in 4 skills.");
        return pane;
      },
      reference: {
        remove: ["Add skills Button", "Write 3 lessons to folder Button", ...skills.flatMap(({ name, size }) => [`${name} Skill Row/${size}`, `${name} Skill Row/Row Menu`])],
        blank: ["Page Intro", "3 new lessons in refactor-un", "Write them to your skill fol", "Find a skill  →/Find a skill  →", ...skills.flatMap(({ name, drawn }) => [`${name} Skill Row/Command`, `${name} Skill Row/${drawn}`])],
      },
      app: (pane) => {
        const band = pane.getByRole("region", { name: "Lessons" });
        const find = pane.getByRole("search", { name: "Find a skill" });
        return {
          blank: [
            pane.getByText(INTRO),
            band.getByText("6 new lessons in 4 skills."),
            band.getByText(/writes them to its skills folders\.$/),
            find.locator("svg"),
            find.getByRole("searchbox", { name: "Find a skill" }),
            find.getByRole("status", { name: "Skills shown" }),
            ...skills.flatMap(({ name, lessons }) => [
              rowOf(pane, name).getByTestId("skill-command"),
              rowOf(pane, name).getByTestId("skill-machines"),
              ...(lessons === 1 ? [rowOf(pane, name).getByTestId("skill-new")] : []),
            ]),
          ],
        };
      },
    });
  });

  test(`${theme}: on a phone the page is in the drawn order and does not scroll sideways`, async ({ page, guard }, info) => {
    await page.setViewportSize({ width: 390, height: 1024 });
    const pane = await openSettings(page, guard, theme, "/settings/skills");
    const parts = [
      pane.getByRole("heading", { name: "Skills" }),
      pane.getByRole("region", { name: "Lessons" }),
      pane.getByRole("heading", { name: "Library" }),
      pane.getByRole("list", { name: "Library" }),
    ];
    const tops = await Promise.all(parts.map(async (part) => (await part.boundingBox())!.y));
    expect(tops).toEqual([...tops].sort((a, b) => a - b));
    await expect(parts[0]!).toHaveCSS("font-size", "26px");
    await expect(parts[0]!).toHaveCSS("font-weight", "400");
    await expect(rowOf(pane, "babysit-prs")).toContainText("No new lessons");
    expect(await sideways(pane)).toBe(0);
    await page.screenshot({ path: info.outputPath(`skills-390-${theme}.png`) });
  });

  for (const width of [390, 1440]) {
    test(`${theme}: an open skill's lessons, Discard and its confirm fit the page at ${width} wide`, async ({ page, guard }) => {
      await page.setViewportSize({ width, height: 1024 });
      const pane = await openSettings(page, guard, theme, "/settings/skills");
      const row = rowOf(pane, "refactor-until-happy");
      await row.getByRole("button", { name: "Show lessons for refactor-until-happy" }).click();
      const list = row.getByRole("list", { name: "New lessons" });
      await expect(list.getByRole("listitem")).toHaveCount(3);
      await expect(list.getByRole("button", { name: "Discard", exact: true })).toHaveCount(3);
      await expectInside(row, [row.getByRole("button", { name: "Hide lessons for refactor-until-happy" }), list, ...(await list.getByRole("button", { name: "Discard", exact: true }).all())]);
      expect(await sideways(pane)).toBe(0);

      const lesson = list.getByRole("listitem").first();
      await lesson.getByRole("button", { name: "Discard", exact: true }).click();
      await expectInside(row, [list, lesson.getByRole("button", { name: "Cancel" }), lesson.getByRole("button", { name: "Discard lesson" })]);
      expect(await sideways(pane)).toBe(0);
      await lesson.getByRole("button", { name: "Cancel" }).click();
      await expect(lesson.getByRole("button", { name: "Discard", exact: true })).toBeVisible();
    });
  }
}

for (const wide of [768, 896]) {
  test(`the find and its Clear fit beside the heading, over no words, on a page ${wide} wide`, async ({ page, guard }) => {
    const pane = await openSettings(page, guard, "light", "/settings/skills");
    const library = pane.getByRole("list", { name: "Library" });
    await page.setViewportSize({ width: 1100, height: 1024 });
    const now = (await library.boundingBox())!.width;
    await page.setViewportSize({ width: Math.ceil(1100 + wide - now), height: 1024 });
    const column = (await library.boundingBox())!;
    expect(Math.abs(column.width - wide)).toBeLessThanOrEqual(1);
    const box = pane.getByRole("searchbox", { name: "Find a skill" });
    await box.fill("refactor");
    await expectInside(library, [box, pane.getByRole("button", { name: "Clear the find" })]);
    const wordsEnd = await pane.getByText(INTRO).evaluate((one) => {
      const words = document.createRange();
      words.selectNodeContents(one);
      return words.getBoundingClientRect().right;
    });
    expect(wordsEnd).toBeLessThan((await box.locator("..").boundingBox())!.x);
    expect(await sideways(pane)).toBe(0);
  });
}

for (const width of [390, 1440]) {
  test(`the find stays in view on a bar that hides the rows scrolled under it at ${width} wide`, async ({ page, guard }) => {
    const pane = await openSettings(page, guard, "light", "/settings/skills");
    await page.setViewportSize({ width, height: 400 });
    await pane.evaluate((one) => one.scrollTo(0, one.scrollHeight));
    await expect(rowOf(pane, "ux-friction-loop")).toBeInViewport();
    const find = pane.getByRole("searchbox", { name: "Find a skill" });
    await expect(find).toBeInViewport({ ratio: 1 });
    const field = (await find.locator("..").boundingBox())!;
    const column = (await pane.getByRole("list", { name: "Library" }).boundingBox())!;
    const top = (await pane.boundingBox())!.y;
    expect(column.y).toBeLessThan(top);
    const showing = await page.evaluate(
      ({ left, right, top, bottom }) => {
        const names = new Set<string>();
        for (let y = top + 1; y < bottom; y += 4) {
          for (let x = left + 2; x < right; x += 8) {
            const stack = document.elementsFromPoint(x, y);
            const cover = stack.findIndex((one) => /^rgb\(/.test(getComputedStyle(one).backgroundColor));
            const row = stack.slice(0, cover + 1).find((one) => one.closest("[data-skill]"))?.closest("[data-skill]");
            if (row) names.add(`${row.getAttribute("data-skill")} at ${Math.round(x)},${Math.round(y)}`);
          }
        }
        return [...names];
      },
      { left: column.x, right: column.x + column.width, top, bottom: field.y + field.height },
    );
    expect(showing).toEqual([]);
  });
}

for (const theme of themes) {
  for (const width of [390, 1440]) {
    noWriterTest(`${theme}: with no machine writing lessons, the command and its Copy button fit the band at ${width} wide`, async ({ page, guard }, info) => {
      await page.setViewportSize({ width, height: 1024 });
      const pane = await openSettings(page, guard, theme, "/settings/skills");
      const band = pane.getByRole("region", { name: "Lessons" });
      await expect(band).toContainText("No machine writes lessons yet.");
      const command = band.getByText("foundryd lessons write-here on", { exact: true });
      const copy = band.getByRole("button", { name: "Copy foundryd lessons write-here on" });
      await expect(copy).toHaveText("Copy");
      await expect(command).toHaveCSS("font-family", /JetBrains Mono/);
      const textColour = await pane.getByRole("heading", { name: "Skills" }).evaluate((one) => getComputedStyle(one).color);
      await expect(command).toHaveCSS("color", textColour);
      const box = band.getByTestId("lessons-command");
      await expectInside(band, [box]);
      await expectInside(box, [command, copy]);
      const lines = await command.evaluate((one) => {
        const text = document.createRange();
        text.selectNodeContents(one);
        return text.getClientRects().length;
      });
      expect(lines, "the command is on one line").toBe(1);
      expect(await sideways(pane)).toBe(0);
      expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
      await page.screenshot({ path: info.outputPath(`skills-no-writer-${width}-${theme}.png`) });
      const background = (one: Locator) => one.evaluate((node) => getComputedStyle(node).backgroundColor);
      const boxColour = await background(box);
      const painted = async () => {
        const colour = await background(copy);
        return colour === "rgba(0, 0, 0, 0)" ? boxColour : colour;
      };
      const resting = await painted();
      await copy.hover();
      await expect.poll(painted, { message: "Copy changes under the mouse", timeout: 5_000 }).not.toBe(resting);
    });
  }
}
