/// <reference lib="dom" />
import { GROK_SINCE } from "../src/generated/limits";
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { gateView } from "../src/review-gate-fixtures";
import { Answer, appUrl, diff, fromApi, lines, own, REFERENCE, settle, SHOT, size, snapshotOf, TEST_CSS, themedPages, THRESHOLD, writeRenders, type Api, type Guard, type Served } from "./visual";

type Snapshot = { protocol: number; records: unknown[] } & Record<string, unknown>;

interface Fixture {
  now: number;
  signIn: { machine: string; sign_in: string; terminal: string; bytes: string };
  snapshot: Snapshot;
  api: Api;
}

type Theme = "dark" | "light";

const BOARDS = ["accounts", "new-session", "start-refused", "machine-gateway"] as const;

type Board = (typeof BOARDS)[number];

interface Target {
  layer: string;
  testId: string;
}

interface Shot {
  png: Buffer;
  text: string[];
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as Fixture;
const references = path.resolve(import.meta.dirname, "../../docs/specs/ai-accounts");
const settingsDesign = path.resolve(import.meta.dirname, "../../docs/specs/settings-design");
const renders = path.resolve(import.meta.dirname, "../test-results/accounts-visual");
const WIDTH = 1468;
const HEIGHT = 1260;
const PICKER_ABOVE_HEIGHT = 1176;
const MAX_DIFF_PIXELS = 100;

const TARGETS: Target[] = [
  { layer: "Settings Main", testId: "settings-main" },
];

const MAIN = TARGETS[0];

interface Drawn {
  board: "add-account" | "sign-in-codex" | "sign-in-grok";
  testId: string;
  picks: [string, string][];
  typed: [string, string][];
  outside?: string;
  undrawn: (modal: Locator) => Locator[];
}

const DRAWN: Drawn[] = [
  {
    board: "add-account",
    testId: "add-account-modal",
    picks: [["Provider", "Codex"], ["Account type", "Endpoint"], ["Machine", "foundry-w4"]],
    typed: [["Label", "Work API"], ["Endpoint URL", "https://api.example.com/v1"], ["API key", "•".repeat(16)]],
    undrawn: (modal) => [modal.getByRole("note", { name: "About this key" })],
  },
  {
    board: "sign-in-codex",
    testId: "add-account-modal",
    picks: [["Provider", "Codex"], ["Machine", "foundry-w4"]],
    typed: [["Label", "Work"]],
    outside: "Use this computer's browser",
    undrawn: (modal) => [modal.getByRole("note", { name: "About this sign-in" })],
  },
  {
    board: "sign-in-grok",
    testId: "add-account-modal",
    picks: [["Provider", "Grok"], ["Machine", "foundry-w4"]],
    typed: [["Label", "Work"]],
    undrawn: (modal) => [modal.getByRole("note", { name: "About this sign-in" }), modal.getByRole("button", { name: "Sign in with a device code" })],
  },
];
const BEHIND = "#808080";

const DIALOG: Target = { layer: "New Session Dialog", testId: "new-session-dialog" };
const PICKER: Target = { layer: "Model Picker Popover", testId: "model-picker-popover" };
const MENU: Target = { layer: "Account Menu", testId: "account-menu" };
const PROMPT = "Fix the login redirect so people land back on the page they came from after signing in. Add a test for the expired-session case.";

const W5 = "0edfa7fb-45b4-5b5e-b820-dea9bd924f00";
const MAIN_WORKSPACE = "e85bcea6-3b34-5286-b069-5f9e8fe05c8d";
const CI_WORKSPACE = "5b1f2c3d-4e5f-5a6b-8c7d-9e0f1a2b3c4d";
const CI_TERMINAL = "6c2a3d4e-5f60-5b7c-9d8e-0f1a2b3c4d5e";
const CI_SESSION = "7d3b4e5f-6071-5c8d-ae9f-1a2b3c4d5e6f";
const NOTICE: Target = { layer: "Signed out Notice", testId: "signed-out-notice" };
const AT_LIMIT = new Answer(503, { error: "alex.personal@gmail.com hit its usage limit on foundry-w4. Try again, or pick another account.", reason: "account_at_limit" });
const SIGNED_OUT = new Answer(503, { error: "ci@acme.dev is signed out on foundry-w5. Sign in again from Settings › AI accounts, or pick another account.", reason: "account_signed_out" });
const REFUSED_AT_LIMIT: Api = { ...fixture.api, [`POST /api/workspaces/${MAIN_WORKSPACE}/sessions`]: AT_LIMIT };
const REFUSED_SIGNED_OUT: Api = {
  ...fixture.api,
  [`POST /api/workspaces/${CI_WORKSPACE}/sessions`]: SIGNED_OUT,
  [`POST /api/workspaces/${CI_WORKSPACE}/pr`]: { branch: "ci", pushed: true, unpushed: 0, pr: null, unreachable: false },
  [`POST /api/workspaces/${CI_WORKSPACE}/changes`]: { base: "main", commits: [], files: [] },
  [`POST /api/sessions/${CI_SESSION}/trail`]: { steps: [] },
};
const WITH_CI: Snapshot = {
  ...fixture.snapshot,
  capabilities: { [W5]: { machine_settings: true, hosts: true, start_choices: true } },
  records: [
    ...fixture.snapshot.records,
    { kind: "workspace", owner: W5, version: 21, deleted: false, body: { id: CI_WORKSPACE, project: "a25c26ea-1811-5562-97c2-aa8a948769b8", name: "ci", branch: "ci", base: "main", setup: null } },
    { kind: "terminal", owner: W5, version: 22, deleted: false, body: { id: CI_TERMINAL, workspace: CI_WORKSPACE, state: "running", exit_code: null } },
    { kind: "session", owner: W5, version: 23, deleted: false, body: { id: CI_SESSION, workspace: CI_WORKSPACE, terminal: CI_TERMINAL, model: "opus", state: "waiting", name: "ci-flake", since: fixture.now - 600000 } },
  ],
};

const W4 = "34203e7e-117d-5a87-a912-766ff319f5b6";
const GATEWAY: Target = { layer: "Model gateway Section", testId: "model-gateway-section" };
const held = fixture.snapshot.held as Record<string, Record<string, unknown>>;
const GATEWAY_ON: Snapshot = {
  ...fixture.snapshot,
  held: { ...held, [W4]: { ...held[W4], gateway: { key: true, management: false, url: "stored" } } },
};

const WITH_GROK: Snapshot = {
  ...fixture.snapshot,
  protocol: GROK_SINCE,
  protocols: { [W4]: GROK_SINCE },
  held: { ...held, [W4]: { ...held[W4], agents: [{ provider: "codex", version: "0.130.0" }, { provider: "grok", version: "1.0.0" }] } },
};

const MANY = Array.from({ length: 30 }, (_, at) => {
  const n = String(at + 1).padStart(2, "0");
  return { id: `00000000-0000-5000-8000-0000000000${n}`, name: `extra-${n}`, address: `100.64.1.${at + 1}`, key: n.repeat(32) };
});
const WITH_MANY: Snapshot = {
  ...fixture.snapshot,
  settings: { ...(fixture.snapshot.settings as Record<string, unknown>), machines: [...(fixture.snapshot.settings as { machines: unknown[] }).machines, ...MANY] },
  online: [...(fixture.snapshot.online as string[]), ...MANY.map((m) => m.id)],
  held: { ...held, ...Object.fromEntries(MANY.map((m) => [m.id, held[W4]])) },
  status: { ...(fixture.snapshot.status as Record<string, string>), ...Object.fromEntries(MANY.map((m) => [m.id, "online"])) },
};

function served(api: Api = fixture.api, snapshot: Snapshot = fixture.snapshot): Served {
  const { machine, terminal, bytes } = fixture.signIn;
  return {
    pages: { ...themedPages(references, BOARDS), ...themedPages(settingsDesign, DRAWN.map((drawn) => drawn.board)) },
    answer: fromApi({ "GET /api/review-gate/settings": gateView(), ...api }),
    events: [snapshot],
    terminal: {
      path: `/api/terminals/${encodeURIComponent(terminal)}`,
      machine,
      play: (ws) => {
        let ended = false;
        ws.onMessage(() => {
          if (ended) return;
          ended = true;
          ws.send(Buffer.from(bytes, "utf8"));
          void ws.close({ code: 1000, reason: "exited" });
        });
      },
    },
  };
}

const test = base.extend<{ api: Api; snapshot: Snapshot; guard: Guard }>({
  api: [fixture.api, { option: true }],
  snapshot: [fixture.snapshot, { option: true }],
  guard: async ({ page, api, snapshot }, provide) => {
    const guard = await own(page, served(api, snapshot));
    await provide(guard);
    guard.check();
  },
});

test.use({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fixture.now);
});

async function referenceShots(page: Page, guard: Guard, theme: Theme, board: Board = "accounts", targets: Target[] = TARGETS): Promise<Map<Target, Shot>> {
  await page.goto(`${REFERENCE}/${board}-${theme}.html`);
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  const shots = new Map<Target, Shot>();
  for (const target of targets) {
    const element = page.locator(`[data-pencil-name="${target.layer}"]`);
    await expect(element, `the ${theme} reference's ${target.layer} layer`).toHaveCount(1);
    shots.set(target, { png: await element.screenshot(SHOT), text: await lines(element) });
  }
  return shots;
}

async function inside(element: Locator, what: string) {
  const past = await element.evaluate((modal) => {
    const edge = modal.getBoundingClientRect().right;
    return [...modal.querySelectorAll<HTMLElement>("*")].filter((node) => node.getBoundingClientRect().right > edge + 0.5).map((node) => node.dataset.pencilName ?? node.dataset.testid ?? node.textContent?.trim() ?? node.tagName);
  });
  expect(past, `the elements in ${what} that end past its right edge`).toEqual([]);
}

async function insideShot(page: Page, guard: Guard, theme: Theme, board: Board, target: Target): Promise<Shot> {
  const shot = (await referenceShots(page, guard, theme, board, [target])).get(target)!;
  await inside(page.locator(`[data-pencil-name="${target.layer}"]`), `the ${theme} reference's ${target.layer}`);
  return shot;
}

async function openAccounts(page: Page, guard: Guard, theme: Theme) {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.getByTestId("ai-accounts-nav-item").click();
  await expect(page.getByTestId(MAIN.testId)).toContainText("old@example.com");
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
}

async function drawnShot(page: Page, guard: Guard, theme: Theme, { board, outside }: Drawn): Promise<Shot> {
  await page.goto(`${REFERENCE}/${board}-${theme}.html`);
  await page.addStyleTag({ content: `${TEST_CSS} [data-pencil-name="Modal backdrop"] { background: ${BEHIND} !important; }` });
  await settle(page, guard);
  const element = page.locator('[data-pencil-name="Modal backdrop"] > div');
  await expect(element, `the dialog in the ${theme} ${board} reference`).toHaveCount(1);
  const text = await lines(element);
  if (outside !== undefined) {
    const layer = page.locator(`[data-pencil-name="${outside}"]:has([data-pencil-name="${outside}"])`);
    await expect(layer, `the ${theme} ${board} reference's ${outside} layer`).toHaveCount(1);
    text.splice(text.findIndex((line) => line.startsWith("The terminal runs")), 0, ...(await lines(layer)));
  }
  return { png: await element.screenshot(SHOT), text };
}

async function openDrawn(page: Page, guard: Guard, theme: Theme, drawn: Drawn): Promise<Locator> {
  await openAccounts(page, guard, theme);
  await page.getByRole("button", { name: "Add account", exact: true }).click();
  const modal = page.getByTestId(drawn.testId);
  for (const [field, choice] of drawn.picks) {
    await modal.getByRole("button", { name: field }).click();
    const menu = page.getByRole("menu", { name: field });
    await expect(menu).toBeVisible();
    const several = (await menu.getByRole("menuitemcheckbox").count()) > 0;
    await menu.getByText(choice, { exact: true }).click();
    if (several) await page.keyboard.press("Escape");
    await expect(page.getByRole("menu")).toHaveCount(0);
    await expect(modal.getByRole("button", { name: field })).toContainText(choice);
  }
  for (const [field, value] of drawn.typed) await modal.locator("label").filter({ hasText: field }).locator("input").fill(value);
  for (const part of drawn.undrawn(modal)) {
    await expect(part).toBeVisible();
    await part.evaluate((element) => {
      element.style.display = "none";
    });
  }
  await page.evaluate((behind) => {
    document.documentElement.style.setProperty("--set-scrim", behind);
    (document.activeElement as HTMLElement | null)?.blur();
  }, BEHIND);
  await page.mouse.move(0, 0);
  await settle(page, guard);
  return modal;
}

async function openDialog(page: Page, theme: Theme, session = "fix-login", workspace = "main") {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.keyboard.press("ControlOrMeta+k");
  const palette = page.getByRole("dialog", { name: "Jump to" });
  await palette.waitFor();
  await palette.getByRole("option", { name: session }).waitFor();
  await page.keyboard.type(session);
  await page.keyboard.press("Tab");
  await page.getByRole("option", { name: new RegExp(`^New session in ${workspace}`) }).click();
  const dialog = page.getByTestId(DIALOG.testId);
  await expect(dialog).toBeVisible();
  await dialog.getByRole("textbox", { name: "Prompt" }).fill(PROMPT);
  await page.addStyleTag({ content: TEST_CSS });
  return dialog;
}

async function openPicker(page: Page, guard: Guard, theme: Theme) {
  const dialog = await openDialog(page, theme);
  await dialog.getByRole("button", { name: "Claude · opus · high" }).click();
  await expect(page.getByTestId(PICKER.testId)).toBeVisible();
  await expect(page.getByTestId(PICKER.testId).getByRole("combobox", { name: "Effort" })).toHaveValue("high");
  await settle(page, guard);
  return dialog;
}

async function openMenu(page: Page, guard: Guard, theme: Theme) {
  const dialog = await openDialog(page, theme);
  await dialog.getByRole("button", { name: /^Account / }).click();
  await expect(page.getByTestId(MENU.testId)).toBeVisible();
  await settle(page, guard);
}

async function refuse(page: Page, guard: Guard, theme: Theme, email: string, notice: string, session?: string, workspace?: string) {
  const dialog = await openDialog(page, theme, session, workspace);
  await dialog.getByRole("button", { name: /^Account / }).click();
  await page.getByTestId(MENU.testId).getByRole("menuitemradio", { name: new RegExp(email.replace(/[.@]/g, "\\$&")) }).click();
  await expect(page.getByTestId(MENU.testId)).toHaveCount(0);
  await dialog.getByRole("button", { name: "Start session", exact: true }).click();
  await expect(page.getByTestId(notice)).toBeVisible();
  await settle(page, guard);
  return dialog;
}

async function openGateway(page: Page, guard: Guard, theme: Theme) {
  await page.goto(`${appUrl()}/settings/appearance`);
  await page.getByRole("radio", { name: theme === "dark" ? "Dark" : "Light", exact: true }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.goto(`${appUrl()}/settings/machines/${W4}`);
  await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
  await page.getByRole("button", { name: "Change model gateway", exact: true }).click();
  const section = page.getByTestId(GATEWAY.testId);
  await expect(section.getByRole("radio", { name: "On · shown below" })).toHaveAttribute("aria-checked", "true");
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  return section;
}

async function compare(page: Page, theme: Theme, target: Pick<Target, "testId">, reference: Shot, as = target.testId) {
  const name = keepReference(theme, as, reference.png);
  const element = page.getByTestId(target.testId);
  await expect(element, `the app's ${target.testId}`).toHaveCount(1);
  const app = await element.screenshot(SHOT);
  await test.step(`write ${as} renders`, () => writeRenders(page, renders, `accounts-${theme}-${as}`, app, reference.png));
  expect(size(app), `the ${theme} ${as} size against its reference`).toBe(size(reference.png));
  await expect.soft(element, `the app's ${theme} ${as} against its reference`).toHaveScreenshot(name, MATCH);
  expect(await lines(element), `the ${theme} ${as} text, line by line`).toEqual(reference.text);
}

function keepReference(theme: Theme, as: string, reference: Buffer): string {
  return snapshotOf(renders, `accounts-${theme}-${as}.png`, reference);
}

const DIALOG_CONTROLS: [string, (modal: Locator) => Promise<void>][] = [
  [
    "its muted text set to the accent colour",
    (modal) =>
      modal.evaluate(() => {
        const root = document.documentElement;
        root.style.setProperty("--set-muted", getComputedStyle(root).getPropertyValue("--set-accent"));
      }),
  ],
  [
    "its Label field 2 px lower",
    (modal) =>
      modal.locator("label").first().evaluate((element) => {
        (element as HTMLElement).style.paddingTop = "2px";
      }),
  ],
];

const MATCH = { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS };

test("a request or socket the fixture does not answer fails the test with its URL", async ({ page }) => {
  const guard = await own(page, served());
  await page.goto(`${appUrl()}/settings/accounts`);
  await expect(page.getByTestId(MAIN.testId)).toContainText("alex@acme.dev");
  const api = `${appUrl()}/api/not-in-the-fixture`;
  const elsewhere = "https://elsewhere.invalid/script.js";
  const socket = `${appUrl().replace(/^http/, "ws")}/api/not-a-socket`;
  await page.evaluate(
    async ({ api, elsewhere, socket }) => {
      await fetch(api).catch(() => undefined);
      await fetch(elsewhere).catch(() => undefined);
      await new Promise<void>((resolve) => {
        const ws = new WebSocket(socket);
        ws.onclose = () => resolve();
        ws.onerror = () => resolve();
      });
    },
    { api, elsewhere, socket },
  );
  expect(guard.check).toThrow(`unanswered request: ${api}`);
  expect(guard.check).toThrow(`unanswered request: ${elsewhere}`);
  expect(guard.check).toThrow(`unanswered request: ${socket}`);
});

for (const theme of ["dark", "light"] as const) {
  test(`${theme}: the AI accounts page matches the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme);
    await openAccounts(page, guard, theme);
    for (const target of TARGETS) await compare(page, theme, target, shots.get(target)!);
  });
}

test.describe("the dialog that adds an account or signs one in", () => {
  test.use({ viewport: { width: 1440, height: 1024 }, snapshot: WITH_GROK });

  for (const theme of ["dark", "light"] as const) {
    for (const drawn of DRAWN) {
      test(`${theme}: the dialog matches the ${drawn.board} reference`, async ({ page, guard }) => {
        const shot = await drawnShot(page, guard, theme, drawn);
        const modal = await openDrawn(page, guard, theme, drawn);
        await inside(modal, `the app's ${theme} ${drawn.board}`);
        await compare(page, theme, drawn, shot, drawn.board);
      });
    }
  }

  for (const [change, apply] of DIALOG_CONTROLS) {
    test(`negative control: the dialog comparison fails with ${change}`, async ({ page, guard }) => {
      const drawn = DRAWN[0];
      const reference = await drawnShot(page, guard, "dark", drawn);
      const name = keepReference("dark", drawn.board, reference.png);
      const element = await openDrawn(page, guard, "dark", drawn);
      await apply(element);
      await settle(page, guard);
      const shot = await element.screenshot(SHOT);
      const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
      test.info().annotations.push({ type: "diff pixels", description: `${change}: ${count}` });
      console.log(`negative control, ${change}: ${count} diff pixels`);
      await expect(element, `the dialog with ${change}`).not.toHaveScreenshot(name, MATCH);
    });
  }
});

test.describe("the dialog's machine menu with more machines than fit", () => {
  test.use({ viewport: { width: 1440, height: 600 }, snapshot: WITH_MANY });

  test("scrolls with the wheel to its last machine, which can be picked", async ({ page, guard }) => {
    await openAccounts(page, guard, "dark");
    await page.getByRole("button", { name: "Add account", exact: true }).click();
    const field = page.getByTestId("add-account-modal").getByRole("button", { name: "Machine" });
    await field.click();
    const menu = page.getByRole("menu", { name: "Machine" });
    const last = menu.getByRole("menuitemradio").last();
    await expect(last).not.toBeInViewport();
    const box = (await menu.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.wheel(0, 5000);
    await expect(last).toBeInViewport({ timeout: 5_000 });
    const name = (await last.locator("span").nth(1).textContent())!;
    await last.click();
    await expect(field).toContainText(name);
  });

  test.describe("on a phone", () => {
    test.use({ viewport: { width: 390, height: 600 }, hasTouch: true });

    test("scrolls with a swipe", async ({ page, guard }) => {
      await page.goto(`${appUrl()}/settings/accounts`);
      await page.addStyleTag({ content: TEST_CSS });
      await page.getByRole("button", { name: "Add account", exact: true }).click();
      await page.getByTestId("add-account-modal").getByRole("button", { name: "Machine" }).click();
      await settle(page, guard);
      const menu = page.getByRole("menu", { name: "Machine" });
      const box = (await menu.boundingBox())!;
      const x = box.x + box.width / 2;
      const y = box.y + box.height - 15;
      expect(await menu.evaluate((element) => element.scrollTop)).toBe(0);
      const touch = await page.context().newCDPSession(page);
      await touch.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
      for (let moved = 10; moved <= 100; moved += 10) await touch.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: y - moved }] });
      await touch.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      await expect.poll(() => menu.evaluate((element) => element.scrollTop)).toBeGreaterThan(50);
    });
  });
});

for (const theme of ["dark", "light"] as const) {
  test.describe("with the picker above its button", () => {
    test.use({ viewport: { width: WIDTH, height: PICKER_ABOVE_HEIGHT } });

    test(`${theme}: the New session dialog matches the reference`, async ({ page, guard }) => {
      const shot = await insideShot(page, guard, theme, "new-session", DIALOG);
      const dialog = await openPicker(page, guard, theme);
      await inside(dialog, `the app's ${theme} ${DIALOG.testId}`);
      await compare(page, theme, DIALOG, shot);
    });
  });

  test(`${theme}: the Model picker popover matches the reference`, async ({ page, guard }) => {
    const shot = await insideShot(page, guard, theme, "new-session", PICKER);
    await openPicker(page, guard, theme);
    await inside(page.getByTestId(PICKER.testId), `the app's ${theme} ${PICKER.testId}`);
    await compare(page, theme, PICKER, shot);
  });

  test(`${theme}: the Account menu matches the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme, "new-session", [MENU]);
    await openMenu(page, guard, theme);
    await compare(page, theme, MENU, shots.get(MENU)!);
  });
}

test("negative control: the picker comparison fails with the model options set in the accent colour", async ({ page, guard }) => {
  const reference = (await referenceShots(page, guard, "dark", "new-session", [PICKER])).get(PICKER)!;
  const name = keepReference("dark", PICKER.testId, reference.png);
  await openPicker(page, guard, "dark");
  const element = page.getByTestId(PICKER.testId);
  await element.getByRole("group", { name: "Models" }).getByRole("button").evaluateAll((nodes) => nodes.forEach((node) => {
    (node as HTMLElement).style.fontWeight = "600";
    (node as HTMLElement).style.color = "#C8F060";
  }));
  await settle(page, guard);
  const shot = await element.screenshot(SHOT);
  const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
  test.info().annotations.push({ type: "diff pixels", description: `picker option restyled: ${count}` });
  console.log(`negative control, picker option restyled: ${count} diff pixels`);
  await expect(element, "the picker with a restyled option").not.toHaveScreenshot(name, MATCH);
});

const CONTROLS: [string, (page: Page) => Promise<void>][] = [
  [
    "the account row border colour set to the accent colour",
    (page) =>
      page.evaluate(() => {
        const root = document.documentElement;
        root.style.setProperty("--set-border", getComputedStyle(root).getPropertyValue("--set-accent"));
      }),
  ],
  [
    "the first account row's padding raised by 4 px",
    async (page) => {
      const row = page.getByRole("list", { name: "Claude accounts" }).getByRole("listitem").first();
      await expect(row).toHaveCSS("padding", "14px");
      await row.evaluate((element) => {
        (element as HTMLElement).style.padding = "18px";
      });
    },
  ],
  [
    "At limit changed to Ready on the second identity's foundry-w4 chip",
    async (page) => {
      const chip = page.getByRole("list", { name: "Claude accounts" }).getByRole("listitem").nth(1).getByTestId("machine-chip").filter({ hasText: "foundry-w4" });
      const word = chip.getByText("At limit", { exact: true });
      await expect(word).toHaveCount(1);
      await word.evaluate((element) => {
        element.textContent = "Ready";
      });
    },
  ],
];

for (const [change, apply] of CONTROLS) {
  test(`negative control: the comparison fails with ${change}`, async ({ page, guard }) => {
    const reference = (await referenceShots(page, guard, "dark")).get(MAIN)!;
    const name = keepReference("dark", MAIN.testId, reference.png);
    await openAccounts(page, guard, "dark");
    await apply(page);
    await settle(page, guard);
    const element = page.getByTestId(MAIN.testId);
    const shot = await element.screenshot(SHOT);
    const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
    test.info().annotations.push({ type: "diff pixels", description: `${change}: ${count}` });
    console.log(`negative control, ${change}: ${count} diff pixels`);
    await expect(element, `the app with ${change}`).not.toHaveScreenshot(name, MATCH);
  });
}

test.describe("a start refused because the account is at its usage limit", () => {
  test.use({ api: REFUSED_AT_LIMIT });

  for (const theme of ["dark", "light"] as const) {
    test(`${theme}: the New session dialog with the usage limit notice matches the reference`, async ({ page, guard }) => {
      const shot = await insideShot(page, guard, theme, "start-refused", DIALOG);
      const dialog = await refuse(page, guard, theme, "alex.personal@gmail.com", "usage-limit-notice");
      await inside(dialog, `the app's ${theme} ${DIALOG.testId}`);
      await compare(page, theme, DIALOG, shot);
    });
  }

  test("negative control: the refused dialog comparison fails with the notice outlined in the error colour", async ({ page, guard }) => {
    const reference = (await referenceShots(page, guard, "dark", "start-refused", [DIALOG])).get(DIALOG)!;
    const name = keepReference("dark", DIALOG.testId, reference.png);
    const element = await refuse(page, guard, "dark", "alex.personal@gmail.com", "usage-limit-notice");
    await page.evaluate(() => {
      const root = document.documentElement;
      root.style.setProperty("--set-warn", getComputedStyle(root).getPropertyValue("--set-err"));
    });
    await settle(page, guard);
    const shot = await element.screenshot(SHOT);
    const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
    test.info().annotations.push({ type: "diff pixels", description: `notice in the error colour: ${count}` });
    console.log(`negative control, notice in the error colour: ${count} diff pixels`);
    await expect(element, "the dialog with its notice in the error colour").not.toHaveScreenshot(name, MATCH);
  });
});

test.describe("a start refused because the account is signed out", () => {
  test.use({ api: REFUSED_SIGNED_OUT, snapshot: WITH_CI });

  for (const theme of ["dark", "light"] as const) {
    test(`${theme}: the Signed out notice matches the reference`, async ({ page, guard }) => {
      await page.setViewportSize({ width: WIDTH, height: HEIGHT });
      const shots = await referenceShots(page, guard, theme, "start-refused", [NOTICE]);
      await page.setViewportSize({ width: 560, height: HEIGHT });
      await refuse(page, guard, theme, "ci@acme.dev", NOTICE.testId, "ci-flake", "ci");
      await compare(page, theme, NOTICE, shots.get(NOTICE)!);
    });
  }
});

test.describe("a machine with its gateway on", () => {
  test.use({ snapshot: GATEWAY_ON });

  for (const theme of ["dark", "light"] as const) {
    test(`${theme}: the Model gateway section matches the reference`, async ({ page, guard }) => {
      const shots = await referenceShots(page, guard, theme, "machine-gateway", [GATEWAY]);
      await openGateway(page, guard, theme);
      await compare(page, theme, GATEWAY, shots.get(GATEWAY)!);
    });
  }

  test("negative control: the gateway comparison fails with the gateway warning's text one word longer", async ({ page, guard }) => {
    const reference = (await referenceShots(page, guard, "dark", "machine-gateway", [GATEWAY])).get(GATEWAY)!;
    const name = keepReference("dark", GATEWAY.testId, reference.png);
    const element = await openGateway(page, guard, "dark");
    const warning = element.getByText("Foundry does not check what is behind it.", { exact: false });
    await expect(warning).toHaveCount(1);
    await warning.evaluate((node) => {
      node.textContent = node.textContent!.replace("does not check", "does not ever check");
    });
    await settle(page, guard);
    const shot = await element.screenshot(SHOT);
    const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
    test.info().annotations.push({ type: "diff pixels", description: `the gateway warning one word longer: ${count}` });
    console.log(`negative control, the gateway warning one word longer: ${count} diff pixels`);
    await expect(element, "the section with its warning one word longer").not.toHaveScreenshot(name, MATCH);
  });
});
