import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test as base } from "@playwright/test";
import { Answer, appUrl, fromApi, own, type Guard } from "./visual";

interface Board {
  now: number;
  peek: string;
  snapshot: {
    protocol: number;
    settings: { projects: { id: string; name: string }[]; factory: unknown; project_factory: Record<string, unknown> };
  };
  factory: { project: string }[];
  api: Record<string, unknown>;
  terminal: { id: string; bytes: string };
}

const board = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;
const { settings, protocol } = board.snapshot;
const writer = (board.api["GET /api/machine"] as { id: string }).id;
const factory = {
  settings: settings.factory,
  projects: settings.projects.map(({ id, name }) => {
    const status = board.factory.find((entry) => entry.project === id) ?? null;
    return { id, name, factory: settings.project_factory[id], writer: status ? writer : null, status };
  }),
};

const test = base.extend<{ guard: Guard }>({
  guard: async ({ page }, provide) => {
    const guard = await own(page, {
      pages: {},
      answer: (key) => (key === "GET /api/factory" ? new Answer(200, factory) : fromApi(board.api)(key)),
      events: [board.snapshot, ...board.factory.map((status) => ({ type: "factory_status", protocol, status }))],
      terminal: {
        path: `/api/terminals/${encodeURIComponent(board.terminal.id)}`,
        play: (ws) => {
          ws.onMessage(() => {});
          ws.send(Buffer.from(board.terminal.bytes, "utf8"));
        },
      },
    });
    await provide(guard);
    guard.check();
  },
});

test.use({ viewport: { width: 1920, height: 1420 } });

test.beforeEach(async ({ page, guard }) => {
  expect(guard).toBeDefined();
  await page.clock.setFixedTime(board.now);
  await page.goto(`${appUrl()}/`);
});

test("a run card's clicks open its peek, close it and open it again", async ({ page }) => {
  const card = page.getByRole("article", { name: board.peek, exact: true });
  const peek = page.getByRole("complementary", { name: `Peek at ${board.peek}` });
  await card.click();
  await expect(peek).toBeVisible();
  await card.click();
  await expect(peek).toHaveCount(0);
  await expect(card).toHaveAttribute("aria-current", "true");
  await expect(card).toBeFocused();
  await card.click();
  await expect(peek).toBeVisible();
});

test("a double-click on a run card leaves its peek open", async ({ page }) => {
  const card = page.getByRole("article", { name: board.peek, exact: true });
  const peek = page.getByRole("complementary", { name: `Peek at ${board.peek}` });
  await card.dblclick();
  await expect(card).toHaveAttribute("aria-current", "true");
  await expect(peek).toBeVisible();
});
