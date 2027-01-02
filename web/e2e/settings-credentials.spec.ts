import { expect, test, type Page } from "@playwright/test";

const TOKEN = "ghp_e2e_not_a_real_token";

const url = (path: string) => `${process.env.FOUNDRY_E2E_URL}${path}`;
const accounts = (page: Page) => page.getByRole("list", { name: "GitHub accounts" });
const access = (page: Page) => page.getByRole("list", { name: "Machine access" });

async function fillAccount(page: Page, login: string) {
  await page.getByRole("textbox", { name: "GitHub login" }).fill(login);
  await page.getByLabel("Personal access token").fill(TOKEN);
  await page.getByRole("button", { name: /^Add (token )?on 1 machine$/ }).click();
}

async function openPage(page: Page) {
  await page.goto(url("/settings/credentials"));
  await expect(page.getByRole("heading", { name: "Credentials", exact: true })).toBeVisible();
}

async function expectNothingSideways(page: Page) {
  const sideways = await page.evaluate(() =>
    [...document.querySelectorAll<HTMLElement>("main, main *, html, body")].filter((e) => !e.closest("nav") && e.scrollWidth > e.clientWidth + 1 && ["auto", "scroll", "visible"].includes(getComputedStyle(e).overflowX)).map((e) => `${e.tagName} ${e.className}`),
  );
  expect(sideways).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
}

test("add an account on this machine, find it stored after a reload, and offered in Settings → Projects", async ({ page }) => {
  test.setTimeout(240_000);
  const login = `e2e-${Date.now()}`;
  await openPage(page);
  await page.getByRole("button", { name: "Add account" }).click();
  await fillAccount(page, login);

  const machine = access(page).getByRole("listitem");
  await expect(machine).toHaveCount(1);
  await expect(machine).toContainText("Token saved");
  await expect(page.getByText("Token saved on 1 machine")).toBeVisible();
  const account = accounts(page).getByRole("button", { name: new RegExp(`^${login}`) });
  await expect(account).toContainText("Added to the fleet");
  await expect(account).toContainText("1 of 1");
  await expect(account.locator('[data-segment="confirmed"]')).toHaveCount(1);
  await expect(page.getByLabel("Personal access token")).toHaveCount(0);
  expect(await page.content()).not.toContain(TOKEN);
  expect(page.url()).not.toContain(TOKEN);
  expect(await page.evaluate(() => JSON.stringify([{ ...localStorage }, { ...sessionStorage }]))).not.toContain(TOKEN);

  await page.reload();
  await account.click();
  await expect(machine).toContainText("Token stored");
  await expect(account).toContainText("Available for project overrides");
  await expect(page.getByText("1 of 1 machines confirmed")).toBeVisible();

  await page.getByRole("link", { name: "Project login settings →" }).click();
  await expect(page).toHaveURL(/\/settings\/projects$/);
  const defaultLogin = page.getByRole("combobox", { name: "Default GitHub login" });
  await expect(defaultLogin).toBeEnabled({ timeout: 150_000 });
  await expect(defaultLogin.locator("option", { hasText: login })).toHaveCount(1);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  test("the accounts come first, the form is Share a token, and nothing scrolls sideways", async ({ page }) => {
    const long = `e2e-${Date.now()}`.padEnd(39, "w");
    await openPage(page);
    await page.getByRole("button", { name: "Add account" }).click();
    await expect(page.getByRole("heading", { name: "Share a token" })).toBeVisible();
    await expectNothingSideways(page);
    await fillAccount(page, long);

    await expect(access(page)).toContainText("Token saved");
    await expectNothingSideways(page);
    const list = (await accounts(page).boundingBox())!;
    const chosen = (await access(page).boundingBox())!;
    expect(list.y + list.height).toBeLessThanOrEqual(chosen.y);

    await page.getByRole("button", { name: "Add account" }).click();
    const back = page.getByTestId("settings-back");
    await expect(back.getByRole("button", { name: "All settings" })).toBeHidden();
    await back.getByRole("button", { name: "Credentials" }).click();
    await expect(access(page)).toBeVisible();
    await expect(back.getByRole("button", { name: "All settings" })).toBeVisible();

    for (const width of [718, 720, 740, 767]) {
      await page.setViewportSize({ width, height: 844 });
      await page.getByRole("button", { name: "Add account" }).click();
      await expect(page.getByRole("heading", { name: "Share a token" })).toBeVisible();
      const menuShown = width >= 720;
      await expect(accounts(page)).toBeVisible({ visible: menuShown });
      await expect(back.getByRole("button", { name: "Credentials" })).toBeVisible({ visible: !menuShown });
      await page.getByRole("button", { name: "Cancel" }).click();
      await expect(access(page)).toBeVisible();
    }
  });
});

test("store a token for another service on this machine, see it stored from the machine's own report, and remove it", async ({ page }) => {
  const host = `e2e-${Date.now()}.example.org`;
  const token = `e2e-not-a-real-token-${Date.now()}`;
  const bodies: Promise<string>[] = [];
  const frames: string[] = [];
  page.on("response", (response) => bodies.push(response.text().catch(() => "")));
  page.on("websocket", (socket) => socket.on("framereceived", ({ payload }) => frames.push(payload.toString())));
  await openPage(page);

  await page.getByRole("heading", { name: "GitHub", exact: true }).getByRole("button").click();
  await page.getByRole("menuitemradio", { name: /^Other services/ }).click();
  await expect(page.getByText("Store a token for a service by hostname.")).toBeVisible();
  await page.getByRole("button", { name: "Add service" }).click();
  await page.getByRole("textbox", { name: "Service hostname" }).fill(host.toUpperCase());
  await page.getByLabel("Access token").fill(token);
  await page.getByRole("button", { name: "Add token on 1 machine" }).click();

  const machine = access(page).getByRole("listitem");
  const service = page.getByRole("list", { name: "Other services" }).getByRole("button", { name: new RegExp(`^${host}`) });
  await expect(machine).toContainText("Token saved");
  await expect(service).toContainText("1 of 1");

  await page.reload();
  await page.getByRole("heading", { name: "GitHub", exact: true }).getByRole("button").click();
  await page.getByRole("menuitemradio", { name: /^Other services/ }).click();
  await service.click();
  await expect(machine).toContainText("Token stored");
  await expect(page.getByText("1 of 1 machines confirmed")).toBeVisible();

  await machine.getByRole("button", { name: /^Remove token from / }).click();
  await expect(machine).toContainText(/Remove this token from .+\?/);
  await machine.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(machine).toContainText("No token");
  await expect(machine.getByRole("button", { name: /^Remove token from / })).toHaveCount(0);
  await expect(service).toHaveCount(0);

  await page.reload();
  await page.getByRole("heading", { name: "GitHub", exact: true }).getByRole("button").click();
  await page.getByRole("menuitemradio", { name: /^Other services/ }).click();
  await expect(service).toHaveCount(0);

  const read = [...(await Promise.all(bodies)), ...frames];
  expect(frames.some((frame) => frame.includes(`service:${host}`))).toBe(true);
  expect(read.filter((body) => body.includes(token))).toEqual([]);
  expect(await page.content()).not.toContain(token);
});
