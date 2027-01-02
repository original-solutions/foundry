import { expect, test, type Page } from "@playwright/test";

interface Session {
  kind: string;
  deleted?: boolean;
  body: { id: string; name?: string; terminal: string; conversation?: string; resumed_from?: string; state: string };
}

async function sessionOn(page: Page, terminal: string) {
  const answer = await page.request.get(`${process.env.FOUNDRY_E2E_URL}/api/state`);
  const { records } = (await answer.json()) as { records: Session[] };
  return records.find((record) => record.kind === "session" && !record.deleted && record.body.terminal === terminal)?.body;
}

const onPage = (page: Page) => page.url().split("/").at(-1) ?? "";

test("an ended session's row in the peek resumes it, at desktop and phone width", async ({ page }, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog", { name: "New task" });
  await dialog.getByRole("textbox", { name: "What should Claude work on?" }).fill("peek resume");
  await dialog.getByRole("radiogroup", { name: "Project" }).getByRole("radio", { name: "demo" }).check();
  await dialog.getByRole("button", { name: "Start" }).click();
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  const first = onPage(page);
  const pane = page.getByTestId(`pane-${first}`);
  await expect(pane.locator(".xterm-rows")).toContainText('PROMPT="peek resume"');
  await expect.poll(async () => (await sessionOn(page, first))?.state).toBe("idle");
  const before = await sessionOn(page, first);
  expect(before?.conversation).toBeTruthy();

  await pane.locator(".xterm").click();
  for (let line = 0; line < 50; line++) await page.keyboard.press("Enter");
  await expect.poll(async () => (await sessionOn(page, first))?.state).toBe("finished");
  const onThePage = pane.getByRole("button", { name: "Resume", exact: true });
  await expect(onThePage).toBeVisible();
  await expect(onThePage).toHaveCSS("border-top-width", "1px");
  await expect(onThePage).toHaveCSS("text-decoration-line", "none");
  const clear = await pane.getByRole("button", { name: "Clear", exact: true }).boundingBox();
  expect((await onThePage.boundingBox())!.x).toBeLessThan(clear!.x);
  await page.screenshot({ path: info.outputPath("terminal-page.png") });

  await page.getByRole("navigation", { name: "Foundry" }).getByRole("link", { name: /^Flow/ }).click();
  await page.getByRole("article", { name: "peek resume", exact: true }).click();
  const peek = page.getByRole("complementary", { name: "Peek at peek resume" });
  const row = peek.getByRole("list", { name: "Terminals" }).getByRole("listitem");
  const resume = peek.getByRole("button", { name: "Resume", exact: true });
  await expect(row.locator("button[aria-expanded]")).toHaveAttribute("aria-expanded", "true");
  await expect(row.getByText("Ended", { exact: true }).last()).toBeVisible();
  await expect(resume).toHaveCount(1);
  await expect(resume).toBeInViewport({ ratio: 1 });
  await page.screenshot({ path: info.outputPath("peek.png") });

  await page.setViewportSize({ width: 390, height: 844 });
  await expect(resume).toBeInViewport({ ratio: 1 });
  const opener = row.locator("button[aria-expanded]");
  await expect(opener.getByText("opus", { exact: true }).first()).toBeInViewport({ ratio: 1 });
  await expect(opener.getByText("Ended", { exact: true })).toBeInViewport({ ratio: 1 });
  expect((await resume.boundingBox())!.height).toBeGreaterThanOrEqual(40);
  expect(await peek.evaluate((node) => [node, ...node.querySelectorAll("ul, li, div")].filter((one) => one.scrollWidth > one.clientWidth && ["auto", "scroll"].includes(getComputedStyle(one).overflowX)).length)).toBe(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  await page.screenshot({ path: info.outputPath("peek-phone.png") });

  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(resume).toBeInViewport({ ratio: 1 });
  await resume.click();
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  const second = onPage(page);
  expect(second).not.toBe(first);
  await expect(page.getByTestId(`pane-${second}`).locator(".xterm-rows")).toContainText("fake agent ready");
  const after = await sessionOn(page, second);
  expect(after).toMatchObject({ resumed_from: before!.id, conversation: before!.conversation });
});
