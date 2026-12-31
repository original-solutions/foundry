/// <reference lib="dom" />
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { Answer, appUrl, diff, fromApi, own, REFERENCE, settle, SHOT, size, snapshotOf, TEST_CSS, themedPages, THRESHOLD, writeRenders, type Api, type Guard, type Served } from "./visual";

type Snapshot = { protocol: number; records: unknown[] } & Record<string, unknown>;

interface Fixture {
  now: number;
  signIn: { machine: string; sign_in: string; terminal: string; bytes: string; duplicate: unknown };
  snapshot: Snapshot;
  api: Api;
}

type Theme = "dark" | "light";

const BOARDS = ["accounts", "add-account", "new-session", "start-refused", "machine-gateway"] as const;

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
const renders = path.resolve(import.meta.dirname, "../test-results/accounts-visual");
const WIDTH = 1492;
const HEIGHT = 1260;
const PICKER_ABOVE_HEIGHT = 1176;
const MAX_DIFF_PIXELS = 100;

const TARGETS: Target[] = [
  { layer: "Settings Main", testId: "settings-main" },
  { layer: "AI accounts Nav Item", testId: "ai-accounts-nav-item" },
];

const MAIN = TARGETS[0];

const PICK: Target = { layer: "Add account Modal", testId: "add-account-modal" };
const SIGNED_IN: Target = { layer: "Signed in Modal", testId: "signed-in-modal" };
const ALREADY: Target = { layer: "Already signed in Modal", testId: "already-signed-in-modal" };

const DIALOG: Target = { layer: "New Session Dialog", testId: "new-session-dialog" };
const PICKER: Target = { layer: "Model Picker Popover", testId: "model-picker-popover" };
const MENU: Target = { layer: "Account Menu", testId: "account-menu" };
const PROMPT = "Fix the login redirect so people land back on the page they came from after signing in. Add a test for the expired-session case.";

const OUTCOME = `POST /api/machines/${fixture.signIn.machine}/accounts/sign-in/${fixture.signIn.sign_in}`;
const DUPLICATE: Api = { ...fixture.api, [OUTCOME]: fixture.signIn.duplicate };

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

function served(api: Api = fixture.api, snapshot: Snapshot = fixture.snapshot): Served {
  const { machine, terminal, bytes } = fixture.signIn;
  return {
    pages: themedPages(references, BOARDS),
    answer: fromApi(api),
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

function lines(locator: Locator): Promise<string[]> {
  return locator.evaluate((element) => {
    const swaps = [...element.querySelectorAll<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>("textarea, input, select")].map((area) => {
      const stand = document.createElement("div");
      stand.textContent = area instanceof HTMLSelectElement ? (area.selectedOptions[0]?.text ?? "") : area.value || area.placeholder;
      area.replaceWith(stand);
      return () => stand.replaceWith(area);
    });
    const text = (element as HTMLElement).innerText;
    for (const restore of swaps) restore();
    return text
      .split("\n")
      .map((line) => line.replace(/\s+/g, " ").trim())
      .filter((line) => line !== "");
  });
}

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

async function openPick(page: Page, guard: Guard, theme: Theme) {
  await openAccounts(page, guard, theme);
  await page.getByRole("button", { name: "Add account", exact: true }).click();
  const modal = page.getByTestId(PICK.testId);
  await modal.getByRole("radio", { name: "foundry-w5", exact: true }).click();
  await expect(modal.getByRole("radio", { name: "foundry-w5", exact: true })).toHaveAttribute("aria-checked", "true");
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

async function signIn(page: Page, guard: Guard, theme: Theme, result: Target) {
  const modal = await openPick(page, guard, theme);
  await modal.getByRole("button", { name: "Open sign-in terminal", exact: true }).click();
  await expect(page.getByTestId(result.testId)).toBeVisible();
  await settle(page, guard);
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

async function compare(page: Page, theme: Theme, target: Target, reference: Shot) {
  const name = keepReference(theme, target, reference.png);
  const element = page.getByTestId(target.testId);
  await expect(element, `the app's ${target.testId}`).toHaveCount(1);
  const app = await element.screenshot(SHOT);
  await test.step(`write ${target.testId} renders`, () => writeRenders(page, renders, `accounts-${theme}-${target.testId}`, app, reference.png));
  expect(size(app), `the ${theme} ${target.testId} size against its reference`).toBe(size(reference.png));
  await expect.soft(element, `the app's ${theme} ${target.testId} against its reference`).toHaveScreenshot(name, MATCH);
  expect(await lines(element), `the ${theme} ${target.testId} text, line by line`).toEqual(reference.text);
}

function keepReference(theme: Theme, target: Target, reference: Buffer): string {
  return snapshotOf(renders, `accounts-${theme}-${target.testId}.png`, reference);
}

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
  test(`${theme}: the AI accounts page and its nav item match the reference`, async ({ page, guard }) => {
    const shots = await referenceShots(page, guard, theme);
    await openAccounts(page, guard, theme);
    for (const target of TARGETS) await compare(page, theme, target, shots.get(target)!);
  });

  test(`${theme}: the Add account modal with foundry-w5 picked matches the reference`, async ({ page, guard }) => {
    const shot = await insideShot(page, guard, theme, "add-account", PICK);
    const modal = await openPick(page, guard, theme);
    await inside(modal, `the app's ${theme} ${PICK.testId}`);
    await compare(page, theme, PICK, shot);
  });

  test(`${theme}: the Signed in modal matches the reference`, async ({ page, guard }) => {
    const shot = await insideShot(page, guard, theme, "add-account", SIGNED_IN);
    await signIn(page, guard, theme, SIGNED_IN);
    await inside(page.getByTestId(SIGNED_IN.testId), `the app's ${theme} ${SIGNED_IN.testId}`);
    await compare(page, theme, SIGNED_IN, shot);
  });
}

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
  const name = keepReference("dark", PICKER, reference.png);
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

test.describe("a sign-in the machine already holds", () => {
  test.use({ api: DUPLICATE });

  for (const theme of ["dark", "light"] as const) {
    test(`${theme}: the Already signed in modal matches the reference`, async ({ page, guard }) => {
      const shot = await insideShot(page, guard, theme, "add-account", ALREADY);
      await signIn(page, guard, theme, ALREADY);
      await inside(page.getByTestId(ALREADY.testId), `the app's ${theme} ${ALREADY.testId}`);
      await compare(page, theme, ALREADY, shot);
    });
  }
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

test("negative control: the modal comparison fails with the modal text set to the accent colour", async ({ page, guard }) => {
  const reference = (await referenceShots(page, guard, "dark", "add-account", [PICK])).get(PICK)!;
  const name = keepReference("dark", PICK, reference.png);
  const element = await openPick(page, guard, "dark");
  await page.evaluate(() => {
    const root = document.documentElement;
    root.style.setProperty("--set-muted", getComputedStyle(root).getPropertyValue("--set-accent"));
  });
  await settle(page, guard);
  const shot = await element.screenshot(SHOT);
  const { count } = size(shot) === size(reference.png) ? await diff(page, shot, reference.png) : { count: Number.POSITIVE_INFINITY };
  test.info().annotations.push({ type: "diff pixels", description: `modal text in the accent colour: ${count}` });
  console.log(`negative control, modal text in the accent colour: ${count} diff pixels`);
  await expect(element, "the modal with its text in the accent colour").not.toHaveScreenshot(name, MATCH);
});

for (const [change, apply] of CONTROLS) {
  test(`negative control: the comparison fails with ${change}`, async ({ page, guard }) => {
    const reference = (await referenceShots(page, guard, "dark")).get(MAIN)!;
    const name = keepReference("dark", MAIN, reference.png);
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
    const name = keepReference("dark", DIALOG, reference.png);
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
    const name = keepReference("dark", GATEWAY, reference.png);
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
