import { expect, test, type Locator } from "@playwright/test";

const background = (locator: Locator) => locator.evaluate((element) => getComputedStyle(element).backgroundColor);

test("the Flow board and the top bar are light in the light theme, and an open terminal's well stays dark", async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem("foundry.theme", "light"));
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");

  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog", { name: "New task" });
  await dialog.getByRole("textbox", { name: "What should Claude work on?" }).fill("light work");
  await dialog.getByRole("radiogroup", { name: "Project" }).getByRole("radio", { name: "demo" }).check();
  await dialog.getByRole("button", { name: "Start" }).click();
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  await page.getByRole("navigation", { name: "Foundry" }).getByRole("link", { name: /^Flow/ }).click();

  const card = page.getByRole("article", { name: "light work", exact: true });
  await expect(card).toBeVisible();
  expect(await background(page.locator("[data-flow]"))).toBe("rgb(245, 246, 247)");
  expect(await background(page.getByRole("banner"))).toBe("rgb(245, 246, 247)");
  await expect(card).toHaveCSS("background-color", "rgb(255, 255, 255)");

  await card.click();
  const peek = page.getByRole("complementary", { name: "Peek at light work" });
  await expect(peek).toBeVisible();
  const well = peek.getByTestId("terminal-pane");
  await expect(well).toBeVisible({ timeout: 60_000 });
  expect(await background(well)).toBe("rgb(8, 9, 10)");
});

test("each theme preview draws its top bar in its own theme, whatever the page's theme", async ({ page }) => {
  for (const theme of ["light", "dark"] as const) {
    await page.addInitScript((value) => localStorage.setItem("foundry.theme", value), theme);
    await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/appearance`);
    await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
    for (const [name, look, colour] of [
      ["Dark", "dark", "rgb(14, 15, 17)"],
      ["Light", "light", "rgb(245, 246, 247)"],
    ] as const) {
      const bar = page.getByRole("radio", { name, exact: true }).locator(`[data-look="${look}"] [class*="bg-(--flow-bg)"]`).first();
      expect(await background(bar), `${look} preview's top bar under the ${theme} theme`).toBe(colour);
    }
  }
});
