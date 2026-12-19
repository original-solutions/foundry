import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

interface Held {
  run: string;
  kind: string;
  reason: string;
  pr_url: string | null;
  retryable: boolean;
  title: string;
  draft?: unknown;
}

interface Item {
  id: string;
  kind: string;
  what: string;
  todo: string;
  issue_url: string | null;
  pr_url: string | null;
  retryable?: boolean;
}

interface Board {
  now: number;
  snapshot: { settings: { projects: { id: string; name: string }[]; factory: unknown; project_factory: Record<string, Record<string, unknown>> } };
  factory: { project: string; held_up?: Held[] }[];
  api: Record<string, unknown>;
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;

const SEEDS = "example__tally-sheets__2384__1";
const PRICES = "example__tally-sheets__2405__1";
const ANSWER = "Keep the bill amounts. Raise each client's seeded funding to match.";

function drafted(text: string) {
  return {
    kind: "needs_info",
    state: "drafted",
    questions: "Should I lower the bill amounts?",
    answer: { text, citations: [{ kind: "learning", number: 7 }, { kind: "issue" }], learnings: [{ number: 7, text: "Seed data follows the last quarter's seed" }] },
  };
}

function boardWithDrafts(): { board: Board; titles: Record<string, string> } {
  const board = structuredClone(fixture);
  const titles: Record<string, string> = {};
  for (const status of board.factory) {
    for (const held of status.held_up ?? []) {
      if (held.run === SEEDS) held.draft = drafted(ANSWER);
      if (held.run === PRICES) Object.assign(held, { kind: "needs_info", reason: "Builder asks: should managers see prices read-only?", pr_url: null, retryable: false, draft: drafted("Yes. Managers see prices read-only.") });
      if (held.run === SEEDS || held.run === PRICES) titles[held.run] = held.title;
      if (held.run === SEEDS || held.run === PRICES) board.snapshot.settings.project_factory[status.project].director = "foundry-director";
    }
  }
  const attention = board.api["GET /api/attention"] as { items: Item[] };
  for (const item of attention.items) {
    if (item.id !== `run_stuck:${PRICES}`) continue;
    Object.assign(item, { id: `run_needs_info:${PRICES}`, kind: "run_needs_info", what: "tally-sheets #2405 needs an answer: should managers see prices read-only?", todo: "Answer on the issue", pr_url: null });
    delete item.retryable;
  }
  return { board, titles };
}

function factoryRead(board: Board): unknown {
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

async function fake(page: Page, board: Board): Promise<string[]> {
  const app = new URL(process.env.FOUNDRY_E2E_URL ?? "");
  const posts: string[] = [];
  await page.route(
    () => true,
    async (route) => {
      const url = new URL(route.request().url());
      if (url.origin === app.origin && !url.pathname.startsWith("/api/")) return route.continue();
      return route.abort("blockedbyclient");
    },
  );
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const key = `${request.method()} ${url.pathname}`;
    if (request.method() === "POST" && /^\/api\/attention\/[^/]+\/(send|leave)$/.test(url.pathname)) {
      posts.push(decodeURIComponent(url.pathname));
      return route.fulfill({ status: 204 });
    }
    if (key === "GET /api/factory") return route.fulfill({ status: 200, json: factoryRead(board) });
    if (key in board.api) return route.fulfill({ status: 200, json: board.api[key] });
    return route.abort("blockedbyclient");
  });
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        const { snapshot } = board as unknown as { snapshot: { protocol: number } };
        ws.send(JSON.stringify(snapshot));
        for (const status of board.factory) ws.send(JSON.stringify({ type: "factory_status", protocol: snapshot.protocol, status }));
        return;
      }
      void ws.close({ code: 1008, reason: "not faked" });
    },
  );
  return posts;
}

test.use({ viewport: { width: 1440, height: 1420 }, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test("a drafted Need you card sends the Director's answer on one card and leaves it on a second", async ({ page }) => {
  const { board, titles } = boardWithDrafts();
  const posts = await fake(page, board);
  await page.clock.setFixedTime(board.now);
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);

  const need = page.getByRole("region", { name: "Need you", exact: true });
  const seeds = need.getByRole("article", { name: titles[SEEDS], exact: true });
  const prices = need.getByRole("article", { name: titles[PRICES], exact: true });
  await expect(seeds).toBeVisible();
  await expect(prices).toBeVisible();

  const block = seeds.locator("[data-director]");
  await expect(block).toContainText("DIRECTOR · DRAFT ANSWER");
  await expect(block).toContainText(ANSWER);
  await expect(block).toContainText("from 1 learning · not sent");

  await seeds.getByRole("button", { name: "Send answer", exact: true }).click();
  await expect.poll(() => posts).toEqual([`/api/attention/run_needs_info:${SEEDS}/send`]);

  await prices.getByRole("button", { name: "Leave", exact: true }).focus();
  await page.keyboard.press("Enter");
  await expect.poll(() => posts).toEqual([`/api/attention/run_needs_info:${SEEDS}/send`, `/api/attention/run_needs_info:${PRICES}/leave`]);
});
