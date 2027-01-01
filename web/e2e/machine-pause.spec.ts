import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page, type WebSocketRoute } from "@playwright/test";
import { MACHINE_PAUSE_SINCE } from "../src/generated/limits";

interface Board {
  now: number;
  snapshot: { protocol: number; settings: { seq: number; paused?: string[] } & Record<string, unknown> };
  factory: unknown[];
  api: Record<string, unknown>;
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;

const W2 = "213481ec-eb17-5864-99b9-0f32c523f47e";
const LIMITS = "At most 6 sessions · load 2 per core · 10 GB disk free";

async function fake(page: Page): Promise<{ paused: boolean }[]> {
  const app = new URL(process.env.FOUNDRY_E2E_URL ?? "");
  const board = structuredClone(fixture);
  board.snapshot.protocol = MACHINE_PAUSE_SINCE;
  const sent: { paused: boolean }[] = [];
  const sockets: WebSocketRoute[] = [];
  const settings = () => board.snapshot.settings;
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
    if (key === `POST /api/machines/${W2}/pause`) {
      const body = request.postDataJSON() as { paused: boolean };
      sent.push(body);
      const others = (settings().paused ?? []).filter((id) => id !== W2);
      board.snapshot.settings = { ...settings(), seq: settings().seq + 1, paused: body.paused ? [...others, W2] : others };
      await route.fulfill({ status: 204 });
      for (const ws of sockets) ws.send(JSON.stringify({ type: "settings", settings: settings() }));
      return;
    }
    if (key in board.api) return route.fulfill({ status: 200, json: board.api[key] });
    return route.abort("blockedbyclient");
  });
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        sockets.push(ws);
        ws.send(JSON.stringify(board.snapshot));
        return;
      }
      void ws.close({ code: 1008, reason: "not faked" });
    },
  );
  return sent;
}

test.use({ viewport: { width: 1440, height: 1420 }, timezoneId: "Australia/Brisbane", locale: "en-AU" });

test("a machine paused from its page reads Paused on the machines board with its limits unchanged, and unpauses", async ({ page }) => {
  const sent = await fake(page);
  await page.clock.setFixedTime(fixture.now);
  const app = process.env.FOUNDRY_E2E_URL;

  await page.goto(`${app}/settings/machines/${W2}`);
  const work = page.getByRole("group", { name: "New work", exact: true });
  const toggle = work.getByRole("switch", { name: "Take new work", exact: true });
  await expect(work.getByText("Taking work", { exact: true })).toBeVisible();
  await expect(toggle).toBeChecked();

  await toggle.click();
  await expect.poll(() => sent).toEqual([{ paused: true }]);
  await expect(toggle).not.toBeChecked();
  await expect(work.getByText("Paused", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toHaveCount(0);

  await page.getByRole("link", { name: "Machines", exact: true }).first().click();
  const card = page.getByRole("article", { name: "foundry-w2", exact: true });
  await expect(card.getByText("Paused", { exact: true })).toBeVisible();
  await expect(card.getByText(LIMITS, { exact: true })).toBeVisible();
  await expect(page.getByRole("article", { name: "foundry-w3", exact: true }).getByText("Paused", { exact: true })).toHaveCount(0);

  await card.getByRole("link", { name: "Settings", exact: true }).click();
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect.poll(() => sent).toEqual([{ paused: true }, { paused: false }]);
  await expect(toggle).toBeChecked();
  await expect(work.getByText("Taking work", { exact: true })).toBeVisible();

  await page.getByRole("link", { name: "Machines", exact: true }).first().click();
  await expect(card.getByText(LIMITS, { exact: true })).toBeVisible();
  await expect(card.getByText("Paused", { exact: true })).toHaveCount(0);
});

test("a click on a machine row's limits or providers opens the machine's page", async ({ page }) => {
  await fake(page);
  await page.clock.setFixedTime(fixture.now);

  for (const across of [0.4, 0.55, 0.7, 0.85]) {
    await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/machines`);
    const row = page.getByRole("listitem", { name: "foundry-w2", exact: true });
    await expect(row).toBeVisible();
    const box = (await row.boundingBox())!;
    await page.mouse.click(box.x + box.width * across, box.y + box.height / 2);
    await expect(page).toHaveURL(new RegExp(`/settings/machines/${W2}$`));
  }
});

test("pointing at a machine row's provider bars names each provider's state", async ({ page }) => {
  await fake(page);
  await page.clock.setFixedTime(fixture.now);
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/machines`);
  const bars = page.getByRole("listitem", { name: "foundry-w2", exact: true }).getByText("0 / 4").filter({ visible: true });
  await bars.hover();
  await expect(bars.locator("xpath=..")).toHaveAttribute("title", /^Claude: .+\nCodex: /);
});

test("a machine page's save bar stays in the window while its limits scroll past the foot", async ({ page }) => {
  await fake(page);
  await page.clock.setFixedTime(fixture.now);
  await page.setViewportSize({ width: 390, height: 700 });
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/machines/${W2}`);
  await page.getByRole("button", { name: /^Max sessions/ }).click();
  await page.getByRole("spinbutton", { name: "Max sessions", exact: true }).fill("5");
  await page.evaluate(() => window.scrollTo(0, 0));
  await expect(page.getByRole("button", { name: "Save 1 change", exact: true })).toBeInViewport({ ratio: 1 });
});
