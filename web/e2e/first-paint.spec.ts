import { expect, test, type Page } from "@playwright/test";

async function openWithOnlyTheDocument(page: Page, stored: string | null, colorScheme: "dark" | "light") {
  if (stored !== null) await page.addInitScript((value) => localStorage.setItem("foundry.theme", value), stored);
  await page.emulateMedia({ colorScheme });
  const held: string[] = [];
  await page.route("**/*", (route) => {
    if (route.request().resourceType() === "document") return route.continue();
    held.push(route.request().url());
  });
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`, { waitUntil: "commit" });
  await expect.poll(() => held.some((url) => url.endsWith(".css"))).toBe(true);
  await expect(page.locator("#root")).toBeEmpty();
}

test.describe("the page is in its theme before anything but the document loads", () => {
  test("a stored light shows light", async ({ page }) => {
    await openWithOnlyTheDocument(page, "light", "dark");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  });

  test("nothing stored on a light device shows light", async ({ page }) => {
    await openWithOnlyTheDocument(page, null, "light");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  });

  test("a stored dark on a light device shows dark", async ({ page }) => {
    await openWithOnlyTheDocument(page, "dark", "light");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  });
});
