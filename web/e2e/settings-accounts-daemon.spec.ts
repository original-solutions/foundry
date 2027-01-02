import { expect, test, type APIRequestContext, type Page } from "@playwright/test";

const KEY = "sk-e2e-not-a-real-key";
const LABELS = ["Table first", "Table second"];

type Held = { provider: string; identity: string; email: string; removed?: boolean };

const api = (path: string) => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}${path}`;
const ui = (path: string) => `${process.env.FOUNDRY_E2E_URL}${path}`;
const dialog = (page: Page) => page.getByRole("dialog");
const listed = (page: Page) => page.getByRole("list", { name: "Codex accounts" }).getByTestId("account-email");
const account = (page: Page, label: string) => page.getByRole("list", { name: "Codex accounts" }).getByRole("listitem").filter({ has: page.getByTestId("account-email").getByText(label, { exact: true }) });
const cell = (page: Page, label: string) => account(page, label).getByRole("button", { name: `${label} on e2e-machine: ` });

async function held(request: APIRequestContext) {
  const { accounts } = (await (await request.get(api("/api/state"))).json()) as { accounts?: Held[] };
  return (accounts ?? []).filter((a) => !a.removed && LABELS.includes(a.email));
}

async function choose(page: Page, field: string, option: string) {
  await dialog(page).getByRole("button", { name: field }).click();
  await page.getByRole("menuitemradio", { name: option, exact: true }).click();
  await expect(page.getByRole("menu")).toHaveCount(0);
}

async function add(page: Page, label: string) {
  await page.getByRole("button", { name: "Add account", exact: true }).click();
  await choose(page, "Provider", "Codex");
  await choose(page, "Account type", "Endpoint");
  await dialog(page).getByRole("textbox", { name: "Label" }).fill(label);
  await dialog(page).getByRole("textbox", { name: "Endpoint URL" }).fill("https://endpoint.invalid/v1");
  await dialog(page).locator("input[type=password]").fill(KEY);
  await dialog(page).getByRole("button", { name: "Machine" }).click();
  await page.getByRole("menuitemcheckbox").first().click();
  await page.keyboard.press("Escape");
  await dialog(page).getByRole("button", { name: "Add account", exact: true }).click();
  await expect(dialog(page)).toContainText("Endpoint stored.");
  await dialog(page).getByRole("button", { name: "Done", exact: true }).click();
  await expect(dialog(page)).toHaveCount(0);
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

test("the first choice follows the order and leaves an account turned off on Account access", async ({ page }) => {
  test.setTimeout(180_000);
  await page.goto(ui("/settings/accounts"));
  for (const label of LABELS) await add(page, label);
  await expect(listed(page)).toHaveCount(2);
  const [first, second] = await listed(page).allTextContents();
  expect([first, second].sort()).toEqual([...LABELS].sort());
  await expect(cell(page, first)).toHaveAccessibleName(/: First choice$/);
  await expect(cell(page, second)).toHaveAccessibleName(/: Not in use$/);

  await account(page, second).getByRole("button", { name: "Drag to reorder" }).press("ArrowUp");
  await expect(cell(page, second)).toHaveAccessibleName(/: First choice$/);
  await page.reload();
  await expect(cell(page, second)).toHaveAccessibleName(/: First choice$/);
  await expect(cell(page, first)).toHaveAccessibleName(/: Not in use$/);

  await page.getByRole("link", { name: "Provider access" }).click();
  await expect(page).toHaveURL(ui("/settings/accounts/access"));
  const use = page.getByRole("switch", { name: `Use Codex ${second}`, exact: true });
  await use.click();
  await expect(use).not.toBeChecked();

  await page.goto(ui("/settings/accounts"));
  await expect(cell(page, first)).toHaveAccessibleName(/: First choice$/);
  await expect(account(page, second)).toHaveCount(0);
  await expect(page.getByRole("link", { name: "1 disabled" })).toBeVisible();
});
