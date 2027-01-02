import { expect, test, type Page } from "@playwright/test";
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

test.afterAll(async () => factory?.stop());

const gate = (page: Page) => page.getByRole("radiogroup", { name: "Council Review Gate" });
const option = (page: Page, name: string) => gate(page).getByRole("radio", { name });
const choice = (page: Page) => page.getByRole("combobox", { name: "Council review for foundry", exact: true });
const NAMED = "On foundry it is off.";

async function openGate(page: Page) {
  await page.goto(`${factory.ui}/settings/council-gate`);
  await expect(page.getByRole("heading", { name: "Council Review Gate", exact: true })).toBeVisible();
}

async function openProject(page: Page) {
  await page.goto(`${factory.ui}/settings/projects`);
  await page.getByRole("button", { name: "Edit foundry", exact: true }).click();
}

test("turn the gate on and find it on after a reload, then set one project to off and find it named on the gate's page", async ({ page }) => {
  await openGate(page);
  await expect(page.getByRole("link", { name: "Set up Council", exact: true })).toBeVisible();
  await expect(gate(page)).toHaveCount(0);
  await expect(page.getByTestId("seat-table")).toBeVisible();

  await factory.api("/api/council/settings", {
    members: [
      { model: "opus", effort: "high" },
      { model: "sonnet", effort: "high" },
    ],
  });
  await expect(option(page, "Advises")).toBeEnabled();
  await expect(option(page, "Off")).toBeChecked();
  await option(page, "Advises").click();
  await expect(option(page, "Advises")).toBeChecked();

  await page.reload();
  await expect(option(page, "Advises")).toBeChecked();
  await expect(page.getByText(NAMED)).toHaveCount(0);

  await openProject(page);
  await page.getByRole("button", { name: "Override Council review", exact: true }).click();
  await choice(page).selectOption({ label: "Off" });
  await page.getByRole("button", { name: "Save 1 change", exact: true }).click();
  await expect(page.getByRole("region", { name: "Unsaved changes" })).toHaveCount(0);

  await openGate(page);
  await expect(page.getByText(NAMED)).toBeVisible();

  await option(page, "Off").click();
  await expect(option(page, "Off")).toBeChecked();
  await expect(page.getByText(NAMED)).toHaveCount(0);
  await openProject(page);
  await expect(choice(page)).toHaveValue("off");
});
