import { expect, test, type Locator, type Page } from "@playwright/test";

const url = (path: string) => `${process.env.FOUNDRY_E2E_URL}${path}`;
const menu = (page: Page) => page.getByRole("navigation", { name: "Settings" });
const plugin = (page: Page, name: string) => page.getByRole("table", { name: "Built in" }).getByRole("row", { name: new RegExp(`^${name}`) });

const groups = [
  "Operations",
  "Factory",
  "Projects",
  "Schedules",
  "Machines",
  "Intelligence",
  "AI accounts",
  "Skills",
  "Director",
  "Council",
  "Integrations",
  "Credentials",
  "Plugins",
  "Vims",
  "Personal",
  "Notifications",
  "Appearance",
  "Keyboard",
  "Labs",
];
const titles = ["Operations", "Intelligence", "Integrations", "Personal"];

const listed = (scope: Locator) =>
  scope.evaluate((element) => [...element.querySelectorAll('p, a[href^="/settings"]:not(li a)')].map((node) => (node.matches("a") ? node.querySelector("span")!.firstChild!.textContent : node.textContent)));

async function saveLimit(page: Page, limit: string) {
  await page.getByRole("spinbutton", { name: "vCPU limit" }).fill(limit);
  const bar = page.getByRole("region", { name: "Unsaved changes" });
  await bar.getByRole("button", { name: "Save 1 change" }).click();
  await expect(bar).toHaveCount(0);
}

test("open Vims from the Plugins page, save a new vCPU limit, and see it on the Plugins page and in the menu", async ({ page }) => {
  await page.goto(url("/settings"));
  await menu(page).getByRole("link", { name: /^Plugins/ }).click();
  await expect(page).toHaveURL(/\/settings\/plugins$/);
  await expect(menu(page).locator('[aria-current="page"]')).toHaveText(/^Plugins/);

  await plugin(page, "Vims").getByRole("link", { name: "Vims" }).click();
  await expect(page).toHaveURL(/\/settings\/integrations\/vims$/);
  await expect(menu(page).locator('[aria-current="page"]')).toHaveText(/^Vims/);
  const found = await page.getByRole("spinbutton", { name: "vCPU limit" }).inputValue();
  const next = String(Number(found) + 7);
  await saveLimit(page, next);

  await page.goBack();
  await expect(page).toHaveURL(/\/settings\/plugins$/);
  await expect(plugin(page, "Vims")).toContainText(`0 of ${next} vCPU in use`);
  await expect(menu(page).getByRole("link", { name: /^Vims/ })).toContainText(`${next} vCPU`);

  await page.goForward();
  await saveLimit(page, found);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("the Plugins page fits the screen, and the categories keep the menu's order in the row and in All settings", async ({ page }) => {
    await page.goto(url("/settings/plugins"));
    await expect(plugin(page, "Vims")).toContainText("vCPU in use");
    await expect(page.getByRole("columnheader")).toHaveCount(0);
    const sideways = await page.evaluate(() => [...document.querySelectorAll<HTMLElement>("main, main *, html, body")].filter((e) => !e.closest("nav") && e.scrollWidth > e.clientWidth + 1 && ["auto", "scroll", "visible"].includes(getComputedStyle(e).overflowX) && e.clientWidth > 0).map((e) => `${e.tagName} ${e.className}`));
    expect(sideways).toEqual([]);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);

    expect(await listed(menu(page))).toEqual(groups);
    for (const title of titles) await expect(menu(page).getByText(title, { exact: true })).toBeHidden();

    await page.getByRole("button", { name: "All settings" }).click();
    const dialog = page.getByRole("dialog", { name: "All settings" });
    await expect(dialog).toBeVisible();
    expect((await listed(dialog)).slice(-groups.length)).toEqual(groups);
    for (const title of titles) await expect(dialog.getByText(title, { exact: true })).toBeVisible();

    await dialog.getByRole("link", { name: /^Council/ }).click();
    await expect(page).toHaveURL(/\/settings\/council$/);
  });
});
