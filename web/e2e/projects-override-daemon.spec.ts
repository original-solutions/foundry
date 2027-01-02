import { expect, test, type Page } from "@playwright/test";
import { type FactoryDaemon, startFactory } from "./factory-daemon";

const REPO = "e2e/foundry";

let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(180_000);
  factory = await startFactory([REPO], { "README.md": "demo\n" }, () => ({ agent: async () => null, review: async () => ({}) }));
  await expect(async () => {
    const { settings } = (await factory.api("/api/factory")) as { settings: { project_defaults?: unknown } };
    expect(settings.project_defaults).toBeTruthy();
  }).toPass({ timeout: 90_000 });
});

test.afterAll(async () => factory?.stop());

const PRIORITY = 1;
const row = (page: Page) => page.getByRole("button", { name: "Edit foundry", exact: true });
const mark = (page: Page) => row(page).locator("[data-rail]").nth(PRIORITY);
const ring = (page: Page) => mark(page).locator(".rounded-full");
const control = (page: Page) => page.getByLabel("Priority for foundry", { exact: true });

async function list(page: Page, shown: "ring" | "High") {
  await page.goto(`${factory.ui}/settings/projects`);
  await expect(ring(page)).toHaveCount(shown === "ring" ? 1 : 0);
  await expect(mark(page)).toHaveText(shown === "ring" ? "" : shown);
}

async function save(page: Page) {
  await page.getByRole("button", { name: /^Save \d+ changes?$/ }).click();
  await expect(page.getByText("No pending changes")).toBeVisible();
}

test("a project's priority is overridden, kept over a reload, and given back to the default", async ({ page }) => {
  await list(page, "ring");

  await row(page).click();
  await page.getByRole("button", { name: "Override Priority", exact: true }).click();
  await control(page).selectOption("high");
  await save(page);
  await page.reload();
  await expect(control(page)).toHaveValue("high");
  await expect(page.getByText("1 override · ", { exact: false })).toBeVisible();
  await list(page, "High");

  await row(page).click();
  await page.getByRole("button", { name: "Use default for Priority", exact: true }).click();
  await save(page);
  await page.reload();
  await expect(page.getByRole("button", { name: "Override Priority", exact: true })).toBeVisible();
  await expect(page.getByText("0 overrides · ", { exact: false })).toBeVisible();
  await list(page, "ring");
});
