import { expect, test, type Page } from "@playwright/test";
import { sessionLabel } from "../src/labels";

/**
 * The session's row in the Sessions list once it took its task and went idle: its workspace, its
 * model, then the idle state. A session that has not taken the task yet has another state. After
 * the reload, only the Stop that ends the turn can make it idle again.
 */
const idle = new RegExp(`^e2e work / opus: ${sessionLabel.idle}$`);

/**
 * The page shows once the daemon's fleet has arrived: the board, whose counts line names the
 * machine, or, while the fleet has no workspace, the first-run page's question.
 */
const boardShows = (page: Page) => expect(page.getByText(/\b1 machine\b/).or(page.getByRole("heading", { name: "What should Claude work on?" }))).toBeVisible();

/**
 * The Sessions list, opened from the top bar. A floating list closes when a session is picked, so
 * each look at it opens it again; a docked one stays open, so it is opened only when it is not.
 */
async function sessions(page: Page) {
  const button = page.getByRole("button", { name: "Sessions" });
  if ((await button.getAttribute("aria-expanded")) !== "true") await button.click();
  const list = page.getByRole("region", { name: "Sessions", exact: true });
  await expect(list).toBeVisible();
  return list;
}

test("start a task, use its workspace's shell, and see the same screen after a reload", async ({ page }) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await boardShows(page);

  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog", { name: "New task" });
  // The task names the workspace.
  await dialog.getByRole("textbox", { name: "What should Claude work on?" }).fill("e2e work");
  await dialog.getByRole("radiogroup", { name: "Project" }).getByRole("radio", { name: "demo" }).check();
  await dialog.getByRole("button", { name: "Start" }).click();

  // Start lands in the new session's terminal. Back on the board, its card is the workspace, and
  // the Sessions list holds its terminals.
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  await page.getByRole("navigation", { name: "Foundry" }).getByRole("link", { name: /^Board/ }).click();
  await expect(page.getByRole("article", { name: "e2e work", exact: true })).toBeVisible();
  // The fake agent takes the task as its first prompt and ends its turn.
  const session = (await sessions(page)).getByRole("link", { name: idle });
  await expect(session).toBeVisible({ timeout: 60_000 });
  await session.click();
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  await expect(page.getByTestId(`pane-${page.url().split("/").at(-1)}`).locator(".xterm-rows")).toContainText('PROMPT="e2e work"');

  // The terminal's tab strip starts a shell in its workspace, and opens it. The page is on the
  // session's terminal, so a check of the URL's shape would pass before the move to the shell:
  // wait for the URL to leave the session's.
  const sessionUrl = page.url();
  await page.getByRole("button", { name: "New in e2e work" }).click();
  await page.getByRole("menuitem", { name: "New shell" }).click();
  await expect(page).not.toHaveURL(sessionUrl);
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  // The Sessions list holds the shell too; picking it closes the floating list.
  await (await sessions(page)).getByRole("link", { name: /^e2e work \/ shell/ }).click();
  const url = page.url();
  // The session's terminal stays mounted, hidden, beside the shell's: read the shell's pane.
  const pane = page.getByTestId(`pane-${url.split("/").at(-1)}`);

  const rows = pane.locator(".xterm-rows");
  await expect(rows).toBeVisible();
  // Keys typed before the shell's prompt shows could reach a terminal not yet attached.
  await expect(rows).toContainText("$");
  await pane.locator(".xterm").click();
  await page.keyboard.type("echo e2e-$((6*7))");
  await page.keyboard.press("Enter");
  await expect(rows).toContainText("e2e-42");

  await page.reload();

  await expect(page).toHaveURL(url);
  const again = await sessions(page);
  await expect(again.getByRole("link", { name: idle })).toBeVisible();
  await expect(again.getByRole("link", { name: /^e2e work \/ shell/ })).toBeVisible();
  await expect(rows).toContainText("e2e-42");
});

test("the Factory view on a daemon with no factory project shows each project's factory off", async ({ page }) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/factory`);
  await expect(page.getByRole("heading", { name: "Factory" })).toBeVisible();
  // The seeded project's factory is off, so it has no lease, queue or runs to show.
  const demo = page.getByRole("region", { name: "demo" });
  await expect(demo).toContainText("Factory off");
  await expect(demo.getByRole("button", { name: /^Stop/ })).toHaveCount(0);
  // No workspace on the board is a factory run.
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await boardShows(page);
  await expect(page.getByRole("link", { name: /^factory #/ })).toHaveCount(0);
});

test("open Settings with the keyboard, change Runs at once, review it, save it, and see it in the nav", async ({ page }) => {
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);
  await boardShows(page);

  // ⌘, on a Mac, Ctrl+, elsewhere.
  await page.keyboard.press(process.platform === "darwin" ? "Meta+," : "Control+,");
  await expect(page).toHaveURL(/\/settings$/);
  const nav = page.getByRole("navigation", { name: "Settings" });
  await expect(nav).toContainText("3 runs at once");

  // The row is "Runs at once"; its control keeps the name today's form gave it.
  await page.getByLabel("Max runs").fill("4");
  const bar = page.getByRole("region", { name: "Unsaved changes" });
  await expect(bar).toContainText("Runs at once 3 → 4");
  await bar.getByRole("button", { name: "Save 1 change" }).click();

  await expect(nav).toContainText("4 runs at once");
  await expect(bar).toHaveCount(0);
});
