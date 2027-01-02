import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator } from "@playwright/test";
import { GROK_SINCE, INSTALL_GROK_SINCE } from "../src/generated/limits";
import { compareSettings, openSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };

const numbered = (count: number, kind: string) => `${String(count + 1).padStart(8, "0")}-0000-4000-8000-${kind.padStart(12, "0")}`;

type Provider = "claude" | "codex" | "grok";
type Agy = "in" | "out" | "missing";

interface Signed {
  provider: Provider;
  label: string;
  on: string[];
  status?: "ready" | "signed_out";
}

interface Drawn {
  machines: string[];
  accounts: Signed[];
  agy: Record<string, Agy>;
}

function fleetOf({ machines, accounts, agy }: Drawn) {
  const ids = Object.fromEntries(machines.map((name, at) => [name, numbered(at, "a1")]));
  const each = <Value>(value: (name: string) => Value) => Object.fromEntries(machines.map((name) => [ids[name]!, value(name)]));
  const order = (provider: Provider) => ({ order: accounts.filter((account) => account.provider === provider).map((account) => `acme/${account.label}`), disabled: [] });
  const settings = (fleet.snapshot as unknown as { settings: object }).settings;
  return {
    now: fleet.now,
    api: { ...fleet.api, "GET /api/machine": { id: ids[machines[0]!] } },
    snapshot: {
      ...(fleet.snapshot as object),
      protocol: INSTALL_GROK_SINCE,
      protocols: each((name) => (agy[name] === "missing" ? GROK_SINCE : INSTALL_GROK_SINCE)),
      online: machines.map((name) => ids[name]!),
      status: each(() => "online"),
      held: Object.fromEntries(machines.filter((name) => agy[name] !== undefined).map((name) => [ids[name]!, {
        logins: [],
        skill: true,
        default: null,
        gateway: null,
        vims: null,
        agents: [{ provider: "codex" }, ...(agy[name] === "missing" ? [] : [{ provider: "antigravity", signed_in: agy[name] === "in" }])],
      }])),
      settings: {
        ...settings,
        machines: machines.map((name, at) => ({ id: ids[name]!, name, address: `100.64.0.${at + 20}`, key: ids[name]!.replace(/-/g, "").repeat(2) })),
        priority: machines.map((name) => ids[name]!),
        accounts: { providers: { claude: order("claude"), codex: order("codex") }, defaults: { provider: "claude", model: "claude-opus-5-6", effort: "high" } },
      },
      accounts: accounts.flatMap(({ provider, label, on, status = "ready" }, at) =>
        on.map((name, where) => ({
          id: numbered(at * 100 + where, "b2"),
          owner: ids[name]!,
          provider,
          ...(provider !== "claude" && { kind: "subscription" }),
          identity: provider === "grok" ? `acme/${name}/${label}` : `acme/${label}`,
          email: label,
          directory: `/home/alex/.foundry/accounts/${provider}-${label}`,
          status,
        })),
      ),
    },
  } as unknown as { now: number; api: Api; snapshot: Snapshot };
}

const [TRILOGY, PERSONAL, W1, W2, W3, W4, W5] = ["trilogy-mac", "personal-mac", "foundry-w1", "foundry-w2", "foundry-w3", "foundry-w4", "foundry-w5"] as const;

const drawnAccounts: Drawn = {
  machines: [TRILOGY, PERSONAL, W1, W2, W3, W4, W5],
  accounts: [
    { provider: "claude", label: "Work", on: [TRILOGY, W1, W2, W3, W5] },
    { provider: "claude", label: "Personal", on: [TRILOGY, PERSONAL, W2] },
    { provider: "claude", label: "Team", on: [W1, W2, W4, W5] },
    { provider: "codex", label: "Work", on: [TRILOGY, PERSONAL] },
    { provider: "codex", label: "Personal", on: [PERSONAL, W1, W2] },
  ],
  agy: { [TRILOGY]: "in", [PERSONAL]: "in", [W1]: "in", [W2]: "out", [W3]: "out", [W4]: "missing", [W5]: "out" },
};

const drawnAccess: Drawn = {
  machines: [PERSONAL, TRILOGY, W4, W1, W2],
  accounts: [
    { provider: "grok", label: "Work", on: [TRILOGY] },
    { provider: "grok", label: "Personal", on: [W4], status: "signed_out" },
    { provider: "claude", label: "Work", on: [PERSONAL, TRILOGY, W4, W1, W2] },
    { provider: "claude", label: "Personal", on: [PERSONAL, TRILOGY] },
    { provider: "codex", label: "Work", on: [PERSONAL, TRILOGY] },
  ],
  agy: { [PERSONAL]: "in", [TRILOGY]: "in", [W4]: "missing" },
};

const LONG = `${"a-very-long-name-of-a-person-who-signs-in-here".padEnd(51, "x")}@acme.dev`;
const twelve = Array.from({ length: 12 }, (_, at) => `foundry-w${at + 1}`);
const crowded: Drawn = {
  machines: twelve,
  accounts: [
    { provider: "claude", label: "Work", on: twelve },
    { provider: "claude", label: LONG, on: [twelve[0]!, twelve[11]!] },
  ],
  agy: {},
};

const ACCOUNTS = "/settings/accounts";
const ACCESS = "/settings/accounts/access";

const test = settingsTest({ frames: ["accounts"], ...fleetOf(drawnAccounts) });
const access = settingsTest({ frames: ["account-access"], ...fleetOf(drawnAccess) });
const wide = settingsTest({ frames: [], ...fleetOf(crowded) });

const sideways = (part: Locator) => part.evaluate((one) => one.scrollWidth - one.clientWidth);
const tops = (parts: Locator[]) => Promise.all(parts.map(async (one) => (await one.boundingBox())!.y));
const inOrder = async (parts: Locator[]) => {
  const at = await tops(parts);
  expect(at).toEqual([...at].sort((a, b) => a - b));
};

for (const theme of themes) {
  test(`${theme}: AI accounts is the accounts frame`, async ({ page, guard }) => {
    const antigravity = "Antigravity accounts";
    const drawnRow = "Antigravity · Personal";
    await compareSettings(page, guard, {
      theme,
      frame: "accounts",
      open: ACCOUNTS,
      reference: {
        remove: [
          "Antigravity · Work",
          `${drawnRow}/ellipsis`,
          `${drawnRow}/Switch account#2 of 2`,
          `${drawnRow}/Switch account#1 of 2`,
          `${antigravity}/plus#1 of 7`,
          `${antigravity}/Add account`,
          "Machine access key/Switch account",
          "Machine access key/Switch login",
        ],
        blank: [
          "Drag accounts into priority order. Each machine uses the first signed-in account for that provider.",
          "Machine access key/Backup#2 of 2",
          "7 accounts across 7 machines",
          `${antigravity}/2 accounts`,
          `${drawnRow}/Personal`,
        ],
      },
      app: (pane) => {
        const google = pane.getByRole("region", { name: "Antigravity" });
        return {
          blank: [
            pane.getByText("Drag Claude and Codex accounts to set priority."),
            pane.getByTestId("account-legend").getByText("Not in use"),
            pane.getByText("6 accounts across 7 machines"),
            google.getByText("1 account", { exact: true }),
            google.getByTestId("account-email"),
            google.getByRole("button", { name: `Google account on ${TRILOGY}: First choice` }),
            google.getByRole("button", { name: `Google account on ${W1}: First choice` }),
          ],
        };
      },
    });
  });

  access(`${theme}: Account access is the account-access frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "account-access",
      open: ACCESS,
      reference: {
        remove: [
          "Grok/Account priority",
          "Grok/Prefer Work when available",
          "Grok/Manage  →",
          "Grok/Divider#4 of 4",
          "Antigravity/Account details#2 of 2",
          "Antigravity/Account details#1 of 2",
          "Claude and Codex/State", "Claude and Codex/Track",
          "Claude and Codex/Remove",
          "Claude and Codex/Sign in elsewhere",
        ],
      },
      app: (pane) => {
        const row = (card: string, at: number) => pane.getByRole("region", { name: card }).getByRole("listitem").nth(at);
        const button = (card: string, at: number, name: string) => row(card, at).getByRole("button", { name, exact: true });
        const both = "Claude and Codex";
        return {
          remove: [button("Grok", 0, "Remove"), button("Grok", 1, "Remove"), ...[0, 1, 2].flatMap((at) => [button(both, at, "Remove"), row(both, at).getByRole("switch").locator("xpath=..")]), button(both, 1, "Sign in elsewhere"), button(both, 2, "Sign in elsewhere")],
        };
      },
    });
  });

  test(`${theme}: on a phone AI accounts is in the drawn order and does not scroll sideways`, async ({ page, guard }, info) => {
    await page.setViewportSize({ width: 390, height: 1620 });
    const pane = await openSettings(page, guard, theme, ACCOUNTS);
    const title = pane.getByRole("heading", { name: "AI accounts", exact: true });
    await expect(title).toHaveCSS("font-size", "26px");
    const heading = (name: string) => pane.getByRole("heading", { name, exact: true });
    await inOrder([title, heading("Session defaults"), pane.getByRole("button", { name: "Add account", exact: true }), heading("Account priority"), heading("Claude"), heading("Codex"), heading("Antigravity"), pane.getByRole("link", { name: "Grok and provider access" }), pane.getByRole("link", { name: "Machine sign-ins" })]);
    expect((await pane.getByRole("button", { name: "Add account", exact: true }).boundingBox())!.height).toBe(46);
    expect((await pane.getByRole("list", { name: "Claude accounts" }).getByRole("listitem").first().boundingBox())!.height).toBe(69);
    expect(await sideways(pane)).toBe(0);
    await expect(pane.getByTestId("settings-main")).toHaveCSS("background-image", "none");
    await page.screenshot({ path: info.outputPath(`mobile-accounts-${theme}.png`) });
  });

  access(`${theme}: on a phone Account access is in the drawn order and does not scroll sideways`, async ({ page, guard }, info) => {
    await page.setViewportSize({ width: 390, height: 1024 });
    const pane = await openSettings(page, guard, theme, ACCESS);
    const title = pane.getByRole("heading", { name: "Account access", exact: true });
    await expect(title).toHaveCSS("font-size", "26px");
    const heading = (name: string) => pane.getByRole("heading", { name, exact: true });
    const add = pane.getByRole("button", { name: "Add account", exact: true });
    await inOrder([title, heading("Grok"), heading("Antigravity"), heading("Claude and Codex"), add]);
    expect((await add.boundingBox())!.height).toBe(46);
    expect(await sideways(pane)).toBe(0);
    await expect(pane.getByTestId("settings-main")).toHaveCSS("background-image", "none");
    await page.screenshot({ path: info.outputPath(`mobile-account-access-${theme}.png`) });
  });
}

const clippedRings = (pane: Locator) =>
  pane.getByTestId("settings-main").evaluate((main) => {
    const controls = [...main.querySelectorAll<HTMLElement>("button, a, input")].filter((one) => one.checkVisibility());
    const clipped: string[] = [];
    let drawn = 0;
    for (const one of controls) {
      one.focus();
      const look = getComputedStyle(one);
      if (look.outlineStyle === "none" || !one.matches(":focus-visible")) continue;
      drawn++;
      const out = parseFloat(look.outlineWidth) + parseFloat(look.outlineOffset);
      const box = one.getBoundingClientRect();
      for (let up = one.parentElement; up && main.contains(up); up = up.parentElement) {
        const { overflowX, overflowY } = getComputedStyle(up);
        const edge = up.getBoundingClientRect();
        const across = overflowX === "hidden" && (box.left - out < edge.left - 0.5 || box.right + out > edge.right + 0.5);
        const down = overflowY === "hidden" && (box.top - out < edge.top - 0.5 || box.bottom + out > edge.bottom + 0.5);
        if (across || down) clipped.push(one.getAttribute("aria-label") ?? one.textContent ?? "");
      }
    }
    return { clipped, drawn };
  });

for (const [where, width] of [["on a phone", 390], ["on a desktop", 1440]] as const) {
  for (const [name, route, run] of [["AI accounts", ACCOUNTS, test], ["Account access", ACCESS, access]] as const) {
    run(`${where} no focus ring on ${name} is cut off`, async ({ page, guard }) => {
      await page.setViewportSize({ width, height: 1620 });
      const pane = await openSettings(page, guard, "light", route);
      await expect(pane.getByRole("heading", { name, exact: true })).toBeVisible();
      await page.keyboard.press("Tab");
      const { clipped, drawn } = await clippedRings(pane);
      expect(drawn).toBeGreaterThan(5);
      expect(clipped).toEqual([]);
    });
  }
}

wide("with 12 machines the table scrolls inside its card, and Provider and Account stay", async ({ page, guard }) => {
  const pane = await openSettings(page, guard, "light", ACCOUNTS);
  const table = pane.getByTestId("account-table");
  const scroller = table.locator("> div");
  await expect(pane.getByTestId("machine-column")).toHaveCount(12);
  expect(await sideways(scroller)).toBeGreaterThan(0);
  expect(await sideways(pane)).toBe(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth)).toBeLessThanOrEqual(0);

  const card = (await table.boundingBox())!;
  const fixed = [table.getByRole("heading", { name: "Claude" }), table.getByTestId("account-email").first(), table.getByText("Provider", { exact: true }), table.getByText("Account", { exact: true })];
  const before = await Promise.all(fixed.map((one) => one.boundingBox()));
  const last = pane.getByTestId("machine-column").last();
  expect((await last.boundingBox())!.x).toBeGreaterThan(card.x + card.width);
  await scroller.evaluate((one) => one.scrollTo({ left: one.scrollWidth }));
  const moved = (await last.boundingBox())!;
  expect(moved.x + moved.width).toBeLessThanOrEqual(card.x + card.width);
  expect(await Promise.all(fixed.map((one) => one.boundingBox()))).toEqual(before);
  expect(await sideways(pane)).toBe(0);
});

wide("a 60-character email moves no column, and the keyboard brings a hidden cell into view", async ({ page, guard }) => {
  const pane = await openSettings(page, guard, "light", ACCOUNTS);
  expect(LONG).toHaveLength(60);
  const [short, long] = [pane.getByRole("listitem").filter({ hasText: "Work" }).first(), pane.getByRole("listitem").filter({ hasText: LONG })];
  const columns = (row: Locator) => row.getByTestId("account-cell").evaluateAll((cells) => cells.map((cell) => cell.getBoundingClientRect().x));
  expect(await columns(long)).toEqual(await columns(short));
  await expect(long.getByTestId("account-email")).toHaveAttribute("title", LONG);
  expect(await long.getByTestId("account-email").evaluate((one) => one.scrollWidth > one.clientWidth)).toBe(true);

  await long.getByTestId("account-cell").first().focus();
  for (let at = 1; at < 12; at++) await page.keyboard.press("Tab");
  const hidden = long.getByRole("button", { name: `${LONG} on foundry-w12: Not in use` });
  await expect(hidden).toBeFocused();
  const [cell, card] = [(await hidden.boundingBox())!, (await pane.getByTestId("account-table").boundingBox())!];
  expect(cell.x + cell.width).toBeLessThanOrEqual(card.x + card.width);
  expect(cell.x).toBeGreaterThanOrEqual(card.x + 336);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menuitem").first()).toBeFocused();
});
