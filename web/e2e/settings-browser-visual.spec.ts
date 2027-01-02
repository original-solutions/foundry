import { readFileSync } from "node:fs";
import path from "node:path";
import { AWAY_SINCE } from "../src/generated/limits";
import { compareSettings, settingsTest, themes } from "./settings-visual";
import type { Api, Snapshot } from "./visual";

interface Named {
  id: string;
  name: string;
}

const fleet = JSON.parse(readFileSync(path.join(import.meta.dirname, "fixtures/ai-accounts.json"), "utf8")) as { now: number; api: Api; snapshot: Snapshot };
const snapshot = fleet.snapshot as Snapshot & { settings: Record<string, unknown> & { machines: Named[] }; held: Record<string, object> };
const me = snapshot.settings.machines[0]!;
const protocol = Math.max(AWAY_SINCE, snapshot.protocol as number);

const others = ["trilogy-mac", "foundry-w5", "foundry-w6", "foundry-w7", "foundry-w8", "foundry-w9"].map((name, at) => {
  const id = `${String(at + 1).padStart(8, "0")}-0000-4000-8000-00000000000a`;
  return { id, name, address: `100.64.0.${at + 30}`, key: id.replace(/-/g, "").repeat(2) };
});
const coordinator = others[0]!;
const machines = [coordinator, me, ...others.slice(1)];

const drawn = {
  now: fleet.now,
  api: fleet.api,
  snapshot: {
    ...snapshot,
    settings: {
      ...snapshot.settings,
      machines,
      priority: machines.map((one) => one.id),
      away: { digest_at: "07:30", zone: "Australia/Brisbane", notify: ["session_stuck", "session_failed", "run_stuck", "run_needs_info", "scheduled_over_limit"] },
    },
    online: machines.map((one) => one.id),
    protocol,
    status: Object.fromEntries(machines.map((one) => [one.id, "online"])),
    protocols: Object.fromEntries(machines.map((one) => [one.id, protocol])),
    held: Object.fromEntries(machines.map((one) => [one.id, { ...snapshot.held[me.id], notify_webhook: one === coordinator }])),
  },
} as unknown as { now: number; api: Api; snapshot: Snapshot };

const test = settingsTest({ frames: ["browser", "away"], ...drawn });
test.use({
  locale: "en-GB",
  launchOptions: [
    async ({ launchOptions }, use) => {
      await use({ ...launchOptions, args: [...(launchOptions.args ?? []), "--lang=en-GB"], env: { ...process.env, LANGUAGE: "en_GB" } as Record<string, string> });
    },
    { scope: "worker" },
  ],
});

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "platform", { get: () => "MacIntel" });
    Object.defineProperty(Notification, "permission", { get: () => "default" });
    localStorage.setItem("foundry.notify", JSON.stringify({ cards: true, desktop: false, away: true }));
  });
});

for (const theme of themes) {
  test(`${theme}: This browser matches the drawn page`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "browser",
      open: "/settings/browser",
      reference: { remove: ["Open or close the Sessions l/.."] },
      app: (pane) => ({ remove: [pane.getByText(/^digest 07:30 · webhook on 1 of 7$/)] }),
    });
  });

  test(`${theme}: When nobody is watching matches the drawn page`, async ({ page, guard }) => {
    await compareSettings(page, guard, {
      theme,
      frame: "away",
      open: "/settings/watching",
      reference: { remove: ["View catch-up  →"] },
    });
  });
}
