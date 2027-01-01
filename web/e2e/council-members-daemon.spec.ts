import { expect, test, type Page } from "@playwright/test";
import { type FactoryDaemon, startFactory } from "./factory-daemon";

let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(120_000);
  factory = await startFactory([], {}, () => ({ agent: async () => null, review: async () => ({}) }));
});

test.afterAll(async () => factory?.stop());

const dialog = (page: Page) => page.getByTestId("member-dialog");
const members = (page: Page) => page.getByRole("list", { name: "Voting members" }).getByRole("listitem");
const models = (page: Page) => members(page).getByRole("button", { name: "Model" });
const READY = "Ready for questions";
const MISSING = /at least two members on different models/;

async function open(page: Page) {
  await page.goto(`${factory.ui}/settings/council`);
  await expect(page.getByRole("heading", { name: "Voting members" })).toBeVisible();
}

async function add(page: Page, model: string) {
  await page.getByRole("button", { name: "Add member", exact: true }).click();
  await dialog(page).getByRole("button", { name: "Model on Claude" }).click();
  await page.getByRole("button", { name: model, exact: true }).click();
  await expect(dialog(page).getByRole("button", { name: "Model on Claude" })).toHaveText(model);
  await dialog(page).getByRole("button", { name: "Add member" }).click();
  await expect(dialog(page)).toHaveCount(0);
}

test("add two members on different models, find both after a reload, and read what is missing once one is removed", async ({ page }) => {
  await open(page);
  await expect(members(page)).toHaveCount(0);
  await expect(page.getByRole("heading", { name: MISSING })).toBeVisible();
  await expect(page.getByTestId("example-vote")).toBeVisible();

  await add(page, "opus");
  await expect(page.getByTestId("member-saved")).toHaveText("Claude will vote on the next question sent to Council.");
  await expect(page.getByRole("heading", { name: MISSING })).toBeVisible();
  await add(page, "sonnet");
  await expect(models(page)).toHaveText(["opus", "sonnet"]);
  await expect(page.getByRole("heading", { name: READY })).toBeVisible();

  await page.reload();
  await expect(models(page)).toHaveText(["opus", "sonnet"]);
  await expect(page.getByRole("heading", { name: READY })).toBeVisible();
  await expect(page.getByTestId("example-vote")).toBeVisible();

  await members(page).nth(1).getByRole("button", { name: "Remove Claude" }).click();
  await expect(models(page)).toHaveText(["opus"]);
  await expect(page.getByRole("heading", { name: MISSING })).toBeVisible();

  await members(page).first().getByRole("button", { name: "Remove Claude" }).click();
  await expect(members(page)).toHaveCount(0);
});
