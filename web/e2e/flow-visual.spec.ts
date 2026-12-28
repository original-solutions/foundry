/// <reference lib="dom" />
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Page } from "@playwright/test";
import { diff, FACES, FONT_FACES, missingFonts, SHOT, size, TEST_CSS, textLines, THRESHOLD } from "./visual";

interface FactoryStatus {
  project: string;
  typical_minutes: number;
}

interface Fixture {
  now: number;
  peek: string;
  snapshot: {
    protocol: number;
    settings: { projects: { id: string; name: string }[]; factory: unknown; project_factory: Record<string, unknown> };
  };
  factory: FactoryStatus[];
  api: Record<string, unknown>;
  terminal: { id: string; bytes: string };
}

interface Guard {
  check: () => void;
}

type Frame = "pipeline" | "peek";

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Fixture;
const references = path.resolve(import.meta.dirname, "../../docs/specs/flow-board");
const fonts = path.resolve(import.meta.dirname, "../src/fonts");
const renders = path.resolve(import.meta.dirname, "../test-results/flow-visual");
const REFERENCE = "http://reference.test";
const WIDTH = 1440;
const HEIGHT = 1420;
const DRAWER = 900;
const MAX_DIFF_PIXELS = 8;

const QUALIFIERS: [string, string][] = [
  ["Need you", "oldest 2 h"],
  ["Up next", "+34 blocked"],
  ["Building", "avg 52 min"],
  ["Gate", "gates 2 of 5"],
  ["Ready for merge", "oldest 1h 12m"],
];

const lastTerminalLine = fixture.terminal.bytes.split("\r\n").at(-1) ?? "";

function appUrl(): string {
  const url = process.env.FOUNDRY_E2E_URL;
  if (!url) throw new Error("FOUNDRY_E2E_URL is not set: the e2e global setup serves the app");
  return url;
}

const VERSIONS: Record<Frame, string> = { pipeline: "v6", peek: "v7" };

function referenceHtml(frame: Frame): string {
  const html = readFileSync(path.join(references, `${frame}-${VERSIONS[frame]}.html`), "utf8");
  const stripped = html.replace(/<link\s+rel="preconnect"[^>]*>\s*/g, "").replace(/<link\s+href="https:\/\/fonts\.googleapis\.com\/[^>]*>\s*/g, "");
  if (/fonts\.(googleapis|gstatic)\.com/.test(stripped)) throw new Error(`the ${frame} reference still names Google Fonts after stripping its links`);
  return stripped.replace("</head>", `<style>${FONT_FACES}</style></head>`);
}

function referenceAnswer(pathname: string): { body: string | Buffer; contentType: string } | undefined {
  const page = /^\/(pipeline|peek)\.html$/.exec(pathname);
  if (page) return { body: referenceHtml(page[1] as Frame), contentType: "text/html; charset=utf-8" };
  const face = FACES.find(([, , file]) => pathname === `/fonts/${file}`);
  if (face) return { body: readFileSync(path.join(fonts, face[2])), contentType: "font/woff2" };
  return undefined;
}

function factoryRead(board: Fixture): unknown {
  const { settings } = board.snapshot;
  const writer = (board.api["GET /api/machine"] as { id: string }).id;
  return {
    settings: settings.factory,
    projects: settings.projects.map(({ id, name }) => {
      const status = board.factory.find((entry) => entry.project === id) ?? null;
      return { id, name, factory: settings.project_factory[id], writer: status ? writer : null, status };
    }),
  };
}

function answer(board: Fixture, key: string): { json: unknown } | undefined {
  if (key === "GET /api/factory") return { json: factoryRead(board) };
  return key in board.api ? { json: board.api[key] } : undefined;
}

async function own(page: Page, board: Fixture = fixture): Promise<Guard> {
  const app = new URL(appUrl());
  const unanswered: string[] = [];
  await page.route(
    () => true,
    async (route) => {
      const url = new URL(route.request().url());
      if (url.origin === app.origin && !url.pathname.startsWith("/api/")) return route.continue();
      if (url.origin === REFERENCE) {
        const answer = referenceAnswer(url.pathname);
        if (answer) return route.fulfill({ status: 200, ...answer });
      }
      unanswered.push(url.href);
      return route.abort("blockedbyclient");
    },
  );
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const key = `${request.method()} ${url.pathname}`;
    const found = url.origin === app.origin && url.search === "" ? answer(board, key) : undefined;
    if (found) return route.fulfill({ status: 200, ...found });
    unanswered.push(url.href);
    return route.abort("blockedbyclient");
  });
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        ws.send(JSON.stringify(board.snapshot));
        for (const status of board.factory) ws.send(JSON.stringify({ type: "factory_status", protocol: board.snapshot.protocol, status }));
        return;
      }
      if (url.host === app.host && url.pathname === `/api/terminals/${encodeURIComponent(board.terminal.id)}`) {
        ws.onMessage(() => {});
        ws.send(Buffer.from(board.terminal.bytes, "utf8"));
        return;
      }
      unanswered.push(url.href);
      void ws.close({ code: 1008, reason: "not in the fixture" });
    },
  );
  return {
    check: () => {
      if (unanswered.length > 0) throw new Error(unanswered.map((url) => `unanswered request: ${url}`).join("\n"));
    },
  };
}

const test = base.extend<{ guard: Guard }>({
  guard: async ({ page }, provide) => {
    const guard = await own(page);
    await provide(guard);
    guard.check();
  },
});

test.use({ viewport: { width: WIDTH, height: HEIGHT }, deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

async function settle(page: Page, guard: Guard) {
  guard.check();
  expect(await missingFonts(page), "fonts that are not loaded").toEqual([]);
  await page.mouse.move(0, 0);
  guard.check();
}

async function referenceShot(page: Page, guard: Guard, frame: Frame, clipped = false): Promise<Buffer> {
  await page.goto(`${REFERENCE}/${frame}.html`);
  await page.addStyleTag({ content: TEST_CSS });
  await settle(page, guard);
  if (!clipped) {
    const shot = await page.screenshot(SHOT);
    expect(size(shot), `the ${frame} reference render's size`).toBe(`${WIDTH} × ${HEIGHT}`);
    return shot;
  }
  await page.locator('[data-pencil-name="Peek Drawer"]').evaluateAll((drawers) => {
    for (const drawer of drawers) (drawer as HTMLElement).style.boxShadow = "none";
  });
  const card = page.locator('[data-pencil-name="Card #2406"]');
  await expect(card).toHaveCount(1);
  await card.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const mask = document.createElement("div");
    Object.assign(mask.style, {
      position: "fixed",
      left: `${box.left - 2}px`,
      top: `${box.top - 2}px`,
      width: `${box.width + 4}px`,
      height: `${box.height + 4}px`,
      background: "#FF00FF",
      zIndex: "2147483647",
    });
    document.body.append(mask);
  });
  return page.screenshot({ ...SHOT, clip: { x: 0, y: 0, width: DRAWER, height: HEIGHT } });
}

async function appShot(page: Page, guard: Guard, frame: Frame): Promise<Buffer> {
  await page.goto(`${appUrl()}/`);
  await page.addStyleTag({ content: TEST_CSS });
  const card = page.getByRole("article", { name: fixture.peek, exact: true });
  await expect(card).toBeVisible();
  await expect(page.getByRole("region", { name: "Slots" })).toContainText("16/16");
  for (const [column, qualifier] of QUALIFIERS) await expect(page.getByRole("region", { name: column, exact: true })).toContainText(qualifier);
  await expect(page.getByRole("region", { name: "Need you", exact: true }).getByRole("article")).toHaveCount(3);
  if (frame === "peek") {
    await card.click();
    await page.mouse.move(0, 0);
    const peek = page.getByRole("complementary", { name: `Peek at ${fixture.peek}` });
    const rows = peek.locator(".xterm-rows > div");
    await expect(peek).toContainText("+86 −12 · 4 files");
    await expect(peek.locator(".xterm-rows")).toContainText(lastTerminalLine);
    await expect.poll(() => rows.first().evaluate((row) => row.getBoundingClientRect().height), { message: "an xterm row's height" }).toBe(18);
  }
  await settle(page, guard);
  return page.screenshot(SHOT);
}

async function writeRenders(page: Page, frame: Frame, app: Buffer, reference: Buffer) {
  const { count, png } = await diff(page, app, reference);
  mkdirSync(renders, { recursive: true });
  writeFileSync(path.join(renders, `${frame}-app.png`), app);
  writeFileSync(path.join(renders, `${frame}-reference.png`), reference);
  writeFileSync(path.join(renders, `${frame}-diff.png`), png);
  writeFileSync(path.join(renders, `${frame}-diff.txt`), `${count}\n`);
}

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(fixture.now);
});

test("a request or socket the fixture does not answer fails the test with its URL", async ({ page }) => {
  const guard = await own(page);
  await page.goto(`${appUrl()}/`);
  await expect(page.getByRole("article", { name: fixture.peek, exact: true })).toBeVisible();
  const api = `${appUrl()}/api/not-in-the-fixture`;
  const elsewhere = "https://elsewhere.invalid/script.js";
  const socket = `${appUrl().replace(/^http/, "ws")}/api/not-a-socket`;
  await page.evaluate(
    async ({ api, elsewhere, socket }) => {
      await fetch(api).catch(() => undefined);
      await fetch(elsewhere).catch(() => undefined);
      await new Promise((done) => {
        const ws = new WebSocket(socket);
        ws.onclose = done;
      });
    },
    { api, elsewhere, socket },
  );
  await page.goto(`${REFERENCE}/pipeline.html`);
  const font = `${REFERENCE}/fonts/not-bundled.woff2`;
  await page.evaluate((font) => fetch(font).catch(() => undefined), font);
  for (const url of [api, elsewhere, socket, font]) expect(() => guard.check()).toThrow(`unanswered request: ${url}`);
});

test("a test whose page makes a request the fixture does not answer fails when it ends", async ({ page, guard }) => {
  test.fail();
  expect(guard.check).not.toThrow();
  await page.goto(`${appUrl()}/`);
  await expect(page.getByRole("article", { name: fixture.peek, exact: true })).toBeVisible();
  await page.evaluate((api) => fetch(api).catch(() => undefined), `${appUrl()}/api/not-in-the-fixture`);
});

test("the fixture's terminal bytes draw the reference's live tail, line for line and colour for colour", () => {
  const html = readFileSync(path.join(references, "peek-v7.html"), "utf8");
  const tail = [...html.matchAll(/data-pencil-name="Tail Line"\s+style='[^']*?color: (#[0-9A-Fa-f]{6});[^']*'\s*>\s*([^<]*?)\s*</g)].map(([, color, text]) => ({ color: color.toLowerCase(), text }));
  const css = readFileSync(path.resolve(import.meta.dirname, "../src/flow/flow.css"), "utf8");
  const plain = /--flow-term-text: (#[0-9A-Fa-f]{6});/.exec(css)?.[1].toLowerCase();
  const esc = String.fromCharCode(27);
  const lines = fixture.terminal.bytes
    .replace(`${esc}[?25l`, "")
    .split("\r\n")
    .map((line) => {
      if (!line.startsWith(`${esc}[38;2;`)) return { color: plain, text: line };
      const [sgr, text] = line.slice(`${esc}[38;2;`.length).split("m", 2);
      expect(line.endsWith(`${esc}[0m`), `the colour on ${JSON.stringify(text)} ends at its line`).toBe(true);
      const hex = sgr.split(";").map((n) => Number(n).toString(16).padStart(2, "0"));
      return { color: `#${hex.join("")}`, text: line.slice(`${esc}[38;2;${sgr}m`.length, -`${esc}[0m`.length) };
    });
  expect(tail, "the reference's Tail Line rows").toHaveLength(4);
  expect(lines, "the fixture's terminal lines, with the colour each draws in").toEqual(tail);
});

test("the factory read answers each project's status from the one copy the events socket sends", async ({ page }) => {
  const board = structuredClone(fixture);
  board.factory[0].typical_minutes = 999;
  const guard = await own(page, board);
  await page.goto(`${appUrl()}/`);
  await expect(page.getByRole("article", { name: board.peek, exact: true })).toBeVisible();
  const overview = (await page.evaluate(async (url) => (await fetch(url)).json(), `${appUrl()}/api/factory`)) as {
    settings: unknown;
    projects: { id: string; factory: unknown; status: FactoryStatus }[];
  };
  expect(overview.settings, "the factory settings in the read").toEqual(board.snapshot.settings.factory);
  expect(
    overview.projects.map((project) => project.status),
    "each project's status in the read",
  ).toEqual(board.snapshot.settings.projects.map((project) => board.factory.find((status) => status.project === project.id)));
  expect(overview.projects[0].status.typical_minutes, "a status changed only in the fixture's factory list").toBe(999);
  expect(
    overview.projects.map((project) => project.factory),
    "each project's factory settings in the read",
  ).toEqual(board.snapshot.settings.projects.map((project) => board.snapshot.settings.project_factory[project.id]));
  guard.check();
});

async function square(page: Page, color?: string): Promise<Buffer> {
  const block = color ? `<div style="position:absolute;left:20px;top:20px;width:20px;height:20px;background:${color}"></div>` : "";
  await page.setContent(`<body style="margin:0;background:#FFFFFF">${block}</body>`);
  return page.screenshot({ ...SHOT, clip: { x: 0, y: 0, width: 64, height: 64 } });
}

async function pixel(page: Page, png: Buffer, x: number, y: number): Promise<number[]> {
  return page.evaluate(
    async ({ base64, x, y }) => {
      const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
      const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
      const canvas = document.createElement("canvas");
      canvas.width = bitmap.width;
      canvas.height = bitmap.height;
      const context = canvas.getContext("2d");
      if (!context) throw new Error("no 2d canvas");
      context.drawImage(bitmap, 0, 0);
      return [...context.getImageData(x, y, 1, 1).data.slice(0, 3)];
    },
    { base64: png.toString("base64"), x, y },
  );
}

test("the comparator counts a known block of changed pixels, red in its diff, and nothing under the threshold", async ({ page }) => {
  const plain = await square(page);
  expect((await diff(page, plain, plain)).count, "pixels that differ between a render and itself").toBe(0);
  const marked = await diff(page, await square(page, "#FF0000"), plain);
  expect(marked.count, "pixels in a 20 × 20 red block").toBe(400);
  expect(await pixel(page, marked.png, 30, 30), "a changed pixel in the diff").toEqual([255, 0, 0]);
  const [r, g, b] = await pixel(page, marked.png, 5, 5);
  expect(r === g && g === b && r > 200, `an unchanged pixel in the diff is light gray, got ${[r, g, b].join(", ")}`).toBe(true);
  expect((await diff(page, await square(page, "#FAFAFA"), plain)).count, "pixels whose change is under the threshold").toBe(0);
});

async function edge(page: Page, smoothed: boolean): Promise<Buffer> {
  const line = smoothed ? `<div style="position:absolute;left:32px;top:0;width:1px;height:64px;background:#808080"></div>` : "";
  await page.setContent(`<body style="margin:0;background:#FFFFFF">${line}<div style="position:absolute;left:33px;top:0;width:31px;height:64px;background:#000000"></div></body>`);
  return page.screenshot({ ...SHOT, clip: { x: 0, y: 0, width: 64, height: 64 } });
}

test("the comparator marks a one-pixel anti-aliased edge yellow in its diff and leaves it out of the count", async ({ page }) => {
  const smoothed = await diff(page, await edge(page, true), await edge(page, false));
  expect(smoothed.count, "pixels counted on an edge whose only change is a gray anti-aliasing column").toBe(0);
  expect(await pixel(page, smoothed.png, 32, 32), "the anti-aliased pixel in the diff").toEqual([255, 255, 0]);
});

test("the comparator counts a one-pixel line red, since its pixels have only brighter neighbours", async ({ page }) => {
  await page.setContent(`<body style="margin:0;background:#FFFFFF"><div style="position:absolute;left:32px;top:0;width:1px;height:64px;background:#000000"></div></body>`);
  const line = await page.screenshot({ ...SHOT, clip: { x: 0, y: 0, width: 64, height: 64 } });
  const drawn = await diff(page, line, await square(page));
  expect(drawn.count, "pixels in a 1 × 64 black line on white").toBe(64);
  expect(await pixel(page, drawn.png, 32, 32), "a line pixel in the diff").toEqual([255, 0, 0]);
});

test("the two reference frames draw the same board left of the drawer", async ({ page, guard }) => {
  const pipeline = await referenceShot(page, guard, "pipeline", true);
  const peek = await referenceShot(page, guard, "peek", true);
  const { count } = await diff(page, peek, pipeline);
  expect(count, `pixels that differ at threshold ${THRESHOLD}`).toBeLessThanOrEqual(MAX_DIFF_PIXELS);
});

function snapshotOf(frame: Frame, reference: Buffer): string {
  const info = test.info();
  expect(info.config.updateSnapshots, "the update-snapshots mode, which may not overwrite a reference").toBe("none");
  const name = `${frame}.png`;
  const file = info.snapshotPath(name, { kind: "screenshot" });
  expect(path.dirname(file), "the snapshot directory").toBe(renders);
  mkdirSync(renders, { recursive: true });
  writeFileSync(file, reference);
  return name;
}

const MATCH = { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS };

for (const frame of ["pipeline", "peek"] as const) {
  test(`${frame} frame: the app and its reference render from one fixture`, async ({ page, guard }) => {
    const reference = await referenceShot(page, guard, frame);
    const referenceText = await textLines(page);
    const name = snapshotOf(frame, reference);
    const app = await appShot(page, guard, frame);
    await test.step("write renders", () => writeRenders(page, frame, app, reference));
    await expect.soft(page, `the app's ${frame} frame against its reference`).toHaveScreenshot(name, MATCH);
    expect(await textLines(page), `the ${frame} frame's text, line by line`).toEqual(referenceText);
  });
}

test("the text check reads an empty field as its placeholder, at its place", async ({ page }) => {
  await page.setContent(`<body><div>before</div><input placeholder="Search the board…"><textarea placeholder="  a   note "></textarea><input placeholder="typed" value="kept"><div>after</div></body>`);
  expect(await textLines(page)).toEqual(["before", "Search the board…", "a note", "after"]);
});

test("the text check reads a select as its chosen option, at its place", async ({ page }) => {
  await page.setContent(`<body><div>before</div><select><option value="">All projects</option><option value="p1">demo</option></select><select><option>one</option><option selected>  two   words </option></select><div>after</div></body>`);
  expect(await textLines(page)).toEqual(["before", "All projects", "two words", "after"]);
});

const CONTROLS: [string, (page: Page) => Promise<void>][] = [
  [
    "--flow-border set to --flow-accent's value",
    (page) =>
      page.evaluate(() => {
        const root = document.documentElement;
        root.style.setProperty("--flow-border", getComputedStyle(root).getPropertyValue("--flow-accent"));
      }),
  ],
  [
    "the #2403 card's padding raised from 12 px to 16 px",
    async (page) => {
      const card = page.getByRole("article").filter({ has: page.getByText("#2403", { exact: true }) });
      await expect(card).toHaveCount(1);
      await expect(card).toHaveCSS("padding", "12px");
      await card.evaluate((element) => {
        (element as HTMLElement).style.padding = "16px";
      });
    },
  ],
  [
    "the Gate header count changed from 3 to 4",
    async (page) => {
      const count = page.getByRole("region", { name: "Gate", exact: true }).getByText("3", { exact: true });
      await expect(count).toHaveCount(1);
      await count.evaluate((element) => {
        element.textContent = "4";
      });
    },
  ],
  [
    "the first Done session dot in Ready for merge changed from flow-ok to flow-warn",
    async (page) => {
      const dot = page.getByRole("region", { name: "Ready for merge", exact: true }).getByRole("listitem").filter({ hasText: "Done" }).first().locator("[data-dot]");
      await expect(dot).toHaveClass(/(^|\s)bg-\(--flow-ok\)(\s|$)/);
      await dot.evaluate((element) => {
        (element as HTMLElement).style.backgroundColor = "var(--flow-warn)";
      });
    },
  ],
];

for (const [change, apply] of CONTROLS) {
  test(`negative control: the comparison fails with ${change}`, async ({ page, guard }) => {
    const reference = await referenceShot(page, guard, "pipeline");
    const name = snapshotOf("pipeline", reference);
    await appShot(page, guard, "pipeline");
    await apply(page);
    await settle(page, guard);
    const { count } = await diff(page, await page.screenshot(SHOT), reference);
    test.info().annotations.push({ type: "diff pixels", description: `${change}: ${count}` });
    console.log(`negative control, ${change}: ${count} diff pixels`);
    await expect(page, `the app with ${change}`).not.toHaveScreenshot(name, MATCH);
  });
}

test.describe("on a narrow desktop", () => {
  test.use({ viewport: { width: 800, height: 900 } });

  test("the Slots strip wraps to hold the selects, with no horizontal scroll and nothing over the machines", async ({ page, guard }) => {
    await page.goto(`${appUrl()}/`);
    const slots = page.getByRole("region", { name: "Slots" });
    await expect(slots).toContainText("16/16");
    await expect(page.getByRole("region", { name: "Need you", exact: true }).getByRole("article")).toHaveCount(3);
    const filter = page.getByRole("region", { name: "Filter" });
    const machines = slots.getByRole("list", { name: "Machines" });
    await expect(filter).toBeVisible();
    await expect(machines).toBeVisible();
    await settle(page, guard);
    const scroll = await page.evaluate(() => document.documentElement.scrollWidth);
    expect(scroll, "the page's scroll width").toBe(800);
    const strip = await box(slots);
    const area = await box(filter);
    const list = await box(machines);
    expect(area.x, "the Filter's left edge").toBeGreaterThanOrEqual(strip.x);
    expect(area.y, "the Filter's top edge").toBeGreaterThanOrEqual(strip.y);
    expect(area.x + area.width, "the Filter's right edge").toBeLessThanOrEqual(strip.x + strip.width);
    expect(area.y + area.height, "the Filter's bottom edge").toBeLessThanOrEqual(strip.y + strip.height);
    const apart = area.x >= list.x + list.width || list.x >= area.x + area.width || area.y >= list.y + list.height || list.y >= area.y + area.height;
    expect(apart, `the Filter at ${JSON.stringify(area)} and Machines at ${JSON.stringify(list)} do not overlap`).toBe(true);
  });
});

const dismissOf = (scope: ReturnType<Page["locator"]>) => scope.getByRole("button", { name: "Dismiss", exact: true });

async function expectShown(button: ReturnType<Page["locator"]>, shown: boolean, when: string) {
  await expect(button, `Dismiss ${when}`).toHaveCSS("opacity", shown ? "1" : "0");
  expect(await button.innerText(), `Dismiss's text ${when}`).toBe(shown ? "Dismiss" : "");
}

test.describe("a Need you card's Dismiss", () => {
  test("shows under the pointer, by keyboard and while its dialog is open, and keeps its place", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    await settle(page, guard);
    const cards = page.getByRole("region", { name: "Need you", exact: true }).getByRole("article");
    const [first, other] = [dismissOf(cards.nth(0)), dismissOf(cards.nth(1))];
    const at = await box(first);
    await expectShown(first, false, "at rest");
    await expectShown(other, false, "at rest");
    await cards.nth(0).hover();
    await expectShown(first, true, "under the pointer");
    await expectShown(other, false, "with the pointer on another card");
    expect(await box(first), "Dismiss's place once shown").toEqual(at);
    await page.mouse.move(0, 0);
    await expectShown(first, false, "once the pointer leaves");
    await first.focus();
    await expectShown(first, true, "with focus");
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: "Dismiss this permanently?" });
    await expect(dialog).toBeVisible();
    await expect(page.locator("[data-dismissal][data-state=open]"), "Dismiss while its dialog is open").toHaveCSS("opacity", "1");
    await page.keyboard.press("Escape");
    await expect(dialog).toBeHidden();
    await expect(first).toBeFocused();
    await expectShown(first, true, "after its dialog closes");
  });

  test("always shows in the peek", async ({ page }) => {
    const board = structuredClone(fixture);
    board.terminal.id = "591cb254-a6c4-5a16-9283-919fa6be00aa";
    board.api["POST /api/sessions/b6fe5698-3c12-54b3-913f-1c42f735bc15/trail"] = board.api["POST /api/sessions/5015d61e-f2c1-589e-b280-f024744750e6/trail"];
    const guard = await own(page, board);
    await phoneBoard(page, guard);
    await page.getByRole("region", { name: "Need you", exact: true }).getByRole("article").filter({ hasText: "#2384" }).locator("h3").click();
    await page.mouse.move(0, 0);
    await expectShown(dismissOf(page.getByRole("complementary", { name: /^Peek at/ })), true, "in the peek");
    guard.check();
  });
});

test.describe("a Need you card's Dismiss on a wide touch screen", () => {
  test.use({ hasTouch: true, isMobile: true });

  test("always shows", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const buttons = dismissOf(page.getByRole("region", { name: "Need you", exact: true }));
    await expect(buttons).toHaveCount(3);
    for (const button of await buttons.all()) await expectShown(button, true, "with a coarse pointer");
  });
});

const PHONE_ORDER = ["Need you", "Ready for merge", "Up next", "Building", "Gate"];

const STAGES: [string, string, string][] = [
  ["Need you, 3", "NEED YOU", "accent"],
  ["Merge, 3", "MERGE", "ok"],
  ["Up next, 12", "UP NEXT", "text"],
  ["Building, 16", "BUILDING", "text"],
  ["Gate, 3", "GATE", "text"],
];

interface Waiting {
  title: string;
  blocked_by?: unknown[];
}

const blockedTitles = (fixture.factory as unknown as { ready?: Waiting[] }[]).flatMap((status) => (status.ready ?? []).filter((entry) => (entry.blocked_by?.length ?? 0) > 0).map((entry) => entry.title));

async function tone(page: Page, name: string): Promise<string> {
  return page.getByRole("region", { name: "Slots" }).evaluate((at, token) => {
    const probe = document.createElement("span");
    probe.style.color = `var(--flow-${token})`;
    at.appendChild(probe);
    const color = getComputedStyle(probe).color;
    probe.remove();
    return color;
  }, name);
}

const colorOf = (locator: ReturnType<Page["locator"]>) => locator.evaluate((el) => getComputedStyle(el).color);

async function box(locator: ReturnType<Page["locator"]>) {
  const found = await locator.boundingBox();
  if (!found) throw new Error("no bounding box");
  return found;
}

async function phoneBoard(page: Page, guard: Guard) {
  await page.goto(`${appUrl()}/`);
  await expect(page.getByRole("region", { name: "Slots" })).toContainText("16/16");
  await expect(page.getByRole("region", { name: "Need you", exact: true }).getByRole("article")).toHaveCount(3);
  guard.check();
}

test.describe("on a phone", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("the top bar shows Foundry and two 38px square buttons, and hides Flow, Machines and Settings", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const bar = page.getByRole("navigation", { name: "Foundry" });
    await expect(bar.getByRole("link", { name: "Foundry" })).toBeVisible();
    for (const name of ["Flow", "Machines", "Director", "Settings"]) await expect(bar.getByRole("link", { name, exact: true })).toBeHidden();
    for (const name of ["Jump to", "New task"]) {
      const button = page.getByRole("button", { name, exact: true });
      await expect(button).toBeVisible();
      const { width, height } = await box(button);
      expect([Math.round(width), Math.round(height)], `${name}'s size`).toEqual([38, 38]);
    }
    const task = page.getByRole("button", { name: "New task", exact: true });
    await expect(task).toHaveText("", { useInnerText: true });
    await expect(task.getByText("New task", { exact: true })).toBeHidden();
    await expect(task.locator("svg")).toBeVisible();
  });

  test("Slots shows the taken over max and one bar per slot, taken in the accent, with no machines or qualifier", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const slots = page.getByRole("region", { name: "Slots" });
    const value = slots.getByText("16/16", { exact: true });
    await expect(slots.getByText("SLOTS", { exact: true })).toBeVisible();
    await expect(value).toBeVisible();
    expect(await colorOf(value)).toBe(await tone(page, "warn"));
    expect((await box(value)).x).toBeGreaterThan((await box(slots.getByText("SLOTS", { exact: true }))).x);
    const bars = slots.locator("[data-slot-meter] > *");
    await expect(bars).toHaveCount(16);
    const accent = await tone(page, "accent");
    for (const color of await bars.evaluateAll((all) => all.map((bar) => getComputedStyle(bar).backgroundColor))) expect(color).toBe(accent);
    expect((await box(bars.first())).x).toBeGreaterThan((await box(value)).x);
    await expect(slots.getByRole("list", { name: "Machines" })).toBeHidden();
    await expect(slots.getByText(/wait on other issues/)).toBeHidden();
  });

  test("the Stages strip sits under Slots with five toned counts above their labels, and a press scrolls to its column", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const slots = await box(page.getByRole("region", { name: "Slots" }));
    const nav = page.getByRole("navigation", { name: "Stages" });
    const strip = await box(nav);
    expect(Math.abs(strip.y - (slots.y + slots.height))).toBeLessThanOrEqual(1);
    const buttons = nav.getByRole("button");
    await expect(buttons).toHaveCount(5);
    for (const [i, [name, label, token]] of STAGES.entries()) {
      const button = buttons.nth(i);
      await expect(button).toHaveAccessibleName(name);
      await expect(button).toBeEnabled();
      const count = button.locator(":scope > *").nth(0);
      const text = button.locator(":scope > *").nth(1);
      await expect(count).toHaveText(name.split(", ")[1]);
      await expect(text).toHaveText(label);
      expect((await box(count)).y).toBeLessThan((await box(text)).y);
      expect(await colorOf(count), `${name}'s count`).toBe(await tone(page, token));
    }
    const lefts = await Promise.all([0, 1, 2, 3, 4].map(async (i) => (await box(buttons.nth(i))).x));
    expect(lefts).toEqual([...lefts].sort((a, b) => a - b));
    await expect(page.getByRole("region", { name: "Gate", exact: true })).not.toBeInViewport();
    await buttons.nth(4).click();
    await expect(page.getByRole("region", { name: "Gate", exact: true })).toBeInViewport();
  });

  test("puts the columns side by side as Need you, Ready for merge, Up next, Building, Gate, and opens on Ready for merge with an edge of each neighbour", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const lefts: number[] = [];
    const tops: number[] = [];
    for (const name of PHONE_ORDER) {
      const region = page.getByRole("region", { name, exact: true });
      await expect(region).toBeVisible();
      const { x, y } = await box(region);
      lefts.push(x);
      tops.push(y);
    }
    expect(lefts).toEqual([...lefts].sort((a, b) => a - b));
    expect(new Set(lefts).size).toBe(5);
    expect(new Set(tops).size).toBe(1);
    await expect(page.getByRole("navigation", { name: "Stages" }).locator("[aria-current=true]")).toHaveAccessibleName(/^Merge, /);
    const merge = await box(page.getByRole("region", { name: "Ready for merge", exact: true }));
    const need = await box(page.getByRole("region", { name: "Need you", exact: true }));
    const next = await box(page.getByRole("region", { name: "Up next", exact: true }));
    expect(merge.x).toBeGreaterThan(0);
    expect(merge.x + merge.width).toBeLessThan(390);
    expect(need.x + need.width).toBeGreaterThan(6);
    expect(next.x).toBeLessThan(384);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  });

  test.describe("with a finger", () => {
    test.use({ hasTouch: true });

    test("a flick goes one column across and keeps each column's own vertical place", async ({ page, guard }) => {
      await phoneBoard(page, guard);
      const cdp = await page.context().newCDPSession(page);
      const drag = async (from: [number, number], to: [number, number]) => {
        await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x: from[0], y: from[1] }] });
        for (let i = 1; i <= 10; i++) {
          await cdp.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: from[0] + ((to[0] - from[0]) * i) / 10, y: from[1] + ((to[1] - from[1]) * i) / 10 }] });
          await page.waitForTimeout(12);
        }
        await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
      };
      const current = page.getByRole("navigation", { name: "Stages" }).locator("[aria-current=true]");
      const left = async (name: string) => (await box(page.getByRole("region", { name, exact: true }))).x;
      const top = (id: string) => page.locator(`[data-column=${id}]`).evaluate((el) => el.scrollTop);
      await drag([80, 500], [330, 505]);
      await expect(current).toHaveAccessibleName(/^Need you, /);
      await expect.poll(() => left("Need you")).toBe(22);
      await drag([200, 700], [200, 500]);
      await expect.poll(() => top("need")).toBeGreaterThan(50);
      await expect.poll(async () => (await top("need")) === (await page.waitForTimeout(150).then(() => top("need")))).toBe(true);
      const kept = await top("need");
      expect(await left("Need you")).toBe(22);
      await drag([330, 500], [80, 495]);
      await expect(current).toHaveAccessibleName(/^Merge, /);
      await expect.poll(() => left("Ready for merge")).toBe(22);
      expect(await top("merge")).toBe(0);
      await drag([80, 500], [330, 505]);
      await expect.poll(() => left("Need you")).toBe(22);
      expect(await top("need")).toBe(kept);
    });
  });

  test("Up next lists five unblocked cards and a More row of the rest that are ready", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const next = page.getByRole("region", { name: "Up next", exact: true });
    const cards = next.getByRole("article");
    await expect(cards).toHaveCount(5);
    for (const name of await cards.evaluateAll((all) => all.map((card) => card.getAttribute("aria-label") ?? ""))) expect(blockedTitles).not.toContain(name);
    await expect(next.getByRole("button", { name: "7 more ready", exact: true })).toBeVisible();
  });

  test("a dashed blocked row ends Up next, and opens the Blocked view grouped by blocker", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const row = page.getByRole("button", { name: `${blockedTitles.length} blocked, waiting on other issues`, exact: true });
    await expect(row).toBeVisible();
    await expect(row).toContainText(`${blockedTitles.length} blocked`);
    await expect(row).toContainText("waiting on other issues");
    expect(await row.evaluate((el) => getComputedStyle(el).outlineStyle)).toBe("dashed");
    const next = await box(page.getByRole("region", { name: "Up next", exact: true }));
    expect((await box(row)).y).toBeGreaterThanOrEqual(next.y + next.height);
    expect(Math.abs((await box(row)).x - next.x)).toBeLessThanOrEqual(1);
    await row.click();
    await expect(page.getByRole("region", { name: "Slots" })).toBeHidden();
    await expect(page.getByRole("navigation", { name: "Stages" })).toBeHidden();
    for (const name of PHONE_ORDER) await expect(page.getByRole("region", { name, exact: true })).toBeHidden();
    await expect(page.getByRole("navigation", { name: "Foundry" }).getByRole("link", { name: "Foundry" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Back", exact: true })).toBeVisible();
    const heading = page.getByRole("heading", { name: "Blocked", exact: true });
    await expect(heading).toBeVisible();
    await expect(heading.locator("..")).toContainText(String(blockedTitles.length));
    const group = page.getByRole("group", { name: "After #2413", exact: true });
    await expect(page.getByRole("group")).toHaveCount(1);
    await expect(group.getByText("AFTER", { exact: true })).toBeVisible();
    await expect(group.getByText("#2413", { exact: true })).toBeVisible();
    const rows = group.getByRole("button");
    await expect(rows).toHaveCount(blockedTitles.length);
    await expect(rows.first()).toContainText(blockedTitles[0]);
    await expect(rows.first()).toContainText("TS");
    await page.getByRole("button", { name: "Back", exact: true }).click();
    await expect(page.getByRole("region", { name: "Slots" })).toBeVisible();
    await expect(page.getByRole("navigation", { name: "Stages" })).toBeVisible();
    await expect(page.getByRole("region", { name: "Need you", exact: true })).toBeVisible();
  });

  test("Need you's action buttons are 40px tall, and the primary one fills the rest of its row", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const rows = page.getByRole("region", { name: "Need you", exact: true }).locator("[data-actions]");
    const count = await rows.count();
    expect(count).toBeGreaterThan(0);
    let primaries = 0;
    for (let i = 0; i < count; i++) {
      const row = rows.nth(i);
      const actions = row.locator(":scope > *");
      for (let j = 0; j < (await actions.count()); j++) expect(Math.round((await box(actions.nth(j))).height)).toBe(40);
      const primary = row.locator(":scope > [data-primary]");
      if ((await primary.count()) === 0) continue;
      primaries++;
      const whole = await box(row);
      const last = await box(actions.last());
      expect(Math.abs(last.x + last.width - (whole.x + whole.width))).toBeLessThanOrEqual(1);
      expect((await box(primary)).width).toBeGreaterThan(whole.width / 3);
    }
    expect(primaries).toBeGreaterThan(0);
  });

  test("a Need you card's Dismiss always shows, 40px tall", async ({ page, guard }) => {
    await phoneBoard(page, guard);
    const buttons = dismissOf(page.getByRole("region", { name: "Need you", exact: true }));
    await expect(buttons).toHaveCount(3);
    for (const button of await buttons.all()) {
      await expectShown(button, true, "on a phone");
      expect(Math.round((await box(button)).height)).toBe(40);
    }
  });

  test("with nothing that needs you, Need you is gone and its stage is disabled", async ({ page }) => {
    const board = structuredClone(fixture);
    const statuses = board.factory as unknown as { held_up?: { workspaces: string[] }[] }[];
    const snapshot = board.snapshot as unknown as { records: { body: { id?: string; workspace?: string } }[] };
    const held = new Set(statuses.flatMap((status) => (status.held_up ?? []).flatMap((run) => run.workspaces)));
    expect(held.size).toBeGreaterThan(0);
    board.api["GET /api/attention"] = { items: [] };
    for (const status of statuses) status.held_up = [];
    snapshot.records = snapshot.records.filter(({ body }) => !held.has(body.id ?? "") && !held.has(body.workspace ?? ""));
    const guard = await own(page, board);
    await page.goto(`${appUrl()}/`);
    await expect(page.getByRole("region", { name: "Slots" })).toContainText("16/16");
    await expect(page.getByRole("region", { name: "Ready for merge", exact: true })).toBeVisible();
    await expect(page.getByRole("region", { name: "Need you", exact: true })).toBeHidden();
    await expect(page.getByRole("button", { name: "Need you, 0", exact: true })).toBeDisabled();
    guard.check();
  });
});

for (const [where, width] of [
  ["a 360px phone", 360],
  ["a 768px tablet", 768],
] as const) {
  test(`on ${where}'s terminal page the four links fit beside Jump to and New task with a two-digit needs-you count and the offline and release marks all on`, async ({ page }) => {
    await page.setViewportSize({ width, height: 780 });
    const board = structuredClone(fixture);
    const snapshot = board.snapshot as unknown as { online: string[]; status: Record<string, string>; records: { kind: string; owner: string; version: number; deleted: boolean; body: { id?: string; workspace?: string; update_ready?: string } }[] };
    const [offline, updating] = snapshot.online;
    snapshot.online = snapshot.online.filter((id) => id !== offline);
    snapshot.status[offline] = "offline";
    const body = { load_per_core: 0.1, free_memory: 8e9, free_disk: 1e11, sessions: 0, update_refused: null, version: "v0.1.0", update_ready: "v0.2.0" };
    snapshot.records.push({ kind: "machine_sample", owner: updating, version: 1, deleted: false, body });
    const terminal = snapshot.records.find((record) => record.kind === "terminal" && record.body.id === board.terminal.id);
    board.api[`POST /api/workspaces/${terminal?.body.workspace}/pr`] = { branch: "main", pushed: true, unpushed: 0, pr: null, unreachable: false };
    const [{ held_up: stopped }] = board.factory as unknown as { held_up: { run: string; workspaces: string[]; sessions: string[] }[] }[];
    for (let issue = 9001; issue <= 9009; issue++) stopped.push({ ...stopped[0], run: `example__tally-sheets__${issue}__1`, workspaces: [], sessions: [] });
    const guard = await own(page, board);
    await page.goto(`${appUrl()}/terminals/${board.terminal.id}`);
    const bar = page.getByRole("navigation", { name: "Foundry" });
    const row = ["Flow, 12 need you", "Machines , 1 offline", "Director", "Settings, release waiting"].map((name) => bar.getByRole("link", { name, exact: true }));
    for (const link of row) await expect(link).toBeVisible();
    await settle(page, guard);
    const links = await Promise.all(row.map(box));
    const marks = await Promise.all([row[0], row[1], row[3]].map((link) => box(link.locator(":scope > [aria-hidden]"))));
    const [flow, machines, director, settings] = links;
    const jump = await box(page.getByRole("banner").getByRole("button", { name: "Jump to", exact: true }));
    const task = await box(page.getByRole("banner").getByRole("button", { name: "New task", exact: true }));
    const drawn = [flow, marks[0], machines, marks[1], director, settings, marks[2], jump, task];
    const right = ({ x, width }: { x: number; width: number }) => x + width;
    for (const [left, next, what] of [
      [flow, machines, "Flow and Machines"],
      [marks[0], machines, "the needs-you count and Machines"],
      [machines, director, "Machines and Director"],
      [marks[1], director, "the offline dot and Director"],
      [director, settings, "Director and Settings"],
      [settings, jump, "Settings and Jump to"],
      [marks[2], jump, "the release dot and Jump to"],
      [jump, task, "Jump to and New task"],
    ] as const)
      expect(right(left), `${what} do not overlap`).toBeLessThanOrEqual(next.x);
    for (const at of drawn) {
      expect(at.y, "the top edge").toBeGreaterThanOrEqual(0);
      expect(right(at), "the right edge").toBeLessThanOrEqual(width);
    }
    guard.check();
  });
}
