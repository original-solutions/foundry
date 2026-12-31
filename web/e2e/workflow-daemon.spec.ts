import { expect, test } from "@playwright/test";
import { type FactoryDaemon, startFactory } from "./factory-daemon";

const REPO = "original-solutions/foundry";

let factory: FactoryDaemon;

test.use({ viewport: { width: 1440, height: 1024 } });

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, () => ({
    agent: () => Promise.reject(new Error("no build was asked for")),
    review: () => Promise.reject(new Error("no review was asked for")),
  }));
});

test.afterAll(async () => {
  await factory?.stop();
});

test("the Workflow page of a real daemon's project shows a merge queue saved on the project's page", async ({ page }) => {
  await page.goto(`${factory.ui}/settings/projects`);
  await page.getByRole("button", { name: "Edit foundry", exact: true }).click();
  await page.getByRole("link", { name: "Workflow", exact: true }).click();

  const workflow = page.getByRole("region", { name: "foundry · Workflow", exact: true });
  const stage = (name: string) => workflow.getByRole("region", { name, exact: true });
  await expect(stage("Gate")).toContainText("1 command from .dw/config.yml");
  await expect(stage("Review")).toContainText("Review Gate");
  await expect(stage("Land")).toContainText("Merge queue: off");

  await stage("Land").getByRole("link", { name: "Run settings" }).click();
  const queue = page.getByRole("combobox", { name: "Merge queue for foundry", exact: true });
  await expect(queue).toBeFocused();
  await expect(queue).toBeInViewport();
  await queue.selectOption({ label: "Automatic" });
  await page.getByRole("button", { name: "Save 1 change", exact: true }).click();
  await expect(page.getByRole("region", { name: "Unsaved changes" })).toHaveCount(0);

  await page.getByRole("link", { name: "Workflow", exact: true }).click();
  await expect(stage("Land")).toContainText("Merge queue: automatic");
  await expect(stage("Land")).toContainText("The Release Manager sets the order.");

  await page.reload();
  await expect(stage("Land")).toContainText("Merge queue: automatic");
  await workflow.getByRole("link", { name: "Back to foundry", exact: true }).click();
  await expect(page.getByRole("combobox", { name: "Merge queue for foundry", exact: true })).toHaveValue("auto");
});
