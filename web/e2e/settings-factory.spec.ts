import { expect, test, type Page } from "@playwright/test";

const openFactory = async (page: Page) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/factory`);
  await expect(page.getByRole("spinbutton", { name: "Runs at once" })).toHaveValue(/^\d+$/);
};
const bar = (page: Page) => page.getByRole("region", { name: "Unsaved changes" });
const save = async (page: Page) => {
  await bar(page).getByRole("button", { name: /^Save/ }).click();
  await expect(bar(page)).toHaveCount(0);
};

test("Settings → Factory keeps Runs at once and Hold back across a reload, and turning claiming off greys its banner", async ({ page }) => {
  await openFactory(page);
  const runs = page.getByRole("spinbutton", { name: "Runs at once" });
  const hold = page.getByRole("combobox", { name: "Hold back" });
  const claiming = page.getByRole("switch", { name: "Claim new issues" });
  const banner = page.locator('[data-land="paused"]');
  const before = { runs: await runs.inputValue(), hold: await hold.inputValue() };
  const raised = String(Number(before.runs) + 2);
  await expect(claiming).toBeChecked();
  await expect(banner).toContainText("looks for issues every");
  const green = await banner.evaluate((one) => getComputedStyle(one).backgroundColor);

  await runs.fill(raised);
  await hold.selectOption("defer_bulk");
  await claiming.click();
  await save(page);
  try {
    await page.reload();
    await expect(runs).toHaveValue(raised);
    await expect(hold).toHaveValue("defer_bulk");
    await expect(claiming).not.toBeChecked();
    await expect(banner.getByText("Active runs will finish.").filter({ visible: true })).toHaveCount(1);
    await expect(banner).not.toContainText("looks for issues every");
    expect(await banner.evaluate((one) => getComputedStyle(one).backgroundColor)).not.toBe(green);
  } finally {
    await openFactory(page);
    await runs.fill(before.runs);
    await hold.selectOption(before.hold);
    if (!(await claiming.isChecked())) await claiming.click();
    if (await bar(page).count()) await save(page);
  }
});

test.describe("Settings → Factory on a phone", () => {
  test.use({ viewport: { width: 390, height: 1307 } });

  test("follows the drawn order with no sideways scroll, and opens a row's help in place", async ({ page }) => {
    await openFactory(page);
    const content = page.getByTestId("settings-content");
    const title = content.getByRole("heading", { name: "Factory", exact: true }).first();
    const regions = ["Runs", "When the model pool is spent", "Timing", "Related settings", "Build agent", "Status"].map((name) => content.getByRole("region", { name, exact: true }));
    const parts = [title, content.locator('[data-land="paused"]'), ...regions, content.getByRole("complementary", { name: "Right now" }), content.getByText("The exception is a new model or effort"), content.getByText("How every machine runs work.")];
    const tops = await Promise.all(parts.map(async (part) => (await part.boundingBox())!.y));
    expect(tops).toEqual([...tops].sort((a, b) => a - b));
    expect(await content.evaluate((pane) => pane.scrollWidth - pane.clientWidth)).toBe(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBe(0);
    expect(await content.evaluate((pane) => [...pane.querySelectorAll<HTMLElement>("*")].filter((one) => one.getBoundingClientRect().right > window.innerWidth).length)).toBe(0);

    const help = page.getByText("How many runs build at the same time across the fleet.");
    await expect(help).toBeHidden();
    await page.getByRole("button", { name: "About Runs at once" }).click();
    await expect(help).toBeVisible();
  });

  test("keeps the box of a text field, which has no chevron to show it can be typed in", async ({ page }) => {
    await openFactory(page);
    await page.getByRole("combobox", { name: "Build agent" }).selectOption("codex");
    const model = page.getByRole("textbox", { name: "Codex model" });
    await expect(model).toBeVisible();
    const look = await model.evaluate((input) => {
      const { outlineColor, outlineStyle, backgroundColor } = getComputedStyle(input);
      return { outlineColor, outlineStyle, backgroundColor };
    });
    expect(look.outlineStyle).toBe("solid");
    expect(look.outlineColor).not.toBe("rgba(0, 0, 0, 0)");
    expect(look.backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
    await bar(page).getByRole("button", { name: "Discard" }).click();
  });
});

test.describe("Settings → Factory on a short phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("keeps the unsaved changes in view beside the field being edited", async ({ page }) => {
    await openFactory(page);
    const minutes = page.getByRole("spinbutton", { name: "Feedback minutes" });
    await minutes.scrollIntoViewIfNeeded();
    await minutes.fill("11");
    await expect(bar(page)).toBeInViewport();
    await expect(bar(page).getByRole("button", { name: /^Save/ })).toBeInViewport();
    await expect(minutes).toBeInViewport();
    await bar(page).getByRole("button", { name: "Discard" }).click();
    await expect(bar(page)).toHaveCount(0);
  });
});

const ORDERED = ["Runs", "When the model pool is spent", "Timing", "Related settings", "Build agent", "Status"];

for (const [screen, width] of [["a phone", 390], ["a tablet", 800], ["a small laptop", 1024]] as const) {
  test.describe(`Settings → Factory on ${screen}`, () => {
    test.use({ viewport: { width, height: 900 } });

    test("is read and tabbed through in the order it is drawn", async ({ page }) => {
      await openFactory(page);
      const content = page.getByTestId("settings-content");
      await page.getByRole("spinbutton", { name: "Runs at once" }).fill("9");
      await expect(content.getByRole("region", { name: "Build agent", exact: true })).toBeVisible();
      await expect(content.getByText("The exception is a new model or effort")).toBeVisible();
      const parts = await content.evaluate((pane) =>
        [...pane.querySelectorAll<HTMLElement>("h2, h3, p, a, button, input, select, [role=switch]")]
          .filter((one) => one.checkVisibility() && one.getBoundingClientRect().height > 1 && !one.closest('[aria-label="Unsaved changes"]'))
          .map((one) => ({ text: (one.getAttribute("aria-label") ?? one.textContent ?? "").slice(0, 40), top: one.getBoundingClientRect().top, bottom: one.getBoundingClientRect().bottom })),
      );
      expect(parts.length).toBeGreaterThan(20);
      expect(parts.filter((part, at) => at > 0 && part.bottom <= parts[at - 1]!.top)).toEqual([]);

      const regions = await content.getByRole("region").evaluateAll((all) => all.map((one) => document.getElementById(one.getAttribute("aria-labelledby") ?? "")?.textContent));
      expect(regions.filter((name) => ORDERED.includes(name ?? ""))).toEqual(ORDERED);

      await page.getByRole("button", { name: "Raise Feedback minutes" }).focus();
      await page.keyboard.press("Tab");
      await expect(page.getByRole("link", { name: "Project overrides" })).toBeFocused();
      await page.keyboard.press("Tab");
      await expect(page.getByRole("link", { name: "Machine limits" })).toBeFocused();
      await page.keyboard.press("Shift+Tab");
      await page.keyboard.press("Shift+Tab");
      await expect(page.getByRole("button", { name: "Raise Feedback minutes" })).toBeFocused();
      await bar(page).getByRole("button", { name: "Discard" }).click();
    });
  });
}

test("Settings → Factory keeps an unsaved edit when the window is narrowed and widened again", async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await openFactory(page);
  const runs = page.getByRole("spinbutton", { name: "Runs at once" });
  const related = page.getByRole("region", { name: "Related settings" });
  await runs.fill("9");
  for (const width of [1024, 390, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(related).toHaveCount(1);
    await expect(runs).toHaveValue("9");
  }
  await bar(page).getByRole("button", { name: "Discard" }).click();
});

for (const [screen, width, last] of [["a phone", 390, "How every machine runs work."], ["a small laptop", 1024, "The exception is a new model or effort"], ["a wide screen", 1440, undefined]] as const) {
  test.describe(`Settings → Factory scrolled to its end on ${screen}`, () => {
    test.use({ viewport: { width, height: 500 } });

    test("keeps the unsaved changes in view under every part of the page", async ({ page }) => {
      await openFactory(page);
      const content = page.getByTestId("settings-content");
      const gates = page.getByRole("spinbutton", { name: "Max gates" });
      await gates.fill("9");
      const saveButton = bar(page).getByRole("button", { name: /^Save/ });
      const end = last ? content.getByText(last) : content.getByRole("region", { name: "Status", exact: true });
      await end.evaluate((one) => one.scrollIntoView({ block: "center" }));
      await expect(gates).not.toBeInViewport();
      await expect(end).toBeInViewport();
      await expect(bar(page)).toBeInViewport({ ratio: 1 });
      await expect(saveButton).toBeInViewport({ ratio: 1 });

      await content.evaluate((pane) => {
        for (let one: Element | null = pane; one; one = one.parentElement) one.scrollTop = one.scrollHeight;
      });
      await expect(bar(page)).toBeInViewport({ ratio: 1 });
      await expect(saveButton).toBeInViewport({ ratio: 1 });
      const [above, below] = await Promise.all([end.boundingBox(), bar(page).boundingBox()]);
      expect(below!.y).toBeGreaterThanOrEqual(above!.y + above!.height);
      await bar(page).getByRole("button", { name: "Discard" }).click();
      await expect(bar(page)).toHaveCount(0);
    });
  });
}
