/// <reference lib="dom" />
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Page } from "@playwright/test";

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
const THRESHOLD = 0.1;
const MAX_DIFF_PIXELS = 8;

const FACES: [string, string, string][] = [
  ["Inter", "400", "Inter-Regular.woff2"],
  ["Inter", "500", "Inter-Medium.woff2"],
  ["Inter", "600", "Inter-SemiBold.woff2"],
  ["JetBrains Mono", "400", "JetBrainsMono-Regular.woff2"],
  ["JetBrains Mono", "600", "JetBrainsMono-SemiBold.woff2"],
];

const TEST_CSS = `
* { scrollbar-width: none !important; }
*::-webkit-scrollbar { display: none !important; }
.xterm .scrollbar { display: none !important; }
`;

const FONT_FACES = FACES.map(
  ([family, weight, file]) => `@font-face { font-family: "${family}"; font-style: normal; font-weight: ${weight}; font-display: block; src: url("/fonts/${file}") format("woff2"); }`,
).join("\n");

const SHOT = { animations: "disabled", caret: "hide" } as const;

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

function referenceHtml(frame: Frame): string {
  const html = readFileSync(path.join(references, `${frame}-v1.html`), "utf8");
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

function size(png: Buffer): string {
  return `${png.readUInt32BE(16)} × ${png.readUInt32BE(20)}`;
}

async function settle(page: Page, guard: Guard) {
  guard.check();
  await page.evaluate(async (faces) => {
    await Promise.all(faces.map(([family, weight]) => document.fonts.load(`${weight} 16px "${family}"`)));
    await document.fonts.ready;
  }, FACES);
  const missing = await page.evaluate(
    (faces) =>
      faces
        .filter(([family, weight]) => {
          const loaded = [...document.fonts].some((face) => face.family.replace(/^"|"$/g, "") === family && face.weight === weight && face.status === "loaded");
          return !(loaded && document.fonts.check(`${weight} 16px "${family}"`));
        })
        .map(([family, weight]) => `${family} ${weight}`),
    FACES,
  );
  expect(missing, "fonts that are not loaded").toEqual([]);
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
  await page.goto(`${appUrl()}/flow`);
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

async function diff(page: Page, actual: Buffer, expected: Buffer): Promise<{ count: number; png: Buffer }> {
  const result = await page.evaluate(
    async ({ actual, expected, threshold }) => {
      const decode = async (base64: string) => {
        const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
        return createImageBitmap(new Blob([bytes], { type: "image/png" }));
      };
      const a = await decode(actual);
      const b = await decode(expected);
      const width = Math.max(a.width, b.width);
      const height = Math.max(a.height, b.height);
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext("2d", { willReadFrequently: true });
      if (!context) throw new Error("no 2d canvas");
      const pixels = (bitmap: ImageBitmap) => {
        context.clearRect(0, 0, width, height);
        context.drawImage(bitmap, 0, 0);
        return context.getImageData(0, 0, width, height).data;
      };
      const one = pixels(a);
      const two = pixels(b);
      const out = context.createImageData(width, height);
      const max = 35215 * threshold * threshold;
      const blend = (c: number, alpha: number) => 255 + (c - 255) * alpha;
      const y = (r: number, g: number, b: number) => r * 0.29889531 + g * 0.58662247 + b * 0.11448223;
      const i = (r: number, g: number, b: number) => r * 0.59597799 - g * 0.2741761 - b * 0.32180189;
      const q = (r: number, g: number, b: number) => r * 0.21147017 - g * 0.52261711 + b * 0.31114694;
      const rgb = (img: Uint8ClampedArray, k: number) => {
        const alpha = img[k + 3] / 255;
        return alpha < 1 ? [blend(img[k], alpha), blend(img[k + 1], alpha), blend(img[k + 2], alpha)] : [img[k], img[k + 1], img[k + 2]];
      };
      const same = (x: Uint8ClampedArray, k: number, z: Uint8ClampedArray, m: number) => x[k] === z[m] && x[k + 1] === z[m + 1] && x[k + 2] === z[m + 2] && x[k + 3] === z[m + 3];
      const brightness = (img: Uint8ClampedArray, k: number, m: number) => {
        if (same(img, k, img, m)) return 0;
        const [r1, g1, b1] = rgb(img, k);
        const [r2, g2, b2] = rgb(img, m);
        return y(r1, g1, b1) - y(r2, g2, b2);
      };
      const delta = (k: number) => {
        if (same(one, k, two, k)) return 0;
        const [r1, g1, b1] = rgb(one, k);
        const [r2, g2, b2] = rgb(two, k);
        const dy = y(r1, g1, b1) - y(r2, g2, b2);
        const di = i(r1, g1, b1) - i(r2, g2, b2);
        const dq = q(r1, g1, b1) - q(r2, g2, b2);
        return 0.5053 * dy * dy + 0.299 * di * di + 0.1957 * dq * dq;
      };
      const around = (col: number, row: number) => {
        const cells: [number, number][] = [];
        for (let x = Math.max(col - 1, 0); x <= Math.min(col + 1, width - 1); x++) {
          for (let r = Math.max(row - 1, 0); r <= Math.min(row + 1, height - 1); r++) if (x !== col || r !== row) cells.push([x, r]);
        }
        return cells;
      };
      const onEdge = (col: number, row: number) => (col === 0 || col === width - 1 || row === 0 || row === height - 1 ? 1 : 0);
      const siblings = (img: Uint8ClampedArray, col: number, row: number) => {
        const k = (row * width + col) * 4;
        let zeroes = onEdge(col, row);
        for (const [x, r] of around(col, row)) {
          if (same(img, k, img, (r * width + x) * 4)) zeroes++;
          if (zeroes > 2) return true;
        }
        return false;
      };
      const antialiased = (img: Uint8ClampedArray, other: Uint8ClampedArray, col: number, row: number) => {
        const k = (row * width + col) * 4;
        let zeroes = onEdge(col, row);
        let darkest = { by: 0, at: [0, 0] };
        let brightest = { by: 0, at: [0, 0] };
        for (const [x, r] of around(col, row)) {
          const by = brightness(img, k, (r * width + x) * 4);
          if (by === 0) {
            zeroes++;
            if (zeroes > 2) return false;
          } else if (by < darkest.by) darkest = { by, at: [x, r] };
          else if (by > brightest.by) brightest = { by, at: [x, r] };
        }
        if (darkest.by === 0 || brightest.by === 0) return false;
        return [darkest.at, brightest.at].some(([x, r]) => siblings(img, x, r) && siblings(other, x, r));
      };
      let count = 0;
      for (let row = 0; row < height; row++) {
        for (let col = 0; col < width; col++) {
          const k = (row * width + col) * 4;
          const inside = col < a.width && row < a.height && col < b.width && row < b.height;
          const differs = !inside || delta(k) > max;
          const smoothing = inside && differs && (antialiased(one, two, col, row) || antialiased(two, one, col, row));
          const gray = blend(y(one[k], one[k + 1], one[k + 2]), (0.1 * one[k + 3]) / 255);
          const [r, g, bl] = smoothing ? [255, 255, 0] : differs ? [255, 0, 0] : [gray, gray, gray];
          if (differs && !smoothing) count++;
          out.data[k] = r;
          out.data[k + 1] = g;
          out.data[k + 2] = bl;
          out.data[k + 3] = 255;
        }
      }
      context.putImageData(out, 0, 0);
      const png = canvas.toDataURL("image/png").replace(/^data:image\/png;base64,/, "");
      return { count, png };
    },
    { actual: actual.toString("base64"), expected: expected.toString("base64"), threshold: THRESHOLD },
  );
  return { count: result.count, png: Buffer.from(result.png, "base64") };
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
  await page.goto(`${appUrl()}/flow`);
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
  await page.goto(`${appUrl()}/flow`);
  await expect(page.getByRole("article", { name: fixture.peek, exact: true })).toBeVisible();
  await page.evaluate((api) => fetch(api).catch(() => undefined), `${appUrl()}/api/not-in-the-fixture`);
});

test("the fixture's terminal bytes draw the reference's live tail, line for line and colour for colour", () => {
  const html = readFileSync(path.join(references, "peek-v1.html"), "utf8");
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
  await page.goto(`${appUrl()}/flow`);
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

async function textLines(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const fields = [...document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")].filter((field) => field.value === "" && field.placeholder !== "");
    const marks = fields.map((field) => {
      const mark = document.createElement("div");
      mark.textContent = field.placeholder;
      field.before(mark);
      return mark;
    });
    const text = document.body.innerText;
    for (const mark of marks) mark.remove();
    return text
      .split("\n")
      .map((line) => line.replace(/\s+/g, " ").trim())
      .filter((line) => line !== "");
  });
}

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
  await page.setContent(`<body><div>before</div><input placeholder="Give Claude a new task…"><textarea placeholder="  a   note "></textarea><input placeholder="typed" value="kept"><div>after</div></body>`);
  expect(await textLines(page)).toEqual(["before", "Give Claude a new task…", "a note", "after"]);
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
