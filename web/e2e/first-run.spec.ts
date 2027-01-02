import { type APIRequestContext, expect, test, type Page } from "@playwright/test";

test.use({ storageState: { cookies: [], origins: [] } });

const api = (route: string) => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}${route}`;

type Item = { kind: string; todo: string };

type Held = Record<string, { gateway: { key: boolean; management: boolean; url?: string } | null }>;

type State = {
  records: { kind: string; deleted: boolean; body: { id: string; project?: string } }[];
  settings: { projects: { id: string; name: string; login?: string }[] };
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
  const dialog = page.getByRole("dialog", { name: "Sign in to Claude" });
  await dialog.getByRole("button", { name: "Open terminal", exact: true }).click();
  await expect(page.getByTestId("signed-in-modal")).toContainText("Signed in as first-run@example.com (Pro)", { timeout: 60_000 });
  await page.getByTestId("signed-in-modal").getByRole("button", { name: "Done", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
}

const LONG = { owner: "firstrunorganisationwithalongloginname", name: "arepowhosenamehasnobreakinitanywhereandislongerthanaphoneiswide" };

const gettingStarted = (page: Page) => page.getByRole("list", { name: "Getting started" });

const steps = (page: Page) => gettingStarted(page).locator(":scope > li");

async function expectFitsAPhone(page: Page) {
  const desktop = page.viewportSize();
  await page.setViewportSize({ width: 390, height: 844 });
  for (const colorScheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme });
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
    const sideways = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLElement>("main, main *, html, body")]
        .filter((e) => e.scrollWidth > e.clientWidth + 1 && ["auto", "scroll"].includes(getComputedStyle(e).overflowX))
        .map((e) => `${e.tagName} ${e.className}`),
    );
    expect(sideways, colorScheme).toEqual([]);
  }
  await page.emulateMedia({ colorScheme: null });
  if (desktop) await page.setViewportSize(desktop);
}

test("a fresh app's home page is the first-run list, asking for the Claude sign-in first", async ({ page }) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await expect(gettingStarted(page)).toBeVisible();
  await expect(steps(page).getByRole("heading", { level: 3 })).toHaveText(["Sign in to Claude", "Sign in to GitHub", "Pick a repo", "Start your first task"]);
  const claude = steps(page).nth(0);
  await expect(claude).toHaveAttribute("aria-current", "step");
  await expect(claude.getByRole("button", { name: "Sign in to Claude", exact: true })).toBeVisible();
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

test("a repo git cannot read is added by address only on Add anyway, then that step is done and the task opens", async ({ page, request }) => {
  try {
    await signIn(page);
    await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
    await page.getByRole("button", { name: "Use a repo address instead", exact: true }).click();
    const repo = steps(page).nth(2);
    const releaseAdd = await hold(page, "**/api/projects");
    await repo.getByRole("textbox", { name: "Repo URL" }).fill(`https://github.com/you/${LONG.name}`);
    await repo.getByRole("button", { name: "Add", exact: true }).click();
    await expect(repo.getByText(`Adding ${LONG.name} to the fleet…`)).toBeVisible();
    await expectFitsAPhone(page);
    releaseAdd();
    await expect(repo.getByRole("alert")).toContainText("Foundry could not read that repo from this machine.", { timeout: 20_000 });
    await expectFitsAPhone(page);
    await repo.getByRole("textbox", { name: "Repo URL" }).fill("https://github.com/you/shop");
    await expect(repo.getByRole("alert")).toHaveCount(0);
    await repo.getByRole("button", { name: "Add", exact: true }).click();
    await expect(repo.getByRole("alert")).toContainText("Foundry could not read that repo from this machine.", { timeout: 20_000 });
    await repo.getByRole("button", { name: "Add anyway", exact: true }).click();

    await expect(repo.getByRole("heading", { name: "Pick a repo (done)", exact: true })).toBeVisible();
    await expect(repo).toContainText("https://github.com/you/shop");
    await expect(repo).not.toHaveAttribute("aria-current", "step");
    const task = steps(page).nth(3);
    await expect(task).toHaveAttribute("aria-current", "step");
    await expect(task.getByRole("textbox", { name: "What should Claude work on?" })).toHaveValue("");
  } finally {
    await removeProject(request, "shop");
    await signOut(request);
  }
});

test("signing in a Claude account from AI accounts makes it the first choice, with its plan", async ({ page, request }) => {
  try {
    await signIn(page);

    const row = page.getByRole("listitem").filter({ has: page.getByTestId("account-email").getByText("first-run@example.com", { exact: true }) });
    await expect(row).toHaveCount(1);
    await expect(row.getByTestId("account-plan")).toHaveText("Pro");
    await expect(row.getByTestId("account-cell")).toHaveAccessibleName(/: First choice$/);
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

async function hold(page: Page, url: string): Promise<() => void> {
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route(url, async (route) => {
    if (route.request().method() === "POST") await held;
    await route.continue();
  });
  return release;
}

test("signed out of both, the four steps end in a Working session on the picked repo whose first prompt is the setup task", async ({ page, request }) => {
  const current = (n: number) => expect(steps(page).nth(n)).toHaveAttribute("aria-current", "step", { timeout: 60_000 });
  try {
    await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
    await current(0);
    await expectFitsAPhone(page);
    await steps(page).nth(0).getByRole("button", { name: "Sign in to Claude", exact: true }).click();
    await page.getByRole("dialog", { name: "Sign in to Claude" }).getByRole("button", { name: "Open terminal", exact: true }).click();

    await current(1);
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(steps(page).nth(0)).toContainText("first-run@example.com");
    const github = steps(page).nth(1).getByRole("button", { name: "Sign in with GitHub", exact: true });
    await expectFitsAPhone(page);
    await expect(github).toBeFocused();
    await github.press("Enter");

    await current(2);
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(steps(page).nth(1)).toContainText("first-run");
    const search = steps(page).nth(2).getByRole("combobox", { name: "Search repos" });
    await expect(search).toBeFocused();
    await expect(steps(page).nth(2).getByRole("option")).toHaveText(["first-run/shopPrivate", "first-run/blank", "first-run-labs/site", `${LONG.owner}/${LONG.name}Private`]);
    await expectFitsAPhone(page);
    await page.route("**/github/repo-config", (route) => route.fulfill({ json: { state: "empty" } }), { times: 1 });
    await search.fill(LONG.name);
    await search.press("Enter");
    await expect(steps(page).nth(2)).toContainText(`${LONG.name} has no commits yet. Push one, then pick it again.`);
    await expectFitsAPhone(page);
    const releaseAdd = await hold(page, "**/api/projects");
    const releaseDownload = await hold(page, "**/api/projects/*/download");
    await search.fill(LONG.name);
    await search.press("Enter");
    await expect(steps(page).nth(2).getByText(`Adding ${LONG.name} to the fleet…`)).toBeVisible();
    await expectFitsAPhone(page);
    releaseAdd();
    await current(3);
    await expect(steps(page).nth(2).getByText(`Downloading ${LONG.name}…`)).toBeVisible();
    await expectFitsAPhone(page);
    releaseDownload();
    await expect(steps(page).nth(2)).toContainText(`https://github.com/${LONG.owner}/${LONG.name}`);
    await expect(steps(page).nth(2).getByRole("status")).toHaveCount(0, { timeout: 60_000 });
    await expectFitsAPhone(page);
    await removeProject(request, LONG.name);

    await current(2);
    await expect(search).toBeFocused();
    await search.fill("BLANK");
    await search.press("Enter");
    await expect(steps(page).nth(2)).toContainText("blank has no commits yet. Push one, then pick it again.");
    await search.fill("SHOP");
    await search.press("Enter");

    await current(3);
    const task = steps(page).nth(3).getByRole("textbox", { name: "What should Claude work on?" });
    await expect(task).toHaveValue(/^Set this repo up for Foundry's factory\./);
    await expect(task).toBeFocused();
    await expectFitsAPhone(page);
    const { settings, records } = await state(request);
    expect(settings.projects.map(({ name, login }) => ({ name, login }))).toEqual([{ name: "shop", login: "first-run" }]);
    expect(records.filter((r) => r.kind === "workspace" && !r.deleted)).toEqual([]);

    await page.reload();
    await current(3);
    await expect(steps(page).getByRole("heading", { level: 3, name: /\(done\)$/ })).toHaveCount(3);
    await expect(task).toHaveValue(/^Set this repo up for Foundry's factory\./);
    await steps(page).nth(3).getByRole("button", { name: "Start", exact: true }).click();

    await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/, { timeout: 60_000 });
    await expect(page.getByRole("main").getByText("Working").first()).toBeVisible({ timeout: 20_000 });
    const rows = page.getByTestId(`pane-${page.url().split("/").at(-1)}`).locator(".xterm-rows");
    await expect(rows).toContainText('PROMPT="Set this repo up for Foundry');
  } finally {
    await removeProject(request, LONG.name);
    await removeProject(request, "shop");
    await signOut(request);
  }
});
