import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator, type Page, type WebSocketRoute } from "@playwright/test";
import { ANTIGRAVITY_SINCE } from "../src/generated/limits";
import { compareSettings, openSettings, settingsTest, type Theme, themes } from "./settings-visual";
import { settle, type Api, type Guard, type Snapshot } from "./visual";

interface Held {
  logins: string[];
  service_tokens?: string[];
  skill: boolean;
  default: string;
  gateway: null;
  vims: null;
}

const TOKEN = "•".repeat(16);
const DEFAULT = "tomkaczocha";
const LOGIN = "rawphp";
const NAMES = ["trilogy-mac", "personal-mac", "foundry-w1", "foundry-w2", "foundry-w3", "foundry-w4", "foundry-w5"] as const;
type Name = (typeof NAMES)[number];

const LOGINS: Record<Name, string[]> = {
  "trilogy-mac": [DEFAULT, LOGIN],
  "personal-mac": [],
  "foundry-w1": [DEFAULT],
  "foundry-w2": [DEFAULT],
  "foundry-w3": [DEFAULT],
  "foundry-w4": [DEFAULT, LOGIN],
  "foundry-w5": [],
};

const EVERYWHERE = ["gitlab:build-bot", "bitbucket:build-bot", "service:ci.example.org"];
const ON_TWO = ["gitlab:packages", "bitbucket:team-ci", "service:npm.example.org"];

const SERVICE_TOKENS: Record<Name, string[] | undefined> = {
  "trilogy-mac": [...EVERYWHERE, ...ON_TWO],
  "personal-mac": [],
  "foundry-w1": EVERYWHERE,
  "foundry-w2": EVERYWHERE,
  "foundry-w3": EVERYWHERE,
  "foundry-w4": [...EVERYWHERE, ...ON_TWO],
  "foundry-w5": undefined,
};

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & {
  settings: Record<string, unknown>;
  protocol: number;
};
const overview = fleet.api["GET /api/factory"] as { settings: object };
const me = (fleet.api["GET /api/machine"] as { id: string }).id;

const idOf = (name: Name) => (name === "trilogy-mac" ? me : `${String(NAMES.indexOf(name) + 1).padStart(8, "0")}-0000-4000-8000-00000000000a`);
const nameOf = (id: string) => NAMES.find((name) => idOf(name) === id)!;
const held = (logins: string[], service_tokens?: string[]): Held => ({
  logins,
  ...(service_tokens && { service_tokens }),
  skill: true,
  default: DEFAULT,
  gateway: null,
  vims: null,
});
const perMachine = <T>(names: readonly Name[], value: (name: Name) => T) => Object.fromEntries(names.map((name) => [idOf(name), value(name)]));

const reached = NAMES.filter((name) => name !== "personal-mac");
const protocol = Math.max(ANTIGRAVITY_SINCE, snapshot.protocol);

const drawn = {
  now: fleet.now,
  api: {
    ...fleet.api,
    "GET /api/factory": {
      ...overview,
      settings: {
        ...overview.settings,
        project_defaults: { login: DEFAULT, on: false, priority: "normal" },
      },
    },
  },
  snapshot: {
    ...snapshot,
    protocol,
    settings: {
      ...snapshot.settings,
      machines: NAMES.map((name, at) => ({
        id: idOf(name),
        name,
        address: `100.64.0.${at + 10}`,
        key: idOf(name).replace(/-/g, "").repeat(2),
      })),
      priority: NAMES.map(idOf),
    },
    online: reached.map(idOf),
    status: perMachine(NAMES, (name) => (name === "personal-mac" ? "offline" : "online")),
    protocols: perMachine(reached, () => protocol),
    capabilities: perMachine(reached, (name) => ({
      machine_settings: name !== "foundry-w5",
      hosts: true,
    })),
    held: perMachine(NAMES, (name) => held(LOGINS[name], SERVICE_TOKENS[name])),
  },
} as unknown as { now: number; api: Api; snapshot: Snapshot };

const test = settingsTest({
  frames: ["credentials", "credentials-token", "credentials-add", "credentials-saved", "credentials-failed", "credentials-services", "credentials-gitlab", "credentials-bitbucket", "credentials-other", "credentials-add-service"],
  ...drawn,
});

async function takeTokens(page: Page, refusing?: Name) {
  let events: WebSocketRoute | undefined;
  await page.routeWebSocket(/\/api\/events/, (socket) => {
    events = socket;
    socket.send(JSON.stringify(drawn.snapshot));
  });
  const sent: string[] = [];
  await page.route("**/api/machines/*/secrets", async (route) => {
    const id = new URL(route.request().url()).pathname.split("/").at(-2)!;
    const name = nameOf(id);
    sent.push(name);
    if (name === refusing)
      return route.fulfill({
        status: 500,
        contentType: "application/json",
        body: JSON.stringify({ error: "the disk is full" }),
      });
    await route.fulfill({ status: 204 });
    events!.send(
      JSON.stringify({
        type: "held",
        machine: id,
        held: held([...LOGINS[name], LOGIN], SERVICE_TOKENS[name]),
      }),
    );
  });
  return sent;
}

const account = (page: Page, login: string) => page.getByRole("list", { name: "GitHub accounts" }).getByRole("button", { name: new RegExp(`^${login}`) });
const row = (pane: Locator, name: Name) => pane.getByRole("list", { name: "Machine access" }).getByRole("listitem", { name });
const openMachine = (pane: Locator, ...names: Name[]) => names.map((name) => row(pane, name).locator("[data-open-machine]"));

async function choose(page: Page, guard: Guard, theme: Theme) {
  const pane = await openSettings(page, guard, theme, "/settings/credentials");
  await account(page, LOGIN).click();
  await expect(page.getByRole("heading", { name: LOGIN })).toBeVisible();
  return pane;
}

async function enterToken(page: Page, guard: Guard, theme: Theme) {
  const pane = await choose(page, guard, theme);
  await pane.getByRole("button", { name: "Add token", exact: true }).click();
  await page.getByLabel("Personal access token").fill(TOKEN);
  await page.getByLabel("Personal access token").blur();
  return pane;
}

async function save(page: Page, guard: Guard, theme: Theme, refusing?: Name) {
  const sent = await takeTokens(page, refusing);
  const pane = await enterToken(page, guard, theme);
  await pane.getByRole("button", { name: "Add token on 3 machines" }).click();
  await expect(pane.getByRole("list", { name: "Machine access" })).toBeVisible();
  await expect(account(page, LOGIN)).toContainText(refusing ? "4 of 7" : "5 of 7");
  expect(sent).toEqual(["foundry-w1", "foundry-w2", "foundry-w3"]);
  return pane;
}

test.use({
  launchOptions: [
    async ({ launchOptions }, use) => {
      await use({ ...launchOptions, args: [...(launchOptions.args ?? []), "--disable-lcd-text"] });
    },
    { scope: "worker" },
  ],
});

for (const theme of themes) {
  test(`${theme}: an account that three machines still need matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "credentials",
      name: "credentials",
      open: choose,
      reference: { remove: ["Fleet maintenance  →"] },
      app: (pane) => ({ blank: openMachine(pane, "trilogy-mac") }),
    });
  });

  test(`${theme}: the form that adds a token matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "credentials-token",
      name: "credentials-token",
      open: enterToken,
    });
  });

  test(`${theme}: the form that adds an account matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "credentials-add",
      name: "credentials-add",
      open: async (page, guard, theme) => {
        const pane = await openSettings(page, guard, theme, "/settings/credentials");
        await pane.getByRole("button", { name: "Add account" }).click();
        await page.getByLabel("GitHub login").fill("release-bot");
        await page.getByLabel("Personal access token").fill(TOKEN);
        await page.getByLabel("Personal access token").blur();
        return pane;
      },
    });
  });

  test(`${theme}: a token saved on three machines matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "credentials-saved",
      name: "credentials-saved",
      open: (page, guard, theme) => save(page, guard, theme),
      reference: { remove: ["Fleet maintenance  →"] },
      app: (pane) => ({
        blank: openMachine(pane, "trilogy-mac", "foundry-w1", "foundry-w2", "foundry-w3"),
      }),
    });
  });

  test(`${theme}: a save that one machine refused matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "credentials-failed",
      name: "credentials-failed",
      open: (page, guard, theme) => save(page, guard, theme, "foundry-w3"),
      reference: { remove: ["Fleet maintenance  →"] },
      app: (pane) => ({
        remove: [row(pane, "foundry-w3").getByText("the disk is full")],
        blank: openMachine(pane, "trilogy-mac", "foundry-w1", "foundry-w2"),
      }),
    });
  });
}

interface Drawn {
  service: string;
  frame: string;
  list: string;
  chosen: string;
  preview: string;
  intro: string;
  notes: string[];
}

const SELECT = "Select an account to see which machines have its token.";
const BY_HOSTNAME = "Store a token for a service by hostname.";

const SERVICES: Drawn[] = [
  { service: "GitLab", frame: "credentials-gitlab", list: "GitLab accounts", chosen: "packages", preview: "GitLab preview · Select an account to see wh", intro: SELECT, notes: ["Build automation", "Package publishing"] },
  { service: "Bitbucket", frame: "credentials-bitbucket", list: "Bitbucket accounts", chosen: "team-ci", preview: "Bitbucket preview · Select an account to see ", intro: SELECT, notes: ["Build automation", "Continuous integration"] },
  { service: "Other services", frame: "credentials-other", list: "Other services", chosen: "npm.example.org", preview: "Custom services preview · Store a token for a", intro: BY_HOSTNAME, notes: ["Build server", "Package registry"] },
];

const serviceMenu = (page: Page) => page.getByRole("menu", { name: "Choose a service" });

async function openMenu(page: Page) {
  await page.getByRole("heading", { name: /^(GitHub|GitLab|Bitbucket|Other services)$/ }).getByRole("button").click();
  await expect(serviceMenu(page)).toBeVisible();
}

async function openService(page: Page, guard: Guard, theme: Theme, service: string) {
  const pane = await openSettings(page, guard, theme, "/settings/credentials");
  await openMenu(page);
  await serviceMenu(page).getByRole("menuitemradio", { name: service }).click();
  await expect(page.getByRole("heading", { name: service, exact: true })).toBeVisible();
  return pane;
}

for (const theme of themes) {
  test(`${theme}: the menu of services matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "credentials-services",
      name: "credentials-services",
      open: async (page, guard, theme) => {
        const pane = await choose(page, guard, theme);
        await openMenu(page);
        return pane;
      },
      reference: { remove: ["Fleet maintenance  →"], blank: ["GitLab", "Bitbucket", "Other services"].map((service) => `Choose a service/${service}/Preview`) },
      app: (pane) => ({
        blank: [
          pane.locator('li[aria-label="trilogy-mac"] [data-open-machine]'),
          ...["GitLab", "Bitbucket", "Other services"].map((service) => serviceMenu(pane.page()).getByRole("menuitemradio", { name: service }).getByText("2 accounts")),
        ],
      }),
    });
  });

  for (const { service, frame, list, chosen, preview, intro, notes } of SERVICES) {
    test(`${theme}: an account under ${service} that three machines still need matches its frame`, async ({ page, guard }) => {
      await compareSettings(page, guard, {
        theme,
        frame,
        name: frame,
        open: async (page, guard, theme) => {
          const pane = await openService(page, guard, theme, service);
          await pane.getByRole("list", { name: list }).getByRole("button", { name: new RegExp(`^${chosen}`) }).click();
          await expect(page.getByRole("heading", { name: chosen })).toBeVisible();
          return pane;
        },
        reference: { remove: ["Fleet maintenance  →"], blank: [preview, ...notes] },
        app: (pane) => ({
          remove: (["trilogy-mac", "foundry-w4"] as const).map((name) => row(pane, name).locator("[data-remove-token]")),
          blank: [...openMachine(pane, "trilogy-mac"), pane.getByText(intro, { exact: true })],
        }),
      });
    });
  }

  test(`${theme}: the form that adds a service matches its frame`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "credentials-add-service",
      name: "credentials-add-service",
      open: async (page, guard, theme) => {
        const pane = await openService(page, guard, theme, "Other services");
        await pane.getByRole("button", { name: "Add service" }).click();
        await page.getByLabel("Service hostname").fill("git.example.org");
        await page.getByLabel("Access token").fill(TOKEN);
        await page.getByLabel("Access token").blur();
        return pane;
      },
      reference: { blank: ["Custom services preview · Store a token for a", "Build server", "Package registry"] },
      app: (pane) => ({ blank: [pane.getByText(BY_HOSTNAME, { exact: true })] }),
    });
  });
}

test("Retry starts at the same place whatever width the machine's fonts give the word", async ({ page, guard }) => {
  const pane = await save(page, guard, "light", "foundry-w3");
  const retry = row(pane, "foundry-w3").getByRole("button", { name: "Retry foundry-w3" });
  const start = () => retry.evaluate((button) => {
    const word = document.createRange();
    word.selectNodeContents(button);
    return { left: word.getBoundingClientRect().left, width: word.getBoundingClientRect().width };
  });
  const usual = await start();
  await retry.evaluate((button) => button.style.setProperty("letter-spacing", "-0.5px"));
  const narrow = await start();
  expect(narrow.width).toBeLessThan(usual.width);
  expect(narrow.left).toBe(usual.left);
});

test("Retry on a machine that already holds the token opens the form, over the link that covers its row", async ({ page, guard }) => {
  await takeTokens(page, "foundry-w4");
  const pane = await enterToken(page, guard, "light");
  const box = (name: Name) => pane.getByRole("list", { name: "Choose machines" }).getByRole("listitem", { name }).getByRole("checkbox");
  await box("foundry-w4").check();
  await pane.getByRole("button", { name: "Add token on 4 machines" }).click();
  await expect(row(pane, "foundry-w4")).toContainText("Save failed");
  await expect(row(pane, "foundry-w4").getByRole("link", { name: "foundry-w4" })).toBeVisible();
  const before = page.url();

  await pane.getByRole("button", { name: "Retry foundry-w4" }).click({ timeout: 5000 });

  await expect(box("foundry-w4")).toBeChecked();
  await expect(pane.getByText("1 selected")).toBeVisible();
  expect(page.url()).toBe(before);
});

test("the machines look locked while a save is running", async ({ page, guard }) => {
  const pane = await enterToken(page, guard, "light");
  let release = () => {};
  const released = new Promise<void>((resolve) => (release = resolve));
  await page.route("**/api/machines/*/secrets", async (route) => {
    await released;
    await route.fulfill({ status: 204 });
  });
  const machine = pane.getByRole("list", { name: "Choose machines" }).getByRole("listitem", { name: "foundry-w2" });
  const box = machine.getByRole("checkbox");
  const label = machine.locator("label");
  await expect(box).toHaveCSS("opacity", "1");
  await expect(label).toHaveCSS("cursor", "pointer");
  await pane.getByRole("button", { name: "Add token on 3 machines" }).click();
  await expect(box).toBeDisabled();
  await expect(box).toHaveCSS("opacity", "0.5");
  await expect(label).not.toHaveCSS("cursor", "pointer");
  release();
  await expect(pane.getByText("Token saved on 3 machines")).toBeVisible();
});

test("the filled buttons brighten under the pointer", async ({ page, guard }) => {
  const pane = await choose(page, guard, "light");
  for (const name of ["Add account", "Add token"]) {
    const button = pane.getByRole("button", { name, exact: true });
    await expect(button).toHaveCSS("filter", "none");
    await button.hover();
    await expect(button).toHaveCSS("filter", "brightness(1.1)");
  }
});

for (const theme of themes) {
  test(`${theme}: the button that removes a token has a red border, text and hover, unlike Cancel`, async ({ page, guard }) => {
    const pane = await openService(page, guard, theme, "GitLab");
    await pane.locator("[data-remove-token]").first().click();
    const remove = pane.getByRole("button", { name: "Remove", exact: true });
    const cancel = pane.getByRole("button", { name: "Cancel", exact: true });
    const css = (button: Locator, property: string) => button.evaluate((el, name) => getComputedStyle(el).getPropertyValue(name), property);
    for (const property of ["color", "border-top-color"]) expect(await css(remove, property), property).not.toBe(await css(cancel, property));
    await cancel.hover();
    const neutral = await css(cancel, "background-color");
    const resting = await css(remove, "background-color");
    await remove.hover();
    const hovered = await css(remove, "background-color");
    expect(hovered).not.toBe(resting);
    expect(hovered).not.toBe(neutral);
  });
}

for (const theme of themes) {
  test(`${theme}: every icon on the page is drawn in its own text colour`, async ({ page, guard }) => {
    const drawnIn = (icon: Locator) => icon.evaluateAll((all) => all.map((svg) => [getComputedStyle(svg.querySelector("path")!).fill, getComputedStyle(svg).color]));
    const matching = async (icons: Locator) => {
      const colours = await drawnIn(icons);
      expect(colours.length).toBeGreaterThan(0);
      for (const [fill, text] of colours) expect(fill).toBe(text);
    };
    const pane = await choose(page, guard, theme);
    const arrow = (login: string) => drawnIn(account(page, login).locator("svg"));
    expect((await arrow(LOGIN))[0]![0]).not.toBe((await arrow(DEFAULT))[0]![0]);
    await matching(pane.locator("svg"));
    await pane.getByRole("button", { name: "Add token", exact: true }).click();
    await matching(pane.locator("svg"));
  });
}

test("at 320, 390 and 1280 wide long logins with the same start are each shown whole", async ({ page, guard }) => {
  const long = ["eu", "us"].flatMap((end) => [`acme-platform-release-automation-bot-${end}`, `acmeplatformreleaseautomationbotfor${end}`]);
  await page.routeWebSocket(/\/api\/events/, (socket) => socket.send(JSON.stringify({ ...drawn.snapshot, held: perMachine(NAMES, () => held([DEFAULT, ...long])) })));
  await page.setViewportSize({ width: 320, height: 900 });
  const pane = await openSettings(page, guard, "light", "/settings/credentials");
  for (const width of [320, 390, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    await settle(page, guard);
    for (const login of long) {
      const words = account(page, login).getByText(login, { exact: true });
      await expect(words, `${login} at ${width} wide`).toBeVisible();
      expect(await words.evaluate((el) => el.scrollWidth - el.clientWidth), `${login} at ${width} wide`).toBeLessThanOrEqual(0);
    }
    expect(await pane.evaluate((el) => el.scrollWidth - el.clientWidth), `the page at ${width} wide`).toBeLessThanOrEqual(0);
  }
});

test("from 768 to 1280 wide the chosen account's login and count each stay on one line", async ({ page, guard }) => {
  await page.setViewportSize({ width: 768, height: 900 });
  await openSettings(page, guard, "light", "/settings/credentials");
  const login = page.getByRole("heading", { name: DEFAULT });
  for (const width of [768, 860, 1024, 1280]) {
    await page.setViewportSize({ width, height: 900 });
    await settle(page, guard);
    await expect(page.getByRole("link", { name: "Project defaults →" })).toBeVisible();
    expect((await login.boundingBox())!.height, `the login at ${width} wide`).toBe(28);
    expect((await page.getByText("5 of 7 machines confirmed").boundingBox())!.height, `the count at ${width} wide`).toBeLessThan(28);
  }
});
