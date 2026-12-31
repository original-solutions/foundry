import { expect, test, type Page } from "@playwright/test";

const url = (path: string) => `${process.env.FOUNDRY_E2E_URL}${path}`;
const view = (page: Page) => page.getByRole("region", { name: "This browser" });
const wide = (page: Page) => page.viewportSize()!.width >= 720;

async function summary(page: Page) {
  if (wide(page)) return page.getByRole("navigation", { name: "Settings" }).getByRole("link", { name: /^This browser/ }).innerText();
  await page.getByRole("button", { name: "All settings" }).click();
  const sheet = page.getByRole("dialog", { name: "All settings" });
  const text = await sheet.getByRole("link", { name: /^This browser/ }).innerText();
  await page.keyboard.press("Escape");
  await expect(sheet).toHaveCount(0);
  return text;
}

const fits = (page: Page) => page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth);
const background = (page: Page) => view(page).evaluate((element) => {
  let at: Element | null = element;
  while (at && getComputedStyle(at).backgroundColor === "rgba(0, 0, 0, 0)") at = at.parentElement;
  return at ? getComputedStyle(at).backgroundColor : "";
});

for (const [width, height] of [
  [1440, 900],
  [390, 844],
] as const) {
  test.describe(`${width} wide`, () => {
    test.use({ viewport: { width, height }, colorScheme: "dark" });

    test("an old Appearance bookmark opens Theme, where Light shows at once and stays after a reload", async ({ page }) => {
      await page.goto(url("/settings/appearance"));
      await expect(page).toHaveURL(url("/settings/browser#theme"));
      const light = page.getByRole("radiogroup", { name: "Theme" }).getByRole("radio", { name: "Light" });
      await expect(light).toBeInViewport();
      expect(await summary(page)).toContain("notifications · system · keys");
      const dark = await background(page);

      await light.click();
      await expect(light).toHaveAttribute("aria-checked", "true");
      await expect.poll(() => background(page)).not.toBe(dark);
      expect(await summary(page)).toContain("notifications · light · keys");
      const pictures = page.getByRole("radiogroup", { name: "Theme" }).locator("[data-look]").filter({ visible: true });
      await expect(pictures).toHaveCount(wide(page) ? 3 : 0);
      const tops = await page.getByRole("radio").evaluateAll((all) => all.map((one) => one.getBoundingClientRect().top));
      expect(new Set(tops).size).toBe(1);

      await page.reload();
      await expect(page.getByRole("radio", { name: "Light" })).toHaveAttribute("aria-checked", "true");
      expect(await summary(page)).toContain("notifications · light · keys");
      expect(await background(page)).not.toBe(dark);
      expect(await fits(page)).toBe(true);
    });

    test("a digest time saved on When nobody is watching shows beside the way back to it", async ({ page }) => {
      await page.goto(url("/settings/browser"));
      await page.getByRole("link", { name: "When nobody is watching →" }).click();
      await expect(page).toHaveURL(url("/settings/watching"));
      await expect(page.getByRole("heading", { level: 2, name: "When nobody is watching" })).toBeVisible();
      const time = page.getByLabel("Morning digest at");
      const next = (await time.inputValue()) === "09:10" ? "09:25" : "09:10";
      await time.fill(next);
      const bar = page.getByRole("region", { name: "Unsaved changes" });
      await bar.getByRole("button", { name: /^Save/ }).click();
      await expect(bar).toHaveCount(0);

      await page.getByRole("link", { name: "This browser →" }).click();
      await expect(page).toHaveURL(url("/settings/browser"));
      await expect(view(page).getByText(new RegExp(`^digest ${next} · `))).toBeVisible();
      expect(await fits(page)).toBe(true);
    });
  });
}

test("the theme pictures show from 720 wide and not one pixel below it", async ({ page }) => {
  const pictures = page.getByRole("radiogroup", { name: "Theme" }).locator("[data-look]").filter({ visible: true });
  await page.setViewportSize({ width: 720, height: 900 });
  await page.goto(url("/settings/browser"));
  await expect(pictures).toHaveCount(3);
  await page.setViewportSize({ width: 719, height: 900 });
  await expect(pictures).toHaveCount(0);
});

test("? opens every key with a notification switch focused", async ({ page }) => {
  await page.goto(url("/settings/notifications"));
  await expect(page.getByRole("switch", { name: "Cards in the page" })).toBeFocused();
  await expect(page.getByText("Every key, while the keyboard is not in a field or a terminal")).toBeVisible();
  await page.keyboard.press("?");
  await expect(page.getByRole("dialog", { name: "Keyboard" })).toBeVisible();
});
