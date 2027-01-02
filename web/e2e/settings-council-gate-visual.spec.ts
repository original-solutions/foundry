/// <reference lib="dom" />
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator, type Page } from "@playwright/test";
import { compareSettings, openReference, openSettings, settingsTest, themes, type Comparison, type Theme } from "./settings-visual";
import { settle, type Api, type Guard, type Snapshot } from "./visual";

interface Account {
  id: string;
  owner: string;
  provider: string;
  identity: string;
}

interface Fixture {
  now: number;
  snapshot: Snapshot & { settings: { machines: { id: string }[]; council: { members: unknown[] }; accounts: object }; held: Record<string, object>; accounts: Account[] };
  api: Api;
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/council.json"), "utf8")) as Fixture;
const references = path.resolve(import.meta.dirname, "../../docs/specs/council-decisions");
const WIDE = ["gate-setup", "gate-off", "gate-on", "unassigned-lens", "pending-seat", "four-seats", "council", "add-seat", "accounts-menu", "models-menu", "seat-chosen", "add-lens"];
const renders = path.resolve(import.meta.dirname, "../test-results/settings-visual");
const GATE = "/settings/council-gate";
const COUNCIL_LINE = "Enable shadow reviews alongside Review Gate. Council can already vote on questions.";

const FLEET = ["trilogy-mac", "personal-mac", "studio-1", "studio-2", "studio-3", "studio-4", "studio-5"];
const SIGNED_IN: [provider: string, identity: string, label: string, machines: string][] = [
  ["claude", "claude-work", "Work", "1011101"],
  ["claude", "claude-personal", "Personal", "1101000"],
  ["claude", "claude-team", "Team", "0011011"],
  ["codex", "codex-work", "Work", "1100000"],
  ["codex", "codex-personal", "Personal", "0111000"],
];
const ordered = (provider: string) => ({ order: SIGNED_IN.flatMap(([on, identity]) => (on === provider ? [identity] : [])) });
const DRAWN_ORDER = { providers: { claude: ordered("claude"), codex: ordered("codex") } };
const DRAWN_ACCOUNTS = 38 + 40 * SIGNED_IN.length;

const LENSES = ["correctness", "shipping_risk", "intent"];
const ACCESSIBILITY = { id: "accessibility", name: "Accessibility", question: "Can someone complete the changed flow using only a keyboard and a screen reader?" };
const threeSeats = LENSES.map((lens) => ({ lens, account: "claude-work" }));
const codexSeat = { lens: "correctness", account: "codex-work", codex: { model: "gpt-5.4", effort: "high" } };

const { snapshot, api } = fixture;
const first = snapshot.settings.machines[0]!;
const machines = FLEET.map((name, at) => ({ ...first, id: at === 0 ? first.id : `00000000-0000-4000-9000-00000000000${at}`, name, address: `100.64.0.2${at}` }));
const each = <T>(value: (id: string) => T) => Object.fromEntries(machines.map(({ id }) => [id, value(id)]));

function council(stored: object): Snapshot {
  return {
    ...snapshot,
    settings: { ...snapshot.settings, accounts: { ...snapshot.settings.accounts, ...DRAWN_ORDER }, machines, priority: machines.map(({ id }) => id), council: { ...snapshot.settings.council, ...stored } },
    online: machines.map(({ id }) => id),
    held: each(() => snapshot.held[first.id]!),
    status: each(() => "online"),
    accounts: SIGNED_IN.flatMap(([provider, identity, label, on], row) =>
      machines.flatMap(({ id }, at) => (on[at] === "1" ? [{ ...snapshot.accounts[0]!, id: `00000000-0000-4000-8000-0000000000${row}${at}`, owner: id, provider, identity, email: label }] : [])),
    ),
  };
}

const gate = { seats: threeSeats, gate: "advises" };
const answers: Api = { ...api, "GET /api/council/seats": {} };
const saves = (stored: object): Api => ({ ...answers, "POST /api/council/settings": { seq: 8, settings: council(stored).settings.council } });

const test = settingsTest({ frames: [...WIDE, "mobile-gate-setup", "mobile-gate-off", "mobile-gate-on", "mobile-add-lens"], api: answers, snapshot: council(gate), now: fixture.now, references });

const comparePage = (page: Page, guard: Guard, drawn: Comparison) => compareSettings(page, guard, { ...drawn, layer: "Settings Main", reference: { ...drawn.reference, blank: ["Top Bar"] } });
const picker = (pane: Locator) => pane.getByRole("radiogroup", { name: "Council Review Gate" });
const SWITCH = "Power · Shadow review";

const compareGate = (page: Page, guard: Guard, drawn: Comparison) =>
  compareSettings(page, guard, {
    ...drawn,
    layer: "Settings Main",
    reference: { ...drawn.reference, blank: ["Top Bar", SWITCH] },
    app: (pane) => {
      const left = drawn.app?.(pane);
      return { ...left, blank: [...(left?.blank ?? []), picker(pane)] };
    },
  });
const seatDialog = (page: Page) => page.getByTestId("seat-dialog");
const blur = (page: Page) => page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());

async function openAddSeat(page: Page, guard: Guard, theme: Theme): Promise<Locator> {
  await openSettings(page, guard, theme, GATE);
  await page.getByRole("button", { name: "Add seat", exact: true }).click();
  await expect(seatDialog(page)).toBeVisible();
  await blur(page);
  return seatDialog(page);
}

const MENU_CSS = "[data-radix-popper-content-wrapper] { position: absolute !important; will-change: auto !important; } [data-testid=accounts-menu] { box-shadow: none !important; border-radius: 0 !important; }";

async function openAccounts(page: Page): Promise<Locator> {
  await page.addStyleTag({ content: MENU_CSS });
  await seatDialog(page).getByRole("button", { name: /Agent & connected account/ }).click();
  return page.getByTestId("accounts-menu");
}

async function chooseCodexWork(page: Page) {
  const menu = await openAccounts(page);
  await menu.getByRole("button", { name: /Codex.*Work/ }).click();
  await expect(menu).toHaveCount(0);
}

async function openModels(page: Page): Promise<Locator> {
  await seatDialog(page).getByRole("button", { name: /Model on Codex/ }).click();
  return page.getByTestId("models-menu");
}

async function chooseSeat(page: Page) {
  await chooseCodexWork(page);
  await (await openModels(page)).getByRole("menuitemradio", { name: "gpt-5.4", exact: true }).click();
  await seatDialog(page).getByRole("combobox", { name: "Effort" }).selectOption("high");
  await blur(page);
}

async function addCodexSeat(page: Page, guard: Guard, theme: Theme): Promise<Locator> {
  await openAddSeat(page, guard, theme);
  await chooseSeat(page);
  await seatDialog(page).getByRole("button", { name: "Add seat", exact: true }).click();
  await expect(seatDialog(page)).toHaveCount(0);
  await blur(page);
  return page.getByTestId("settings-content");
}

const fourthEffort = (pane: Locator) => pane.getByRole("combobox", { name: "Correctness 2 effort" });

for (const theme of themes) {
  test.describe(`${theme}: `, () => {
    test.describe("with no voting members", () => {
      test.use({ snapshot: council({ members: [] }) });
      test("the page that asks for the council matches gate-setup", ({ page, guard }) =>
        comparePage(page, guard, { theme, frame: "gate-setup", open: GATE, app: (pane) => ({ remove: [pane.getByRole("region", { name: "Review seats" })] }) }));
    });

    test.describe("with the gate off", () => {
      test.use({ snapshot: council({}) });
      test("the page matches gate-off", ({ page, guard }) => compareGate(page, guard, { theme, frame: "gate-off", open: GATE, app: (pane) => ({ remove: [pane.getByRole("region", { name: "Review seats" })] }) }));

      test("the whole Council page matches council", ({ page, guard }) =>
        comparePage(page, guard, {
          theme,
          frame: "council",
          open: "/settings/council",
          reference: { unlabel: ["Ready for questions", "Member 2/Factory (high)", COUNCIL_LINE] },
          app: (pane) => ({
            unlabel: [
              pane.getByRole("region", { name: "Members saved. Foundry cannot ask them yet." }).getByRole("heading"),
              pane.getByRole("combobox", { name: "Effort" }).nth(1),
              pane.getByText(/^Enable shadow reviews alongside Review Gate\./),
            ],
          }),
        }));
    });

    test("the page matches gate-on", ({ page, guard }) => compareGate(page, guard, { theme, frame: "gate-on", open: GATE }));

    test.describe("with a lens no seat uses", () => {
      test.use({ snapshot: council({ ...gate, lenses: [ACCESSIBILITY] }) });
      test("the page matches unassigned-lens", ({ page, guard }) => compareGate(page, guard, { theme, frame: "unassigned-lens", open: GATE }));
    });

    test("a seat not yet saved matches pending-seat", ({ page, guard }) =>
      compareGate(page, guard, { theme, frame: "pending-seat", open: addCodexSeat, reference: { unlabel: ["Seat 4/Factory (high)"] }, app: (pane) => ({ unlabel: [fourthEffort(pane)] }) }));

    test.describe("with a save the daemon answers", () => {
      test.use({ api: saves({ ...gate, seats: [...threeSeats, codexSeat] }) });
      test("four saved seats match four-seats", ({ page, guard }) =>
        compareGate(page, guard, {
          theme,
          frame: "four-seats",
          open: async (...opened) => {
            const pane = await addCodexSeat(...opened);
            await pane.getByRole("button", { name: "Save 1 change" }).click();
            await expect(pane.getByText("Shadow review settings saved.")).toBeVisible();
            await blur(page);
            return pane;
          },
          reference: { unlabel: ["Seat 4/Factory (high)"], unfill: ["Seat 4"] },
          app: (pane) => ({ unlabel: [fourthEffort(pane)] }),
        }));
    });

    test("the Add seat dialog matches add-seat", ({ page, guard }) => compareSettings(page, guard, { theme, frame: "add-seat", layer: "Add seat dialog", open: openAddSeat }));

    test("the accounts the council can run on match accounts-menu", ({ page, guard }) =>
      compareSettings(page, guard, {
        theme,
        frame: "accounts-menu",
        layer: "Connected AI accounts",
        height: DRAWN_ACCOUNTS,
        covers: true,
        open: async (...opened) => {
          await openAddSeat(...opened);
          return openAccounts(page);
        },
        hover: (menu) => menu.getByRole("button", { name: /Codex.*Work/ }),
        reference: { remove: ["Add seat dialog/+  Add lens"], unfill: ["Account 2", "Account 3", "Account 5"] },
        app: (menu) => ({ remove: [menu.getByRole("button", { name: /^Grok/ })], blank: [seatDialog(page).getByRole("button", { name: "Add lens" })] }),
      }));

    test("the models an account offers match models-menu", ({ page, guard }) =>
      compareSettings(page, guard, {
        theme,
        frame: "models-menu",
        layer: "Add seat dialog",
        open: async (...opened) => {
          const dialog = await openAddSeat(...opened);
          await chooseCodexWork(page);
          await openModels(page);
          return dialog;
        },
        reference: { unlabel: ["Add seat dialog/Factory (high) selector/Factory (high)"] },
        app: (dialog) => ({ unlabel: [dialog.getByRole("combobox", { name: "Effort", includeHidden: true })] }),
      }));

    test("the model menu rings the option the keyboard is on", async ({ page, guard }) => {
      await openAddSeat(page, guard, theme);
      await chooseCodexWork(page);
      await seatDialog(page).getByRole("button", { name: /Model on Codex/ }).focus();
      await page.keyboard.press("Enter");
      const options = page.getByTestId("models-menu").getByRole("menuitemradio");
      const ringed = async (at: number) => {
        await expect(options.nth(at)).toBeFocused();
        await expect(options.nth(at)).toHaveCSS("outline-style", "solid");
        await expect(options.nth(at)).toHaveCSS("outline-width", "2px");
      };
      await ringed(0);
      await page.keyboard.press("ArrowDown");
      await ringed(1);
      await page.keyboard.press("ArrowUp");
      await ringed(0);
    });

    test("a seat ready to add matches seat-chosen", ({ page, guard }) =>
      compareSettings(page, guard, {
        theme,
        frame: "seat-chosen",
        layer: "Add seat dialog",
        open: async (...opened) => {
          const dialog = await openAddSeat(...opened);
          await chooseSeat(page);
          return dialog;
        },
        reference: { unlabel: ["Add seat dialog/Factory (high) selector/Factory (high)"] },
        app: (dialog) => ({ unlabel: [dialog.getByRole("combobox", { name: "Effort" })] }),
      }));

    test("the Add lens dialog matches add-lens", ({ page, guard }) =>
      compareSettings(page, guard, {
        theme,
        frame: "add-lens",
        layer: "Add lens dialog",
        open: async (...opened) => {
          await openSettings(...opened, GATE);
          await page.getByRole("button", { name: "Add lens", exact: true }).first().click();
          const dialog = page.getByTestId("lens-dialog");
          await dialog.getByLabel("Lens name").fill(ACCESSIBILITY.name);
          await dialog.getByLabel("Review question").fill(ACCESSIBILITY.question);
          await blur(page);
          await settle(page, guard);
          return dialog;
        },
      }));
  });
}

test.describe("on a phone", () => {
  const SLACK = 3;
  const TITLE = "Council Review Gate";
  const SEAT = { drawn: "Factory (opus) · high", app: "Factory (opus)" };

  test.use({ viewport: { width: 390, height: 844 } });

  type Places = Record<string, { x: number; y: number }>;
  type Spot = string | { drawn: string; app: string };

  const placed = (scope: Locator, anchor: string): Promise<Places> =>
    scope.evaluate((root, first) => {
      const found: [string, DOMRect][] = [];
      const seen = new Map<string, number>();
      const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        const start = walk.currentNode;
        while (walk.currentNode.nextSibling?.nodeType === Node.TEXT_NODE) walk.nextNode();
        const range = document.createRange();
        range.setStartBefore(start);
        range.setEndAfter(walk.currentNode);
        const text = range.toString().trim().replace(/\s+/g, " ");
        if (!text || !range.getBoundingClientRect().width || start.parentElement?.closest("option")) continue;
        const nth = (seen.get(text) ?? 0) + 1;
        seen.set(text, nth);
        found.push([nth === 1 ? text : `${text} (${nth})`, range.getBoundingClientRect()]);
      }
      const middle = (box: DOMRect) => box.top + box.height / 2;
      const from = middle(found.find(([text]) => text === first)![1]);
      return Object.fromEntries(found.map(([text, box]) => [text, { x: box.left, y: middle(box) - from }]));
    }, anchor);

  async function follows(page: Page, guard: Guard, theme: Theme, frame: string, anchor: string, spots: Spot[], open: () => Promise<Locator>) {
    await openReference(page, guard, theme, frame, "Page");
    const drawn = await placed(page.locator("body"), anchor);
    const app = await placed(await open(), anchor);
    for (const spot of spots) {
      const { drawn: picture, app: shown } = typeof spot === "string" ? { drawn: spot, app: spot } : spot;
      const [want, got] = [drawn[picture], app[shown]];
      expect(want, `${picture} in the picture`).toBeDefined();
      expect(got, `${shown} in the app`).toBeDefined();
      expect.soft(Math.abs(got!.x - want!.x), `how far ${shown} is from its place across: ${got!.x} for ${want!.x}`).toBeLessThanOrEqual(SLACK);
      expect.soft(Math.abs(got!.y - want!.y), `how far ${shown} is from its place down: ${got!.y} for ${want!.y}`).toBeLessThanOrEqual(SLACK);
    }
  }

  const sideways = (page: Page) => page.evaluate(() => [...document.querySelectorAll(":not(nav)")].filter((node) => node.scrollWidth > node.clientWidth && ["auto", "scroll"].includes(getComputedStyle(node).overflowX)).length + Math.max(0, document.documentElement.scrollWidth - innerWidth));

  async function openGate(page: Page, guard: Guard, theme: Theme): Promise<Locator> {
    await openSettings(page, guard, theme, GATE);
    await expect(page.getByRole("radiogroup", { name: TITLE })).toBeVisible();
    return page.getByRole("main");
  }

  const INTRO = ["Shadow review", "Each seat reviews the PR independently. Review Gate makes the final decision."];
  const LENS_LINES = ["Correctness", "Does it work, and is it tested?", "Shipping risk", "What could break? How hard is it to undo?", "Intent", "Does it do only what the issue asked?"];

  const states: { frame: string; stored: object; spots: Spot[] }[] = [
    { frame: "mobile-gate-setup", stored: { members: [] }, spots: [...INTRO, "Set up Council to enable review.", "Set up Council", "How reviews work", ...LENS_LINES] },
    { frame: "mobile-gate-off", stored: {}, spots: [...INTRO, "Council is ready for review.", "How reviews work", ...LENS_LINES] },
    {
      frame: "mobile-gate-on",
      stored: gate,
      spots: [
        ...INTRO,
        "Findings never block a PR.",
        "All seats use Claude",
        "3 independent reviews",
        "A second provider may catch issues these seats miss.",
        "Review seats",
        "Add seat +",
        "01",
        "02",
        "03",
        SEAT,
        "Claude · Work",
        "Claude · Work (2)",
        "Claude · Work (3)",
        "Review lenses",
        "Add lens",
        "Add seat",
        "Council members",
        ...LENS_LINES,
        "Correctness (2)",
        "Shipping risk (2)",
        "Intent (2)",
        "1 seat",
        "1 seat (3)",
      ],
    },
  ];

  for (const theme of themes) {
    for (const { frame, stored, spots } of states) {
      test.describe(`${theme} ${frame}`, () => {
        test.use({ snapshot: council(stored) });
        test("the page follows its picture with no sideways scroll", async ({ page, guard }) => {
          await follows(page, guard, theme, frame, TITLE, spots, async () => {
            const main = await openGate(page, guard, theme);
            await picker(main).evaluate((row) => row.setAttribute("hidden", ""));
            await expect(picker(main)).toBeHidden();
            return main;
          });
          await page.locator("[role=radiogroup][hidden]").evaluate((row) => row.removeAttribute("hidden"));
          await expect(picker(page.getByRole("main"))).toBeVisible();
          expect(await sideways(page), "parts that scroll sideways").toBe(0);
          await page.screenshot({ path: path.join(renders, `phone-${frame}-${theme}.png`), fullPage: true });
        });
      });
    }

    test(`${theme}: the Add lens dialog follows its picture with no sideways scroll`, async ({ page, guard }) => {
      const spots = ["Define the question each reviewer using this lens should answer.", "Lens name", "Review question", "Assign one or more seats to use this lens in a review. You can give different seats the same lens.", "Cancel", "Add lens (2)"];
      await follows(page, guard, theme, "mobile-add-lens", "Add lens", spots, async () => {
        await openGate(page, guard, theme);
        await page.getByRole("button", { name: "Add lens", exact: true }).click();
        const dialog = page.getByTestId("lens-dialog");
        await expect(dialog).toBeVisible();
        await settle(page, guard);
        return dialog;
      });
      expect(await sideways(page), "parts that scroll sideways").toBe(0);
      await page.screenshot({ path: path.join(renders, `phone-add-lens-${theme}.png`) });
    });
  }
});
