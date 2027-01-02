import { expect, test, type Page } from "@playwright/test";
import { type FactoryDaemon, startFactory, type Turn } from "./factory-daemon";

const REPO = "acme/labs";
const DETAILS = ["verbose", "showThinkingSummaries"];
const turns: Turn[] = [];
let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(120_000);
  factory = await startFactory([REPO], {}, () => ({
    agent: async (turn) => {
      turns.push(turn);
      return "Done.";
    },
    review: async () => ({}),
  }));
});

test.afterAll(async () => factory?.stop());

async function turnDetailedSessions(page: Page, on: boolean) {
  await page.goto(`${factory.ui}/settings/labs`);
  const toggle = page.getByRole("region", { name: "On every machine" }).getByRole("switch", { name: "Detailed sessions" });
  await expect(toggle).toBeChecked({ checked: !on });
  const saved = page.waitForResponse((response) => new URL(response.url()).pathname === "/api/labs/detailed-sessions");
  await toggle.click();
  expect((await saved).status()).toBe(204);
  await page.reload();
  await expect(toggle).toBeChecked({ checked: on });
}

async function settingsGivenTo(page: Page, prompt: string) {
  await page.goto(`${factory.ui}/`);
  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog", { name: "New task" });
  await dialog.getByRole("textbox", { name: "What should Claude work on?" }).fill(prompt);
  await dialog.getByRole("radiogroup", { name: "Project" }).getByRole("radio", { name: "labs" }).check();
  await dialog.getByRole("button", { name: "Start" }).click();
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  const given = () => turns.find((turn) => turn.prompt.includes(prompt))?.settings;
  await expect.poll(given, { timeout: 60_000 }).toHaveProperty("hooks");
  return given()!;
}

test("a session started while Detailed sessions is on is given both keys, and one started after it is off is given neither", async ({ page }) => {
  test.setTimeout(180_000);
  await turnDetailedSessions(page, true);
  expect(await settingsGivenTo(page, "show me the details")).toMatchObject({ verbose: true, showThinkingSummaries: true });
  expect(await page.evaluate(() => localStorage.getItem("foundry.labs"))).toBeNull();

  await turnDetailedSessions(page, false);
  const plain = await settingsGivenTo(page, "keep it short");
  expect(DETAILS.filter((key) => key in plain)).toEqual([]);
});
