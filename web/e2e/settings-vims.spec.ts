import { expect, test, type Locator, type Page } from "@playwright/test";
import { vimsPage } from "./settings-vims-fixture";
import { openSettings, settingsTest, themes } from "./settings-visual";

const url = (path: string) => `${process.env.FOUNDRY_E2E_URL}${path}`;
const PHONE = { width: 390, height: 844 };
const card = (scope: Page | Locator) => scope.getByRole("region", { name: "Pool capacity" });

const fits = (page: Page) => page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth);

const inside = (card: Locator) =>
  card.evaluate((element) => {
    const frame = element.getBoundingClientRect();
    return [...element.querySelectorAll("*")].filter((part) => {
      const box = part.getBoundingClientRect();
      return box.width > 1 && (box.left < frame.left - 1 || box.right > frame.right + 1 || box.bottom > frame.bottom + 1);
    }).length;
  });

test("a changed vCPU limit shows in the card and the menu's caption, and stays after a reload", async ({ page }) => {
  const caption = page.getByRole("navigation", { name: "Settings" }).getByRole("link", { name: /^Vims/ });
  await page.goto(url("/settings/integrations/vims"));
  const limit = page.getByLabel("vCPU limit", { exact: true });
  const before = await limit.inputValue();
  const save = async (to: string) => {
    await limit.fill(to);
    await page.getByRole("button", { name: /^Save/ }).click();
    await expect(page.getByRole("region", { name: "Unsaved changes" })).toHaveCount(0);
  };
  const shows = async (wanted: string) => {
    await expect(card(page).getByText(`0 of ${wanted} vCPU in use`)).toBeVisible();
    await expect(caption).toContainText(`${wanted} vCPU`);
    await expect(limit).toHaveValue(wanted);
  };
  await shows(before);
  await save("13");
  await shows("13");
  await page.reload();
  await shows("13");
  await save(before);
  await shows(before);
});

test("Project overflow opens Settings → Projects", async ({ page }) => {
  await page.goto(url("/settings/integrations/vims"));
  await page.getByRole("link", { name: "Project overflow" }).click();
  await expect(page).toHaveURL(url("/settings/projects"));
});

const drawn = settingsTest({
  frames: [],
  ...vimsPage([
    [2406, 2],
    [2412, 2],
  ]),
});

for (const theme of themes) {
  drawn(`${theme}: at 390 wide the page keeps the phone frame's order and sizes`, async ({ page, guard }) => {
    await page.setViewportSize(PHONE);
    const pane = await openSettings(page, guard, theme, "/settings/integrations/vims");
    await expect(card(pane).getByText("4 of 8 vCPU in use")).toBeVisible();
    const tokens = pane.getByRole("list", { name: "Vims token on each machine" });
    const overflow = pane.getByRole("link", { name: "Project overflow" });
    const parts: [Locator, { x: number; width: number; height: number }][] = [
      [card(pane), { x: 16, width: 358, height: 0 }],
      [pane.getByLabel("Login", { exact: true }), { x: 16, width: 358, height: 49 }],
      [pane.getByLabel("vCPU limit", { exact: true }), { x: 16, width: 358, height: 49 }],
      [pane.locator('[data-land="relay"]'), { x: 16, width: 358, height: 69 }],
      [tokens, { x: 16, width: 358, height: 378 }],
      [overflow, { x: 16, width: 358, height: 46 }],
    ];
    let last = 0;
    for (const [part, wanted] of parts) {
      const box = (await part.boundingBox())!;
      expect(box.y).toBeGreaterThan(last);
      last = box.y + box.height - 1;
      expect(Math.abs(box.x - wanted.x)).toBeLessThanOrEqual(1);
      expect(Math.abs(box.width - wanted.width)).toBeLessThanOrEqual(2);
      if (wanted.height > 0) expect(Math.abs(box.height - wanted.height)).toBeLessThanOrEqual(2);
    }
    expect(await fits(page)).toBe(true);
    await page.setViewportSize({ ...PHONE, height: 1480 });
    await page.screenshot({ path: test.info().outputPath(`mobile-vims-${theme}.png`), fullPage: true });
  });
}

for (const width of [1440, 390]) {
  drawn(`a link reached with the keyboard shows its focus at ${width} wide`, async ({ page, guard }) => {
    await page.setViewportSize({ width, height: 900 });
    const pane = await openSettings(page, guard, "dark", "/settings/integrations/vims");
    await pane.getByLabel("Login", { exact: true }).focus();
    const ring = (link: Locator, after = false) =>
      link.evaluate((element, pseudo) => {
        const style = getComputedStyle(element, pseudo ? "::after" : undefined);
        return pseudo ? style.boxShadow : `${style.outlineStyle} ${style.outlineWidth}`;
      }, after);
    const token = pane.getByRole("list", { name: "Vims token on each machine" }).getByRole("link").first();
    const before = await ring(token, width === 390);
    for (let at = 0; at < 3; at += 1) await page.keyboard.press("Tab");
    await expect(token).toBeFocused();
    if (width === 390) expect(await ring(token, true)).not.toBe(before);
    else expect(await ring(token)).toBe("solid 2px");
    const overflow = pane.getByRole("link", { name: "Project overflow" });
    await overflow.focus();
    expect(await ring(overflow)).toBe("solid 2px");
  });
}

drawn("at 390 wide a changed field is marked at its edge and its input stays in place", async ({ page, guard }) => {
  await page.setViewportSize(PHONE);
  const pane = await openSettings(page, guard, "dark", "/settings/integrations/vims");
  const limit = pane.getByLabel("vCPU limit", { exact: true });
  const edge = () =>
    pane.locator('[data-land="vcpu_limit"]').evaluate((element) => {
      const style = getComputedStyle(element);
      return { width: style.borderLeftWidth, colour: style.borderLeftColor };
    });
  const before = { edge: await edge(), box: await limit.boundingBox() };
  await limit.fill("12");
  await expect.poll(async () => (await edge()).colour).not.toBe(before.edge.colour);
  expect((await edge()).width).toBe("2px");
  const after = (await limit.boundingBox())!;
  expect(after.x).toBe(before.box!.x);
  expect(after.width).toBe(before.box!.width);
  expect(await fits(page)).toBe(true);
});

const over = settingsTest({
  frames: [],
  ...vimsPage(
    Array.from({ length: 9 }, (_, at): [number, number] => [2401 + at, 4]),
    4,
  ),
});

for (const width of [1440, 768, 390]) {
  over(`use above the limit stays inside the card at ${width} wide, with a full bar`, async ({ page, guard }) => {
    await page.setViewportSize({ width, height: 900 });
    const pane = await openSettings(page, guard, "dark", "/settings/integrations/vims");
    await expect(card(pane).getByText("36 of 4 vCPU in use")).toBeVisible();
    const bar = (await card(pane).getByRole("meter").boundingBox())!;
    const ends = await card(pane).locator("[data-part]").evaluateAll((all) => [all[0]!.getBoundingClientRect().left, all.at(-1)!.getBoundingClientRect().right]);
    expect(Math.abs(ends[0]! - bar.x)).toBeLessThanOrEqual(1);
    expect(Math.abs(ends[1]! - bar.x - bar.width)).toBeLessThanOrEqual(1);
    expect(await inside(card(pane))).toBe(0);
    expect(await fits(page)).toBe(true);
  });
}
