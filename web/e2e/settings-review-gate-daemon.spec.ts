import { expect, type Page, test } from "@playwright/test";
import { type FactoryDaemon, startFactory } from "./factory-daemon";

let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(120_000);
  factory = await startFactory([], {}, () => ({ agent: async () => null, review: async () => ({}) }));
});

test.afterAll(async () => factory?.stop());

const bar = (page: Page) => page.getByRole("region", { name: "Unsaved changes" });
const persona = (page: Page, name: string) => page.getByRole("list", { name: "Personas" }).getByRole("switch", { name, exact: true });
const edited = (page: Page) => page.getByText("Edited", { exact: true });
const row = (page: Page, name: string) => page.getByRole("button", { name: new RegExp(`^${name}`) });

async function apply(page: Page) {
  await bar(page).getByRole("button", { name: "Save" }).click();
  await expect(bar(page)).toHaveCount(0);
}

test("switch a persona off and edit two prompts, find them after a reload, reset them, and be refused the last persona", async ({ page }) => {
  await page.goto(`${factory.ui}/settings/review-gate`);
  const menu = page.getByRole("navigation", { name: "Settings" }).getByRole("link", { name: /^Review Gate/ });
  await expect(menu).toContainText("10 of 11 personas");
  await expect(page.getByRole("switch", { name: "Built-in review" })).toBeDisabled();

  await persona(page, "Design system").click();
  await row(page, "Security").click();
  await page.getByRole("textbox", { name: "Security prompt" }).fill("**Who gets in?**");
  await row(page, "Shared rules").click();
  await page.getByRole("textbox", { name: "Shared rules prompt" }).fill("Be exact.");
  await apply(page);

  await page.reload();
  await expect(persona(page, "Design system")).not.toBeChecked();
  await expect(menu).toContainText("9 of 11 personas");
  await expect(edited(page)).toHaveCount(2);
  await expect(row(page, "Security")).toHaveAccessibleName("Security Who gets in? Edited");
  await row(page, "Security").click();
  await expect(page.getByRole("textbox", { name: "Security prompt" })).toHaveValue("**Who gets in?**");
  await row(page, "Shared rules").click();
  await expect(page.getByRole("textbox", { name: "Shared rules prompt" })).toHaveValue("Be exact.");

  for (const reset of await page.getByRole("button", { name: "Reset to default" }).all()) await reset.click();
  await apply(page);
  await expect(edited(page)).toHaveCount(0);
  await page.reload();
  await expect(persona(page, "Design system")).not.toBeChecked();
  await expect(edited(page)).toHaveCount(0);

  const switches = page.getByRole("list", { name: "Personas" }).getByRole("switch");
  for (const one of await switches.all()) if (await one.isChecked()) await one.click();
  await bar(page).getByRole("button", { name: "Save" }).click();
  await expect(bar(page).getByRole("alert")).toContainText("Keep at least one persona on.");
  await expect(page.getByRole("list", { name: "Personas" }).getByText("Keep at least one persona on.")).toBeVisible();
  await expect(switches.and(page.locator('[aria-checked="true"]'))).toHaveCount(0);
});
