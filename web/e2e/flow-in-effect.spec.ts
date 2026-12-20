import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";

interface Board {
  snapshot: { protocol: number; settings: { projects: { id: string; name: string }[]; factory: Record<string, unknown> } };
  factory: unknown[];
  api: Record<string, unknown>;
}

const fixture = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/flow-board.json"), "utf8")) as Board;

const CONFIG = {
  text: "factory:\n  gate: [make test]\n  limits: { minutes: 90, gate_retries: 2 }\n",
  head: "0123456789abcdef0123456789abcdef01234567",
  branch: "main",
  errors: [],
  limits: [
    { key: "minutes", value: 90, default: false },
    { key: "gate_retries", value: 2, default: false },
    { key: "checks_minutes", value: 30, default: true },
    { key: "interruption_resumes", value: 2, default: true },
    { key: "review_rounds", value: 10, default: true },
    { key: "stuck_rounds", value: 0, default: true },
    { key: "stuck_window_hours", value: 24, default: true },
  ],
};

async function fake(page: Page, board: Board, project: string): Promise<void> {
  const app = new URL(process.env.FOUNDRY_E2E_URL ?? "");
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
    if (key === `GET /api/projects/${project}/factory-config`) return route.fulfill({ status: 200, json: CONFIG });
    if (key in board.api) return route.fulfill({ status: 200, json: board.api[key] });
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
      void ws.close({ code: 1008, reason: "not faked" });
    },
  );
}

test("an open project in Settings → Projects reads what its next run uses In effect", async ({ page }) => {
  const board = structuredClone(fixture);
  Object.assign(board.snapshot.settings.factory, { model: "sonnet", effort: "max" });
  const project = board.snapshot.settings.projects[0];
  await fake(page, board, project.id);
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/projects`);

  await page.getByRole("button", { name: `Runs for ${project.name}`, exact: true }).click();
  const effect = page.getByRole("region", { name: "In effect", exact: true });
  await expect(effect).toBeVisible();

  const entries = effect.locator("dl > div");
  await expect(entries).toHaveText([/^Factorysonnet · maxfleet$/, /^Directorfable · max$/, /^minutes90$/, /^gate_retries2$/, /^checks_minutes30default$/, /^interruption_resumes2default$/, /^review_rounds10default$/, /^stuck_rounds0default$/, /^stuck_window_hours24default$/, /^ConfigLoads$/]);

  await effect.getByRole("link", { name: "Director", exact: true }).click();
  await expect(page).toHaveURL(/\/settings\/factory$/);
});
