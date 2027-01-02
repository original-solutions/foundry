/// <reference lib="dom" />
import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import type { ReviewEnd, ReviewSession } from "../src/generated/wire";
import { Answer, appUrl, fromApi, lines, own, REFERENCE, settle, SHOT, size, snapshotOf, TEST_CSS, themedPages, THRESHOLD, writeRenders, type Guard, type Served } from "./visual";

interface Fixture {
  now: number;
  peek: string;
  snapshot: {
    protocol: number;
    records: { kind: string; owner: string; version: number; deleted: boolean; body: Record<string, unknown> }[];
    settings: { factory: unknown; projects: { id: string; name: string }[]; project_factory: Record<string, unknown> };
  };
  factory: { project: string }[];
  api: Record<string, unknown>;
  terminal: { id: string; bytes: string };
}

type Frame = "flow-running" | "flow-finished";
type Theme = "dark" | "light";

interface Part {
  name: string;
  layer: string;
  app: (page: Page) => Locator;
  width?: number;
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Fixture;
const references = path.resolve(import.meta.dirname, "../../docs/specs/review-gate");
const renders = path.resolve(import.meta.dirname, "../test-results/review-visual");
const MAX_DIFF_PIXELS = 8;
const PULL_REQUEST = 2443;
const WORKSPACE = "gate-workspace";

const PANEL: [name: string, findings: number][] = [
  ["Bug analyst", 1],
  ["Blind reader", 0],
  ["Test coverage", 0],
  ["Design system", 0],
  ["Spec traceability", 0],
  ["Technical quality", 1],
  ["Security", 1],
  ["Reliability", 0],
  ["API contract", 0],
  ["Adversarial", 0],
];
const WORKING = ["Test coverage", "Technical quality", "API contract"];
const END: ReviewEnd = { score: 4, open: 2 };

const personaId = (name: string) => name.toLowerCase().replaceAll(" ", "-");
const panel = PANEL.map(([name]) => ({ id: personaId(name), name }));

function seats(frame: Frame) {
  const builder = fixture.snapshot.records.find((record) => record.kind === "session" && record.body.terminal === fixture.terminal.id)!;
  const { project } = fixture.snapshot.records.find((record) => record.kind === "workspace" && record.body.id === builder.body.workspace)!.body;
  const finished = frame === "flow-finished";
  const outcome = finished ? { outcome: "finished" as const, end: END } : {};
  const review = (persona: string): ReviewSession => ({ pull_request: PULL_REQUEST, round: 3, pr_round: 3, persona, head: "4c1a9e0", panel, ...outcome });
  const sessions: [string, ReviewSession][] = PANEL.map(([name, findings]) => [name, { ...review(personaId(name)), ...((finished || !WORKING.includes(name)) && { findings }) }]);
  if (finished) sessions.push(["Checker", { ...review("checker"), checked: { kept: 2, joined: 1 } }]);
  const at = (version: number, deleted: boolean) => ({ owner: builder.owner, version: 900_000 + version, deleted });
  return [
    { kind: "workspace", ...at(0, false), body: { id: WORKSPACE, project, name: "fac/2406-1-g3", branch: "", base: "main", setup: null } },
    ...sessions.flatMap(([name, body], i) => [
      { kind: "terminal", ...at(i * 2 + 1, finished), body: { id: `seat-terminal-${i}`, workspace: WORKSPACE, state: finished ? "exited" : "running", exit_code: finished ? 0 : null } },
      { kind: "session", ...at(i * 2 + 2, false), body: { id: `seat-${i}`, workspace: WORKSPACE, terminal: `seat-terminal-${i}`, model: "opus", conversation: `seat-conversation-${i}`, state: finished ? "finished" : body.findings === undefined ? "working" : "done", name, since: fixture.now - 60_000, review: body } },
    ]),
  ];
}

function factoryRead() {
  const { settings } = fixture.snapshot;
  const { id: writer } = fixture.api["GET /api/machine"] as { id: string };
  return {
    settings: settings.factory,
    projects: settings.projects.map(({ id, name }) => {
      const status = fixture.factory.find((entry) => entry.project === id) ?? null;
      return { id, name, factory: settings.project_factory[id], writer: status && writer, status };
    }),
  };
}

function served(frame: Frame): Served {
  const { protocol } = fixture.snapshot;
  const snapshot = { ...fixture.snapshot, records: [...fixture.snapshot.records, ...seats(frame)] };
  return {
    pages: themedPages(references, ["flow-running", "flow-finished"]),
    answer: (key) => (key === "GET /api/factory" ? new Answer(200, factoryRead()) : fromApi(fixture.api)(key)),
    events: [snapshot, ...fixture.factory.map((status) => ({ type: "factory_status", protocol, status }))],
    terminal: {
      path: `/api/terminals/${encodeURIComponent(fixture.terminal.id)}`,
      play: (ws) => {
        ws.onMessage(() => {});
        ws.send(Buffer.from(fixture.terminal.bytes, "utf8"));
      },
    },
  };
}

const test = base.extend<{ frame: Frame; guard: Guard }>({
  frame: ["flow-running", { option: true }],
  guard: async ({ page, frame }, provide) => {
    const guard = await own(page, served(frame));
    await provide(guard);
    guard.check();
  },
});

test.use({ viewport: { width: 1440, height: 1500 }, deviceScaleFactor: 1, timezoneId: "Australia/Brisbane", locale: "en-AU" });

const card = (page: Page) => page.getByRole("article", { name: fixture.peek, exact: true });
const peek = (page: Page) => page.getByRole("complementary", { name: `Peek at ${fixture.peek}` });

const LINE: Part = { name: "line", layer: '[data-pencil-name="Card #2406"] [data-pencil-name="Review line"]', app: (page) => card(page).getByRole("button", { name: /^Review · round 3/ }) };
const PANEL_OPEN: Part = { name: "panel", layer: '[data-pencil-name="Sessions Block"] [data-pencil-name="Review"]', app: (page) => peek(page).getByRole("region", { name: "Review", exact: true }), width: 499 };

async function shotOf(element: Locator, width?: number) {
  await element.evaluate((layer: HTMLElement, width) => {
    layer.style.width = width === undefined ? "max-content" : `${width}px`;
    const { left, top } = layer.getBoundingClientRect();
    layer.style.position = "relative";
    layer.style.left = `${Math.ceil(left) - left}px`;
    layer.style.top = `${Math.ceil(top) - top}px`;
  }, width);
  return element.screenshot(SHOT);
}

async function referenceShot(page: Page, { layer, width }: Part) {
  const element = page.locator(layer);
  await expect(element, `the reference's ${layer} layer`).toHaveCount(1);
  return { png: await shotOf(element, width), text: await lines(element) };
}

async function compare(page: Page, stem: string, { name, app, width }: Part, { png, text }: { png: Buffer; text: string[] }) {
  const file = snapshotOf(renders, `${stem}-${name}.png`, png);
  const element = app(page);
  const shot = await shotOf(element, width);
  await writeRenders(page, renders, `${stem}-${name}`, shot, png);
  expect.soft(size(shot), `the ${name}'s size against its picture`).toBe(size(png));
  expect.soft(await lines(element), `the ${name}'s text, line by line`).toEqual(text);
  await expect.soft(element, `the ${name} against its picture`).toHaveScreenshot(file, { ...SHOT, threshold: THRESHOLD, maxDiffPixels: MAX_DIFF_PIXELS });
}

for (const frame of ["flow-running", "flow-finished"] as const) {
  for (const theme of ["dark", "light"] as const satisfies Theme[]) {
    test.describe(`${frame}, ${theme}`, () => {
      test.use({ frame });

      test("the review's line on the card, and the rows it opens to in the peek, match the picture", async ({ page, guard }) => {
        await page.clock.setFixedTime(fixture.now);
        await page.addInitScript((value) => {
          if (location.origin !== "null") localStorage.setItem("foundry.theme", value);
        }, theme);
        await page.goto(`${REFERENCE}/${frame}-${theme}.html`);
        await page.addStyleTag({ content: TEST_CSS });
        await settle(page, guard);
        const pictures = { line: await referenceShot(page, LINE), panel: await referenceShot(page, PANEL_OPEN) };

        await page.goto(`${appUrl()}/`);
        await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
        await page.addStyleTag({ content: TEST_CSS });
        await settle(page, guard);
        await compare(page, `${frame}-${theme}`, LINE, pictures.line);

        await LINE.app(page).click();
        await expect(peek(page).getByRole("list", { name: "Review sessions" }).getByRole("listitem")).toHaveCount(PANEL.length + 1);
        await expect(peek(page)).toContainText("2 sessions ·");
        await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
        await settle(page, guard);
        await compare(page, `${frame}-${theme}`, PANEL_OPEN, pictures.panel);
      });
    });
  }
}
