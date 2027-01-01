import { expect, test, type APIRequestContext, type Page } from "@playwright/test";

const KEY = "sk-e2e-not-a-real-key";
const LABELS = ["Dialog sign-in", "Dialog endpoint"];

type Held = { provider: string; identity: string; email: string; removed?: boolean };

const api = (path: string) => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}${path}`;
const dialog = (page: Page) => page.getByRole("dialog");
const listed = (page: Page) => page.getByRole("list", { name: "Codex accounts" });

async function held(request: APIRequestContext) {
  const { accounts } = (await (await request.get(api("/api/state"))).json()) as { accounts?: Held[] };
  return (accounts ?? []).filter((a) => !a.removed && LABELS.includes(a.email));
}

async function choose(page: Page, field: string, option: string) {
  await dialog(page).getByRole("button", { name: field }).click();
  await page.getByRole("menuitemradio", { name: option, exact: true }).click();
  await expect(page.getByRole("menu")).toHaveCount(0);
}

async function openOn(page: Page, provider: string) {
  await page.getByRole("button", { name: "Add account", exact: true }).click();
  await choose(page, "Provider", provider);
}

test.afterEach(async ({ request }) => {
  await expect
    .poll(async () => {
      const left = await held(request);
      for (const { provider, identity } of left) await request.post(api("/api/accounts/remove"), { data: { provider, identity } });
      return left.length;
    }, { timeout: 60_000 })
    .toBe(0);
});

test("a Codex sign-in, then an endpoint on one machine, are both in the list after a reload", async ({ page }) => {
  test.setTimeout(180_000);
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/accounts`);

  await openOn(page, "Codex");
  await dialog(page).getByRole("textbox", { name: "Label" }).fill(LABELS[0]);
  await dialog(page).getByRole("button", { name: "Sign in with a device code", exact: true }).click();
  const signedIn = page.getByTestId("signed-in-modal");
  await expect(signedIn).toContainText(`Signed in as ${LABELS[0]}`, { timeout: 60_000 });
  await signedIn.getByRole("button", { name: "Done", exact: true }).click();
  await expect(dialog(page)).toHaveCount(0);

  await openOn(page, "Codex");
  await choose(page, "Account type", "Endpoint");
  await dialog(page).getByRole("textbox", { name: "Label" }).fill(LABELS[1]);
  await dialog(page).getByRole("textbox", { name: "Endpoint URL" }).fill("https://endpoint.invalid/v1");
  const key = dialog(page).locator("input[type=password]");
  await key.fill(KEY);
  await dialog(page).getByRole("button", { name: "Machine" }).click();
  await page.getByRole("menuitemcheckbox").first().click();
  await page.keyboard.press("Escape");
  await dialog(page).getByRole("button", { name: "Add account", exact: true }).click();
  await expect(dialog(page)).toContainText("Endpoint stored.");
  await expect(key).toHaveValue("");
  expect(await page.content()).not.toContain(KEY);
  await dialog(page).getByRole("button", { name: "Done", exact: true }).click();

  await page.reload();
  for (const label of LABELS) await expect(listed(page)).toContainText(label);
});

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });

  for (const [provider, kind, last] of [
    ["Codex", "Endpoint", "Add account"],
    ["Codex", "Sign-in", "Sign in with a device code"],
    ["Grok", undefined, "Sign in"],
  ] as const) {
    test(`the ${provider} ${kind ?? "sign-in"} form fits the width, and its last button can be reached`, async ({ page }) => {
      await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/accounts`);
      await openOn(page, provider);
      if (kind) await dialog(page).getByRole("radio", { name: kind, exact: true }).click();

      const button = dialog(page).getByRole("button").last();
      await expect(button).toHaveText(last);
      await button.scrollIntoViewIfNeeded();
      await expect(button).toBeInViewport({ ratio: 1 });

      const sideways = await dialog(page).evaluate((modal) =>
        [modal, ...modal.querySelectorAll<HTMLElement>("*")].filter((e) => e.scrollWidth > e.clientWidth + 1 && ["auto", "scroll", "visible"].includes(getComputedStyle(e).overflowX) && getComputedStyle(e).display !== "inline").map((e) => `${e.tagName} ${e.className}`),
      );
      expect(sideways).toEqual([]);
      const past = await dialog(page).evaluate((modal) => [...modal.querySelectorAll("*")].filter((e) => e.getBoundingClientRect().right > 390.5).map((e) => `${e.tagName} ${e.textContent}`));
      expect(past).toEqual([]);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
    });
  }
});
