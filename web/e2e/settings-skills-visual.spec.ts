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

const test = settingsTest({
  frames: ["skills"],
  now: fleet.now,
  api: { ...fleet.api, "GET /api/lessons": { lessons } },
  snapshot: {
    ...snapshot,
    protocol,
    protocols: Object.fromEntries(snapshot.settings.machines.map((one) => [one.id, protocol])),
    held: { [me]: { ...snapshot.held[me], hub: skills.map(({ name, description }) => ({ name, description })), writes_lessons: true } },
  } as unknown as Snapshot,
});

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
        blank: ["3 new lessons in refactor-un", "Write them to your skill fol", "Find a skill  →/Find a skill  →", ...skills.flatMap(({ name, drawn }) => [`${name} Skill Row/Command`, `${name} Skill Row/${drawn}`])],
      },
      app: (pane) => {
        const band = pane.getByRole("region", { name: "Lessons" });
        const find = pane.getByRole("search", { name: "Find a skill" });
        return {
          blank: [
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
    await expect(rowOf(pane, "babysit-prs")).toContainText("No new lessons");
    expect(await pane.evaluate((one) => one.scrollWidth - one.clientWidth)).toBe(0);
    await page.screenshot({ path: info.outputPath(`skills-390-${theme}.png`) });
  });
}

test("the find stays in view while the library scrolls under it", async ({ page, guard }) => {
  const pane = await openSettings(page, guard, "light", "/settings/skills");
  await page.setViewportSize({ width: 1440, height: 400 });
  await pane.evaluate((one) => one.scrollTo(0, one.scrollHeight));
  await expect(rowOf(pane, "ux-friction-loop")).toBeInViewport();
  await expect(pane.getByRole("searchbox", { name: "Find a skill" })).toBeInViewport({ ratio: 1 });
});
