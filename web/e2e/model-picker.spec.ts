import { type APIRequestContext, expect, type Locator, type Page, test } from "@playwright/test";
import type { MachineHeld, UiMessage } from "../src/generated/wire";

const LAST = "claude-fable-5-1";

const api = (route: string) => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}${route}`;

const factoryTrigger = (page: Page) => page.getByRole("main").getByRole("button", { name: "Model", exact: true });

const sessionTrigger = (page: Page) => page.getByTestId("new-session-dialog").getByRole("button", { name: /^Claude · / });

async function addWorkspace(request: APIRequestContext, name: string) {
  const { settings } = (await (await request.get(api("/api/state"))).json()) as { settings: { projects: { id: string; name: string }[] } };
  const project = settings.projects.find((p) => p.name === "demo")!.id;
  const added = await request.post(api("/api/workspaces"), { data: { project, base: "", name } });
  expect(added.status(), await added.text()).toBe(201);
  return ((await added.json()) as { id: string }).id;
}

async function openPicker(page: Page, trigger: Locator) {
  await trigger.click();
  const popover = page.getByTestId("model-picker-popover");
  await expect(popover).toBeVisible();
  return popover;
}

async function insideViewport(page: Page, popover: Locator) {
  const { width, height } = page.viewportSize()!;
  await expect
    .poll(async () => {
      const box = (await popover.boundingBox())!;
      return box.x >= 0 && box.y >= 0 && box.x + box.width <= width && box.y + box.height <= height;
    }, `the popover inside ${width} × ${height}`)
    .toBe(true);
}

async function scrollsTo(page: Page, popover: Locator, name: string) {
  const row = popover.getByRole("button", { name, exact: true });
  const models = popover.getByRole("group", { name: "Models" }).getByRole("button");
  await models.first().hover();
  await expect(async () => {
    await page.mouse.wheel(0, 200);
    await expect(row).toBeInViewport({ ratio: 1, timeout: 500 });
  }).toPass({ timeout: 20_000 });
  await row.click({ trial: true });
}

async function reachesEveryRow(page: Page, popover: Locator) {
  const models = popover.getByRole("group", { name: "Models" }).getByRole("button");
  await expect(models).toHaveCount(12);
  await insideViewport(page, popover);
  await expect(models.nth(2)).toBeInViewport({ ratio: 1 });
  await expect(popover.getByRole("textbox", { name: "Search models" })).toBeInViewport({ ratio: 1 });
  await scrollsTo(page, popover, LAST);
  await scrollsTo(page, popover, "Custom model…");
}

for (const [what, viewport] of [
  ["a 375 × 667 phone", { width: 375, height: 667 }],
  ["a short desktop window", { width: 1280, height: 500 }],
  ["a phone on its side", { width: 667, height: 375 }],
] as const) {
  test.describe(`the model picker on ${what}`, () => {
    test.use({ viewport });

    test("stays inside the viewport in Settings → Factory, and every row can be scrolled to", async ({ page }) => {
      await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/factory`);
      const popover = await openPicker(page, factoryTrigger(page));
      await reachesEveryRow(page, popover);
      await popover.getByRole("button", { name: LAST, exact: true }).click();
      await expect(factoryTrigger(page)).toHaveText(LAST);
    });

    test("stays inside the viewport in New session, and every row and the effort can be reached", async ({ page, request }) => {
      const name = `model-picker-${viewport.width}`;
      const workspace = await addWorkspace(request, name);
      try {
        await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
        await page.keyboard.press("ControlOrMeta+k");
        await page.getByRole("dialog", { name: "Jump to" }).waitFor();
        await page.keyboard.type(name);
        await page.keyboard.press("Tab");
        await page.getByRole("option", { name: new RegExp(`^New session in ${name}`) }).click();
        const popover = await openPicker(page, sessionTrigger(page));
        await reachesEveryRow(page, popover);
        const effort = popover.getByRole("combobox", { name: "Effort" });
        await effort.scrollIntoViewIfNeeded();
        await expect(effort).toBeInViewport({ ratio: 1 });
        await popover.getByRole("button", { name: LAST, exact: true }).click();
        await expect(sessionTrigger(page)).toContainText(LAST);
      } finally {
        await request.post(api(`/api/workspaces/${workspace}/archive`), { data: { force: true } });
      }
    });
  });
}

async function rewritesHeld(page: Page, rewrite: (held: MachineHeld) => MachineHeld) {
  await page.routeWebSocket(/\/api\/events/, (ws) => {
    ws.connectToServer().onMessage((data) => {
      const message = JSON.parse(data.toString()) as UiMessage;
      if (message.type === "state" && message.held) message.held = Object.fromEntries(Object.entries(message.held).map(([id, held]) => [id, rewrite(held)]));
      if (message.type === "held") message.held = rewrite(message.held);
      ws.send(JSON.stringify(message));
    });
  });
}

const withoutAgents = (page: Page) => rewritesHeld(page, (held) => ({ ...held, agents: [], unread_agents: [] }));

const others = (held: MachineHeld) => ({
  agents: (held.agents ?? []).filter((agent) => agent.provider !== "antigravity" && agent.provider !== "grok"),
  unread_agents: (held.unread_agents ?? []).filter((provider) => provider !== "antigravity" && provider !== "grok"),
});

const withoutAntigravity = (page: Page) => rewritesHeld(page, (held) => ({ ...held, ...others(held) }));

const withEveryProvider = (page: Page) =>
  rewritesHeld(page, (held) => ({
    ...held,
    ...others(held),
    agents: [...others(held).agents, { provider: "antigravity", version: "1.6.4", signed_in: true }, { provider: "grok", version: "1.0.0", signed_in: true }],
  }));

test.describe("the model picker's notes on a phone on its side", () => {
  test.use({ viewport: { width: 667, height: 375 } });

  test("are whole beside the provider, with three model rows, on a machine with neither Codex nor Antigravity", async ({ page, request }) => {
    const name = "model-picker-notes";
    const workspace = await addWorkspace(request, name);
    try {
      await withoutAgents(page);
      await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
      await page.keyboard.press("ControlOrMeta+k");
      await page.getByRole("dialog", { name: "Jump to" }).waitFor();
      await page.keyboard.type(name);
      await page.keyboard.press("Tab");
      await page.getByRole("option", { name: new RegExp(`^New session in ${name}`) }).click();
      const popover = await openPicker(page, sessionTrigger(page));
      await insideViewport(page, popover);
      const provider = (await popover.getByTestId("provider").boundingBox())!;
      for (const agent of ["Codex", "Antigravity"]) {
        const note = popover.getByText(`${agent} is not installed on `);
        await expect(note).toBeInViewport({ ratio: 1 });
        expect((await note.boundingBox())!.x, `${agent}'s note beside the provider`).toBeGreaterThanOrEqual(provider.x + provider.width);
      }
      await expect(popover.getByRole("group", { name: "Models" }).getByRole("button").nth(2)).toBeInViewport({ ratio: 1 });
    } finally {
      await request.post(api(`/api/workspaces/${workspace}/archive`), { data: { force: true } });
    }
  });
});

async function firstStateHeld(page: Page, ms: number) {
  await page.routeWebSocket(/\/api\/events/, (ws) => {
    let released: Promise<void> | undefined;
    ws.connectToServer().onMessage((data) => {
      const message = JSON.parse(data.toString()) as UiMessage;
      if (message.type === "state") released ??= new Promise((resolve) => setTimeout(resolve, ms));
      if (!released) return ws.send(data);
      void released.then(() => ws.send(data));
    });
  });
}

test("New session opens from the jump palette on a page that gets its first state two seconds late", async ({ page, request }) => {
  const name = "model-picker-late-state";
  const workspace = await addWorkspace(request, name);
  try {
    await firstStateHeld(page, 2_000);
    const popover = await newSessionPicker(page, name);
    await expect(popover.getByRole("group", { name: "Models" }).getByRole("button").first()).toBeVisible();
  } finally {
    await request.post(api(`/api/workspaces/${workspace}/archive`), { data: { force: true } });
  }
});

async function newSessionPicker(page: Page, name: string) {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("dialog", { name: "Jump to" }).waitFor();
  await page.keyboard.type(name);
  await page.keyboard.press("Tab");
  await page.getByRole("option", { name: new RegExp(`^New session in ${name}`) }).click();
  return await openPicker(page, sessionTrigger(page));
}

const columns = (providers: Locator) => providers.evaluateAll((buttons) => new Set(buttons.map((button) => button.getBoundingClientRect().left)).size);

async function threeModelRowsUnder(popover: Locator, providers: Locator) {
  for (const provider of await providers.all()) {
    await expect(provider).toBeInViewport({ ratio: 1 });
    expect(await provider.evaluate((button) => button.scrollWidth - button.clientWidth), "the name wider than its button").toBeLessThanOrEqual(0);
  }
  await expect(popover.getByRole("textbox", { name: "Search models" })).toBeInViewport({ ratio: 1 });
  await expect(popover.getByRole("group", { name: "Models" }).getByRole("button").nth(2)).toBeInViewport({ ratio: 1 });
}

test.describe("the model picker's providers on a phone on its side", () => {
  test.use({ viewport: { width: 667, height: 375 } });

  test("are whole above the search and three model rows, and in a column on a larger screen", async ({ page, request }, testInfo) => {
    const name = "model-picker-providers";
    const workspace = await addWorkspace(request, name);
    try {
      await withEveryProvider(page);
      const popover = await newSessionPicker(page, name);
      await insideViewport(page, popover);
      const providers = popover.getByRole("group", { name: "Provider" }).getByRole("button");
      await expect(providers).toHaveText(["Claude", "Codex", "Antigravity", "Grok"]);
      await expect(popover.getByText(/ is not installed on /)).toHaveCount(0);
      await page.screenshot({ path: testInfo.outputPath("picker-667x375.png") });
      await threeModelRowsUnder(popover, providers);
      for (const viewport of [
        { width: 667, height: 421 },
        { width: 768, height: 375 },
      ]) {
        await page.setViewportSize(viewport);
        await expect.poll(() => columns(providers), `one column at ${viewport.width} × ${viewport.height}`).toBe(1);
      }
    } finally {
      await request.post(api(`/api/workspaces/${workspace}/archive`), { data: { force: true } });
    }
  });

  test("stay in a column beside the note, on a machine with Codex and no Antigravity", async ({ page, request }) => {
    const name = "model-picker-two-providers";
    const workspace = await addWorkspace(request, name);
    try {
      await withoutAntigravity(page);
      const popover = await newSessionPicker(page, name);
      const providers = popover.getByRole("group", { name: "Provider" }).getByRole("button");
      await expect(providers).toHaveText(["Claude", "Codex"]);
      await expect(popover.getByText("Antigravity is not installed on")).toBeInViewport({ ratio: 1 });
      expect(await columns(providers)).toBe(1);
      await threeModelRowsUnder(popover, providers);
    } finally {
      await request.post(api(`/api/workspaces/${workspace}/archive`), { data: { force: true } });
    }
  });
});

const withoutAntigravityButGrok = (page: Page) =>
  rewritesHeld(page, (held) => ({
    ...held,
    ...others(held),
    agents: [...others(held).agents, { provider: "grok", version: "1.0.0", signed_in: true }],
  }));

test.describe("the model picker's Grok beside the notes on a phone on its side", () => {
  test.use({ viewport: { width: 667, height: 375 } });

  test("is one of three names in two columns beside the note, with three model rows, on a machine without Antigravity", async ({ page, request }) => {
    const name = "model-picker-three-providers";
    const workspace = await addWorkspace(request, name);
    try {
      await withoutAntigravityButGrok(page);
      const popover = await newSessionPicker(page, name);
      await insideViewport(page, popover);
      const group = popover.getByRole("group", { name: "Provider" });
      const providers = group.getByRole("button");
      await expect(providers).toHaveText(["Claude", "Codex", "Grok"]);
      expect(await columns(providers)).toBe(2);
      const note = popover.getByText("Antigravity is not installed on");
      await expect(note).toBeInViewport({ ratio: 1 });
      const names = (await group.boundingBox())!;
      expect((await note.boundingBox())!.x, "the note beside the names").toBeGreaterThanOrEqual(names.x + names.width);
      await threeModelRowsUnder(popover, providers);
    } finally {
      await request.post(api(`/api/workspaces/${workspace}/archive`), { data: { force: true } });
    }
  });

  test("has its own note whole beside the provider, on a machine with only Claude", async ({ page, request }) => {
    const name = "model-picker-grok-note";
    const workspace = await addWorkspace(request, name);
    try {
      await withoutAgents(page);
      const popover = await newSessionPicker(page, name);
      await insideViewport(page, popover);
      const provider = (await popover.getByTestId("provider").boundingBox())!;
      const note = popover.getByText("Grok is not installed on");
      await expect(note).toBeInViewport({ ratio: 1 });
      expect((await note.boundingBox())!.x, "Grok's note beside the provider").toBeGreaterThanOrEqual(provider.x + provider.width);
      await expect(popover.getByRole("group", { name: "Models" }).getByRole("button").nth(2)).toBeInViewport({ ratio: 1 });
    } finally {
      await request.post(api(`/api/workspaces/${workspace}/archive`), { data: { force: true } });
    }
  });
});
