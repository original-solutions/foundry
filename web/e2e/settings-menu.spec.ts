import { expect, test, type Locator, type Page } from "@playwright/test";

const url = (path: string) => `${process.env.FOUNDRY_E2E_URL}${path}`;
const menu = (page: Page) => page.getByRole("navigation", { name: "Settings" });
const entry = (scope: Locator, name: string) => scope.getByRole("link", { name: new RegExp(`^${name}(?! Review)`) });
const heading = (scope: Locator, title: string) => scope.locator("p", { hasText: new RegExp(`^${title}$`) });

const pages = [
  { group: "Operations", path: "/settings/schedules", name: "Schedules" },
  { group: "Intelligence", path: "/settings/accounts", name: "AI accounts" },
  { group: "Review Gates", path: "/settings/council-gate", name: "Council Review Gate" },
  { group: "Integrations", path: "/settings/integrations/vims", name: "Vims" },
  { group: "Personal", path: "/settings/browser", name: "This browser" },
] as const;

const order = ["Operations", "Factory", "Projects", "Schedules", "Machines", "Intelligence", "AI accounts", "Skills", "Director", "Council", "Review Gates", "Review Gate", "Council Review Gate", "Integrations", "Credentials", "Vims", "Personal", "This browser", "Labs"];
const titles = ["Operations", "Intelligence", "Review Gates", "Integrations", "Personal"];

const listed = (scope: Locator) =>
  scope.evaluate((element) => [...element.querySelectorAll('[data-group] p, a[href^="/settings"]')].map((node) => (node.matches("a") ? node.querySelector("span")!.firstChild!.textContent : node.textContent)));

const looks = {
  light: {
    menu: "#ffffffff",
    name: "#151b23ff",
    summary: "#505c6cff",
    wash: "19",
    back: "#5c8a0cff",
    colours: { Operations: "#145b8e", Intelligence: "#6543a1", "Review Gates": "#905013", Integrations: "#006955", Personal: "#914066" },
  },
  dark: {
    menu: "#14171cff",
    name: "#f5f7faff",
    summary: "#b9c2cdff",
    wash: "22",
    back: "#c8f060ff",
    colours: { Operations: "#82c8ff", Intelligence: "#c5acff", "Review Gates": "#ffc376", Integrations: "#6fe0bf", Personal: "#ffa9cb" },
  },
} as const;
const LINE = "62";
const CLEAR = "#00000000";

const read = (target: Locator) =>
  target.evaluate((element) => {
    const hex = (colour: string) => {
      const [r = 0, g = 0, b = 0, a = 1] = colour.match(/[\d.]+(?:e-?\d+)?/g)!.map(Number);
      const unit = colour.startsWith("color(") ? 255 : 1;
      return `#${[r * unit, g * unit, b * unit, a * 255].map((part) => Math.round(part).toString(16).padStart(2, "0")).join("")}`;
    };
    const style = getComputedStyle(element);
    const box = element.getBoundingClientRect();
    return {
      colour: hex(style.color),
      wash: hex(style.backgroundColor),
      bar: style.borderLeftWidth === "0px" ? "none" : `${style.borderLeftWidth} ${style.borderLeftStyle} ${hex(style.borderLeftColor)}`,
      radius: style.borderTopLeftRadius,
      size: style.fontSize,
      weight: style.fontWeight,
      spacing: style.letterSpacing,
      capitals: style.textTransform,
      ruled: Number.parseFloat(style.borderTopWidth) > 0,
      x: box.x,
      y: box.y,
      width: box.width,
      height: box.height,
      bottom: box.bottom,
      textX: box.x + Number.parseFloat(style.borderLeftWidth) + Number.parseFloat(style.paddingLeft),
    };
  });

for (const theme of ["light", "dark"] as const) {
  const look = looks[theme];

  test.describe(theme, () => {
    test.use({ colorScheme: theme });

    for (const { group, path, name } of pages) {
      test(`${group} heads its entries and marks ${name}, the open one, in its own colour`, async ({ page }) => {
        await page.goto(url(path));
        const nav = menu(page);
        const open = entry(nav, name);
        await expect(open).toHaveAttribute("aria-current", "page");
        expect((await read(nav)).wash).toBe(look.menu);

        const colour = look.colours[group];
        const title = await read(heading(nav, group));
        expect(title).toMatchObject({ colour: `${colour}ff`, size: "13px", weight: "700", spacing: "0.7px", capitals: "uppercase", height: group === "Operations" ? 23 : 35 });
        const parts = heading(nav, group).locator("> *");
        const [icon, word, line] = [await read(parts.nth(0)), await read(parts.nth(1)), await read(parts.nth(2))];
        expect(icon).toMatchObject({ colour: `${colour}ff`, width: 17, height: 17, x: title.x + 8 });
        expect(word.x - icon.x - icon.width).toBeCloseTo(8, 1);
        expect(line).toMatchObject({ wash: `${colour}${LINE}`, height: 1 });
        expect(line.x - word.x - word.width).toBeCloseTo(8, 1);
        expect(line.x + line.width).toBeCloseTo(title.x + title.width - 8, 1);

        const marked = await read(open);
        expect(marked).toMatchObject({ wash: `${colour}${look.wash}`, bar: `4px solid ${colour}ff`, radius: "5px", height: 47 });
        expect(await read(open.locator("> span").first())).toMatchObject({ colour: `${colour}ff`, size: "14px", weight: "700" });

        const links = nav.locator(`[data-group="${group}"] a`);
        const others = await links.evaluateAll((all) => all.map((link, at) => (link.getAttribute("aria-current") ? -1 : at)).filter((at) => at >= 0));
        if (group !== "Personal" && group !== "Review Gates") expect(others.length).toBeGreaterThan(0);
        for (const at of others) {
          const other = await read(links.nth(at));
          expect(other).toMatchObject({ wash: CLEAR, bar: "none", radius: "6px", height: 47, x: marked.x + 2, textX: marked.textX - 2 });
          expect(await read(links.nth(at).locator("> span").first())).toMatchObject({ colour: look.name, size: "14px", weight: "500" });
        }
        for (const summary of await links.locator("> span[title]").all()) {
          expect(await read(summary)).toMatchObject({ colour: look.summary, size: "12px", weight: "400" });
        }
      });
    }

    test("entries are 2px apart", async ({ page }) => {
      await page.goto(url("/settings/appearance"));
      const [first, second] = [await read(entry(menu(page), "Director")), await read(entry(menu(page), "Council"))];
      expect(second.y - first.bottom).toBeCloseTo(2, 1);
    });

    test("a machine's page marks the Machines entry, and the menu lists no machine", async ({ page }) => {
      await page.goto(url("/settings/machines"));
      await page.locator('main a[href^="/settings/machines/"], [data-testid="settings-content"] a[href^="/settings/machines/"]').first().click();
      await expect(page).toHaveURL(/\/settings\/machines\/.+/);
      await page.mouse.move(700, 5);
      const machines = entry(menu(page), "Machines");
      await expect(machines).toHaveAttribute("aria-current", "page");
      expect(await read(machines)).toMatchObject({ wash: `${look.colours.Operations}${look.wash}`, bar: `4px solid ${look.colours.Operations}ff` });
      expect(await read(machines.locator("> span").first())).toMatchObject({ colour: `${look.colours.Operations}ff`, weight: "700" });
      await expect(menu(page).locator("li")).toHaveCount(0);
    });

    test("the menu is 260.5px wide and the page beside it 1180px", async ({ page }) => {
      await page.setViewportSize({ width: 1440, height: 1024 });
      await page.goto(url("/settings/factory"));
      expect((await read(menu(page))).width).toBeCloseTo(260.5, 1);
      expect(await read(page.getByTestId("settings-content"))).toMatchObject({ x: 260, width: 1180 });
    });

    test.describe("on a phone", () => {
      test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

      for (const { group, path, name } of pages) {
        test(`${name} has the way back in place of the menu, and keeps ${group}'s colour in All settings`, async ({ page }) => {
          await page.goto(url(path));
          const colour = look.colours[group];
          await expect(menu(page)).toBeHidden();
          const row = page.getByTestId("settings-back");
          expect(await read(row)).toMatchObject({ x: 0, y: 56, width: 390, height: 32 });
          const back = row.getByRole("button", { name: "All settings" });
          expect(await read(back)).toMatchObject({ colour: look.back, size: "14px", weight: "600" });
          expect(await read(back.locator("svg"))).toMatchObject({ x: 13, width: 20, height: 20 });
          expect(await read(back.locator("span"))).toMatchObject({ x: 36 });

          await page.getByRole("button", { name: "All settings" }).click();
          const dialog = page.getByRole("dialog", { name: "All settings" });
          expect(await read(heading(dialog, group))).toMatchObject({ colour: `${colour}ff`, size: "14px", weight: "700" });
          expect(await read(heading(dialog, group).locator("svg"))).toMatchObject({ width: 19, height: 19 });
          const here = entry(dialog, name);
          expect(await read(here)).toMatchObject({ wash: `${colour}${look.wash}`, bar: `4px solid ${colour}ff` });
          expect(await read(here.locator("> span").first())).toMatchObject({ colour: `${colour}ff`, size: "16px", weight: "700" });

          const links = dialog.locator(`[data-group="${group}"] a`);
          for (const [at, link] of (await links.all()).entries()) {
            expect((await read(link.locator(".."))).ruled).toBe(at > 0);
            expect(await read(link.locator("> span").last())).toMatchObject({ colour: look.summary });
            await expect(link.locator("> span").last()).toHaveText("›");
            if ((await link.getAttribute("aria-current")) === null) {
              expect(await read(link.locator("> span").first())).toMatchObject({ colour: look.name, size: "16px", weight: "500" });
            }
          }
        });
      }
    });
  });
}

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("the categories keep the menu's order in All settings", async ({ page }) => {
    await page.goto(url("/settings/integrations/vims"));
    await expect(menu(page)).toBeHidden();
    await page.getByRole("button", { name: "All settings" }).click();
    const dialog = page.getByRole("dialog", { name: "All settings" });
    await expect(dialog).toBeVisible();
    expect(await listed(dialog)).toEqual(order);
    for (const title of titles) await expect(dialog.getByText(title, { exact: true })).toBeVisible();

    await dialog.getByRole("link", { name: /^Council(?! Review)/ }).click();
    await expect(page).toHaveURL(/\/settings\/council$/);
  });
});

const categories = order.filter((name) => !titles.includes(name));

test("each category opens from the menu at 1440 with its entry marked", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 1024 });
  await page.goto(url("/settings/appearance"));
  for (const name of categories) {
    const link = entry(menu(page), name);
    const path = await link.getAttribute("href");
    await link.click();
    await expect(page).toHaveURL(url(path!));
    await expect(link).toHaveAttribute("aria-current", "page");
    await expect(menu(page).locator('[aria-current="page"]')).toHaveCount(1);
    await expect(page.getByTestId("settings-content").getByRole("heading", { level: 2, name, exact: true })).toBeVisible();
  }
});

test.describe("from the back link on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("each category opens in two presses with its entry marked", async ({ page }) => {
    await page.goto(url("/settings/appearance"));
    const dialog = page.getByRole("dialog", { name: "All settings" });
    const back = page.getByTestId("settings-back").getByRole("button", { name: "All settings" });
    for (const name of categories) {
      await back.tap();
      const link = entry(dialog, name);
      const path = await link.getAttribute("href");
      await link.tap();
      await expect(page).toHaveURL(url(path!));
      await expect(dialog).toBeHidden();
      await expect(page.getByTestId("settings-content").getByRole("heading", { level: 2, name, exact: true })).toBeVisible();
      await back.tap();
      await expect(entry(dialog, name)).toHaveAttribute("aria-current", "page");
      await expect(dialog.locator('[aria-current="page"]')).toHaveCount(1);
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden();
    }
  });

  test("a page under a category has the drawn icon for all settings at the right of its way back", async ({ page }) => {
    await page.goto(url("/settings/watching"));
    const row = page.getByTestId("settings-back");
    await expect(row.getByRole("link", { name: "This browser" })).toBeVisible();
    const drawn = { x: 350, width: 18, height: 18 };
    expect(await row.getByRole("button", { name: "All settings" }).locator("svg").boundingBox()).toMatchObject(drawn);
  });

  test("the keyboard alone opens a category from the back link", async ({ page }) => {
    await page.goto(url("/settings/factory"));
    await page.getByTestId("settings-back").getByRole("button", { name: "All settings" }).focus();
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: "All settings" });
    await expect(entry(dialog, "Factory")).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(entry(dialog, "Projects")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(/\/settings\/projects$/);
  });
});
