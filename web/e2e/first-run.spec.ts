import { expect, test, type Page } from "@playwright/test";

test.use({ storageState: { cookies: [], origins: [] } });

const api = (route: string) => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}${route}`;

type Item = { kind: string; todo: string };

type Held = Record<string, { gateway: { key: boolean; management: boolean; url?: string } | null }>;

const gettingStarted = (page: Page) => page.getByRole("list", { name: "Getting started" });

const steps = (page: Page) => gettingStarted(page).locator(":scope > li");

test("a fresh app's home page is the first-run list, asking for the repo first", async ({ page }) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await expect(gettingStarted(page)).toBeVisible();
  const repo = steps(page).nth(0);
  await expect(repo.getByRole("heading", { name: "Which repo should Claude work in?", exact: true })).toBeVisible();
  await expect(repo).toHaveAttribute("aria-current", "step");
  await expect(repo.getByRole("textbox", { name: "Repo URL" })).toBeVisible();
  await expect(repo.getByRole("button", { name: "Add", exact: true })).toBeVisible();
});

test("with no gateway, the attention list says Claude Code is logged out and names claude auth login, and raises no gateway alert", async ({ request }) => {
  let items: Item[] = [];
  await expect
    .poll(
      async () => {
        items = ((await (await request.get(api("/api/attention"))).json()) as { items: Item[] }).items;
        return items.map((item) => item.kind);
      },
      { timeout: 60_000 },
    )
    .toContain("claude_logged_out");
  expect(items.find((item) => item.kind === "claude_logged_out")?.todo).toContain("claude auth login");
  expect(items.map((item) => item.kind)).not.toContain("gateway_unhealthy");
});

test("the fresh machine holds no gateway key and has no gateway URL", async ({ request }) => {
  const { me } = (await (await request.get(api("/api/machines"))).json()) as { me: string };
  const gateway = async () => {
    const { held } = (await (await request.get(api("/api/state"))).json()) as { held?: Held };
    return held?.[me]?.gateway;
  };
  await expect.poll(gateway, { timeout: 60_000 }).toEqual({ key: false, management: false });
});

test("adding an https://github.com/ repo on the first-run list marks that step done and moves on to the task", async ({ page }) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  const repo = steps(page).nth(0);
  await repo.getByRole("textbox", { name: "Repo URL" }).fill("https://github.com/you/shop");
  await repo.getByRole("button", { name: "Add", exact: true }).click();

  await expect(repo.getByRole("heading", { name: "Which repo should Claude work in? (done)", exact: true })).toBeVisible();
  await expect(repo).toContainText("shop");
  await expect(repo).toContainText("https://github.com/you/shop");
  await expect(repo).not.toHaveAttribute("aria-current", "step");
  const task = steps(page).nth(1);
  await expect(task.getByRole("heading", { name: "What should Claude work on?", exact: true })).toBeVisible();
  await expect(task).toHaveAttribute("aria-current", "step");
});

test("signing in a Claude account from AI accounts lists it as Ready with its plan", async ({ page }) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/accounts`);
  await page.getByRole("button", { name: "Add Claude account", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add Claude account" });
  await dialog.getByRole("button", { name: "Open sign-in terminal", exact: true }).click();
  await expect(page.getByTestId("signed-in-modal")).toContainText("Signed in as first-run@example.com (Pro)", { timeout: 60_000 });
  await page.getByTestId("signed-in-modal").getByRole("button", { name: "Done", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  const row = page.getByRole("listitem").filter({ has: page.getByTestId("account-email").getByText("first-run@example.com", { exact: true }) });
  await expect(row).toHaveCount(1);
  await expect(row.getByTestId("account-plan")).toHaveText("Pro");
  await expect(row.getByTestId("machine-chip")).toContainText("Ready");
});
