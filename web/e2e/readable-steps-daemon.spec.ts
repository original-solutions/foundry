import { expect, test } from "@playwright/test";
import { type AgentStep, type FactoryDaemon, startFactory } from "./factory-daemon";

const PROMPT = "run the checks";
const FAILING = "./check.sh --all";
const PASSING = "git status --short";
const MESSAGE = Array.from({ length: 20 }, (_, at) => `Line ${at + 1} of what I did.`).join("\n");
const ERROR = `Exit code 3\n${"checking one more file\n".repeat(450)}the last check did not pass`;

const command = (id: string, line: string) => ({ tool_name: "Bash", tool_use_id: id, tool_input: { command: line } });

const TURN: AgentStep[] = [
  { hook: { event: "PreToolUse", ...command("toolu_fails", FAILING) } },
  { hook: { event: "PreToolUse", ...command("toolu_passes", PASSING) } },
  { hook: { event: "PostToolUse", ...command("toolu_passes", PASSING), tool_response: {} } },
  { hook: { event: "PostToolUseFailure", ...command("toolu_fails", FAILING), error: ERROR, is_interrupt: false } },
  { stop: { last_assistant_message: MESSAGE } },
];

let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(120_000);
  factory = await startFactory(["original-solutions/demo"], {}, () => ({ agent: async () => TURN, review: async () => ({}) }));
});

test.afterAll(async () => {
  await factory?.stop();
});

test("Steps shows the failed command, the end of its error, the count and what the agent said", async ({ page }, info) => {
  await page.goto(factory.ui);
  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog", { name: "New task" });
  await dialog.getByRole("textbox", { name: "What should Claude work on?" }).fill(PROMPT);
  await dialog.getByRole("radiogroup", { name: "Project" }).getByRole("radio", { name: "demo" }).check();
  await dialog.getByRole("button", { name: "Start" }).click();
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);

  await page.getByRole("button", { name: "Steps", exact: true }).click();
  const steps = page.getByRole("complementary", { name: "Steps" });
  await expect(steps.getByText(/^Finished in /)).toBeVisible({ timeout: 60_000 });
  await expect(steps.getByText("2 commands · 1 failed")).toBeVisible();

  const inner = steps.getByRole("list", { name: "Steps of this turn" });
  const failed = inner.getByRole("listitem").filter({ hasText: FAILING });
  const passed = inner.getByRole("listitem").filter({ hasText: PASSING });
  await expect(failed.getByText("Exit 3", { exact: true })).toBeVisible();
  await expect(passed).toBeVisible();
  await expect(passed).not.toContainText(/Exit|Failed|Stopped/);
  const error = failed.getByRole("group", { name: "The end of the error" });
  await expect(error.getByText("the last check did not pass")).toBeVisible();
  expect(await error.evaluate((at) => at.scrollHeight > at.clientHeight)).toBe(true);

  const said = steps.getByText("Line 1 of what I did.");
  const isCut = () => said.evaluate((at) => at.scrollHeight > at.clientHeight + 1);
  const shots = async (name: string) => {
    for (const theme of ["dark", "light"]) {
      await page.evaluate((to) => localStorage.setItem("foundry.theme", to), theme);
      await page.evaluate((to) => document.documentElement.setAttribute("data-theme", to), theme);
      for (const [size, width] of Object.entries({ desktop: 1280, phone: 390 })) {
        await page.setViewportSize({ width, height: 844 });
        await expect(steps).toBeVisible();
        await page.screenshot({ path: info.outputPath(`steps-${name}-${size}-${theme}.png`), animations: "disabled" });
      }
    }
    await page.setViewportSize({ width: 1280, height: 844 });
  };
  expect(await isCut()).toBe(true);
  await shots("cut");

  await steps.getByRole("button", { name: "Show all" }).click();
  expect(await isCut()).toBe(false);
  const last = await said.evaluate((at) => at.textContent);
  expect(last).toBe(MESSAGE);
  await shots("all");
});
