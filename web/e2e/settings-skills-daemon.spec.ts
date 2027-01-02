import { expect, test } from "@playwright/test";
import { type FactoryDaemon, startFactory } from "./factory-daemon";

let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(120_000);
  factory = await startFactory([], {}, () => ({ agent: async () => null, review: async () => ({}) }));
});

test.afterAll(async () => factory?.stop());

test("list both skills of the hub folder, find one by its description, and copy its command", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  await page.goto(`${factory.ui}/settings/skills`);
  const rows = page.getByRole("list", { name: "Library" }).getByRole("listitem");
  await expect(rows).toHaveCount(2);
  await expect(rows.nth(0)).toHaveAccessibleName("factory-build");
  await expect(rows.nth(1)).toHaveAccessibleName("review-gate");

  await page.getByRole("searchbox", { name: "Find a skill" }).fill("reviews one change");
  await expect(rows).toHaveCount(1);
  await expect(rows).toHaveAccessibleName("review-gate");
  await expect(page.getByRole("status", { name: "Skills shown" })).toHaveText("1 of 2 skills");

  await page.getByRole("button", { name: "Copy /review-gate" }).click();
  await expect(page.getByRole("button", { name: "Copied /review-gate" })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("/review-gate");
});
