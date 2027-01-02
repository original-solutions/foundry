/// <reference lib="dom" />
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Locator, type Page, type WebSocketRoute } from "@playwright/test";

export const THRESHOLD = 0.1;

export const FACES: [string, string, string][] = [
  ["Inter", "400", "Inter-Regular.woff2"],
  ["Inter", "500", "Inter-Medium.woff2"],
  ["Inter", "600", "Inter-SemiBold.woff2"],
  ["Inter", "700", "Inter-Bold.woff2"],
  ["JetBrains Mono", "400", "JetBrainsMono-Regular.woff2"],
  ["JetBrains Mono", "600", "JetBrainsMono-SemiBold.woff2"],
];

export const TEST_CSS = `
* { scrollbar-width: none !important; }
*::-webkit-scrollbar { display: none !important; }
.xterm .scrollbar { display: none !important; }
`;

export const FONT_FACES = FACES.map(
  ([family, weight, file]) => `@font-face { font-family: "${family}"; font-style: normal; font-weight: ${weight}; font-display: block; src: url("/fonts/${file}") format("woff2"); }`,
).join("\n");

export const SHOT = { animations: "disabled", caret: "hide" } as const;

export function size(png: Buffer): string {
  return `${png.readUInt32BE(16)} × ${png.readUInt32BE(20)}`;
}

export async function missingFonts(page: Page): Promise<string[]> {
  await page.evaluate(async (faces) => {
    await Promise.all(faces.map(([family, weight]) => document.fonts.load(`${weight} 16px "${family}"`)));
    await document.fonts.ready;
  }, FACES);
  return page.evaluate(
    (faces) =>
      faces
        .filter(([family, weight]) => {
          const loaded = [...document.fonts].some((face) => face.family.replace(/^"|"$/g, "") === family && face.weight === weight && face.status === "loaded");
          return !(loaded && document.fonts.check(`${weight} 16px "${family}"`));
        })
        .map(([family, weight]) => `${family} ${weight}`),
    FACES,
  );
}

export async function diff(page: Page, actual: Buffer, expected: Buffer, threshold = THRESHOLD): Promise<{ count: number; png: Buffer }> {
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
    { actual: actual.toString("base64"), expected: expected.toString("base64"), threshold },
  );
  return { count: result.count, png: Buffer.from(result.png, "base64") };
}

export async function textLines(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const fields = [...document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")].filter((field) => field.value === "" && field.placeholder !== "");
    const marks = fields.map((field) => {
      const mark = document.createElement("div");
      mark.textContent = field.placeholder;
      field.before(mark);
      return mark;
    });
    const selects = [...document.querySelectorAll("select")].map((select) => {
      const mark = document.createElement("div");
      mark.textContent = select.selectedOptions[0]?.textContent ?? "";
      select.before(mark);
      const display = select.style.display;
      select.style.display = "none";
      return { select, mark, display };
    });
    const text = document.body.innerText;
    for (const mark of marks) mark.remove();
    for (const { select, mark, display } of selects) {
      select.style.display = display;
      mark.remove();
    }
    return text
      .split("\n")
      .map((line) => line.replace(/\s+/g, " ").trim())
      .filter((line) => line !== "");
  });
}

export const REFERENCE = "http://reference.test";

export type Api = Record<string, unknown>;

export type Snapshot = { settings: Record<string, unknown> } & Record<string, unknown>;

export interface Guard {
  check: () => void;
}

export function appUrl(): string {
  const url = process.env.FOUNDRY_E2E_URL;
  if (!url) throw new Error("FOUNDRY_E2E_URL is not set: the e2e global setup serves the app");
  return url;
}

function referenceHtml(file: string): string {
  const html = readFileSync(file, "utf8");
  const stripped = html.replace(/<link\s+rel="preconnect"[^>]*>\s*/g, "").replace(/<link\s+href="https:\/\/fonts\.googleapis\.com\/[^>]*>\s*/g, "");
  if (/fonts\.(googleapis|gstatic)\.com/.test(stripped)) throw new Error(`${path.basename(file)} still names Google Fonts after stripping its links`);
  return stripped.replace("</head>", `<style>${FONT_FACES}</style></head>`);
}

export class Answer {
  constructor(
    readonly status: number,
    readonly body: unknown,
  ) {}
}

export interface Served {
  pages: Record<string, string>;
  answer: (key: string) => Answer | undefined;
  events: unknown[];
  terminal?: { path: string; machine?: string; play: (ws: WebSocketRoute) => void };
}

export function fromApi(api: Api): Served["answer"] {
  return (key) => {
    if (!(key in api)) return undefined;
    const body = api[key];
    return body instanceof Answer ? body : new Answer(200, body);
  };
}

export function themedPages(references: string, boards: readonly string[]): Served["pages"] {
  return Object.fromEntries(boards.flatMap((board) => ["dark", "light"].map((theme) => [`/${board}-${theme}.html`, path.join(references, `${board}-${theme}.html`)])));
}

function referenceAnswer(pages: Served["pages"], pathname: string): { body: string | Buffer; contentType: string } | undefined {
  if (pathname in pages) return { body: referenceHtml(pages[pathname]), contentType: "text/html; charset=utf-8" };
  const face = FACES.find(([, , file]) => pathname === `/fonts/${file}`);
  if (face) return { body: readFileSync(path.resolve(import.meta.dirname, "../src/fonts", face[2])), contentType: "font/woff2" };
  return undefined;
}

export async function own(page: Page, { pages, answer, events, terminal }: Served): Promise<Guard> {
  const app = new URL(appUrl());
  const unanswered: string[] = [];
  await page.route(
    () => true,
    async (route) => {
      const request = route.request();
      const url = new URL(request.url());
      if (url.origin === app.origin && !url.pathname.startsWith("/api/")) return route.continue();
      const answered = url.origin === app.origin && url.search === "" ? answer(`${request.method()} ${url.pathname}`) : undefined;
      if (answered) return route.fulfill({ status: answered.status, json: answered.body });
      const reference = url.origin === REFERENCE ? referenceAnswer(pages, url.pathname) : undefined;
      if (reference) return route.fulfill({ status: 200, ...reference });
      unanswered.push(url.href);
      return route.abort("blockedbyclient");
    },
  );
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        for (const event of events) ws.send(JSON.stringify(event));
        return;
      }
      if (terminal && url.host === app.host && url.pathname === terminal.path && (terminal.machine === undefined || url.searchParams.get("machine") === terminal.machine)) return terminal.play(ws);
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

export async function settle(page: Page, guard: Guard) {
  guard.check();
  expect(await missingFonts(page), "fonts that are not loaded").toEqual([]);
  await page.mouse.move(0, 0);
  guard.check();
}

export function snapshotOf(renders: string, name: string, reference: Buffer): string {
  const info = test.info();
  expect(info.config.updateSnapshots, "the update-snapshots mode, which may not overwrite a reference").toBe("none");
  const file = info.snapshotPath(name, { kind: "screenshot" });
  expect(path.dirname(file), "the snapshot directory").toBe(renders);
  mkdirSync(renders, { recursive: true });
  writeFileSync(file, reference);
  return name;
}

export async function writeRenders(page: Page, renders: string, stem: string, app: Buffer, reference: Buffer) {
  mkdirSync(renders, { recursive: true });
  writeFileSync(path.join(renders, `${stem}-app.png`), app);
  writeFileSync(path.join(renders, `${stem}-reference.png`), reference);
  if (size(app) !== size(reference)) return;
  const { count, png } = await diff(page, app, reference);
  writeFileSync(path.join(renders, `${stem}-diff.png`), png);
  writeFileSync(path.join(renders, `${stem}-diff.txt`), `${count}\n`);
}

export function lines(locator: Locator): Promise<string[]> {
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
