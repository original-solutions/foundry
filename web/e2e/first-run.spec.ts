import { type APIRequestContext, expect, test, type Page } from "@playwright/test";

test.use({ storageState: { cookies: [], origins: [] } });

const api = (route: string) => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}${route}`;

type Item = { kind: string; todo: string };

type Held = Record<string, { gateway: { key: boolean; management: boolean; url?: string } | null }>;

type State = {
  records: { kind: string; deleted: boolean; body: { id: string; project?: string } }[];
  settings: { projects: { id: string; name: string }[] };
  accounts?: { email: string; identity: string; removed?: boolean }[];
};

const state = async (request: APIRequestContext) => (await (await request.get(api("/api/state"))).json()) as State;

async function removeProject(request: APIRequestContext, name: string) {
  await expect.soft
    .poll(
      async () => {
        const { records, settings } = await state(request);
        const project = settings.projects.find((p) => p.name === name);
        if (!project) return false;
        for (const r of records) {
          if (r.kind === "workspace" && !r.deleted && r.body.project === project.id) await request.post(api(`/api/workspaces/${r.body.id}/archive`), { data: { force: true } });
        }
        await request.post(api(`/api/projects/${project.id}/remove`));
        return true;
      },
      { timeout: 60_000 },
    )
    .toBe(false);
}

async function signOut(request: APIRequestContext) {
  await expect.soft
    .poll(
      async () => {
        const held = ((await state(request)).accounts ?? []).filter((a) => !a.removed && a.email === "first-run@example.com");
        for (const a of held) await request.post(api("/api/accounts/remove"), { data: { provider: "claude", identity: a.identity } });
        return held.length;
      },
      { timeout: 60_000 },
    )
    .toBe(0);
}

async function signIn(page: Page) {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/accounts`);
  await page.getByRole("button", { name: "Add account", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add account" });
  await dialog.getByRole("button", { name: "Open sign-in terminal", exact: true }).click();
  await expect(page.getByTestId("signed-in-modal")).toContainText("Signed in as first-run@example.com (Pro)", { timeout: 60_000 });
  await page.getByTestId("signed-in-modal").getByRole("button", { name: "Done", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
}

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

test("a repo git cannot read is added only on Add anyway, then that step is done and the task opens", async ({ page, request }) => {
  try {
    await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
    const repo = steps(page).nth(0);
    await repo.getByRole("textbox", { name: "Repo URL" }).fill("https://github.com/you/shop");
    await repo.getByRole("button", { name: "Add", exact: true }).click();
    await expect(repo.getByRole("alert")).toContainText("Foundry could not read that repo from this machine.", { timeout: 20_000 });
    await repo.getByRole("button", { name: "Add anyway", exact: true }).click();

    await expect(repo.getByRole("heading", { name: "Which repo should Claude work in? (done)", exact: true })).toBeVisible();
    await expect(repo).toContainText("shop");
    await expect(repo).toContainText("https://github.com/you/shop");
    await expect(repo).not.toHaveAttribute("aria-current", "step");
    const task = steps(page).nth(1);
    await expect(task.getByRole("heading", { name: "What should Claude work on?", exact: true })).toBeVisible();
    await expect(task).toHaveAttribute("aria-current", "step");
  } finally {
    await removeProject(request, "shop");
  }
});

test("signing in a Claude account from AI accounts lists it as Ready with its plan", async ({ page, request }) => {
  try {
    await signIn(page);

    const row = page.getByRole("listitem").filter({ has: page.getByTestId("account-email").getByText("first-run@example.com", { exact: true }) });
    await expect(row).toHaveCount(1);
    await expect(row.getByTestId("account-plan")).toHaveText("Pro");
    await expect(row.getByTestId("machine-chip")).toContainText("Ready");
  } finally {
    await signOut(request);
  }
});

test("a task started on the fresh app runs the fake agent's session steps on the signed-in account", async ({ page, request }) => {
  try {
    await signIn(page);
    const added = await request.post(api("/api/projects"), { data: { name: "local", repo: process.env.FOUNDRY_E2E_REPO } });
    expect(added.status()).toBe(201);

    await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
    await page.getByRole("textbox", { name: "What should Claude work on?" }).fill("fresh work");
    await page.getByRole("button", { name: "Start", exact: true }).click();

    await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
    const rows = page.getByTestId(`pane-${page.url().split("/").at(-1)}`).locator(".xterm-rows");
    await expect(rows).toContainText("fake agent ready", { timeout: 60_000 });
    await expect(rows).toContainText('PROMPT="fresh work"');
  } finally {
    await removeProject(request, "local");
    await signOut(request);
  }
});
