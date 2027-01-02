import { cpSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";

const TASK = "e2e settings schedules";
const api = (path: string) => `http://127.0.0.1:${process.env.FOUNDRY_E2E_API_PORT}${path}`;

async function add(page: Page, project: string) {
  await page.getByRole("button", { name: "Add schedule", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "New task" });
  await dialog.getByRole("textbox", { name: "What should Claude work on?" }).fill(TASK);
  const projects = dialog.getByRole("radiogroup", { name: "Project" });
  await projects.getByText(project, { exact: true }).click();
  await expect(projects.getByRole("radio", { name: project, exact: true })).toBeChecked();
  await dialog.getByRole("textbox", { name: "Time" }).fill("23:59");
  await dialog.getByRole("button", { name: "Schedule", exact: true }).click();
  await expect(dialog.getByRole("status")).toContainText("Scheduled. Next run");
  await dialog.getByRole("button", { name: "Close" }).click();
}

test("two projects' schedules of one task share a group, and the one paused with its switch is still paused and off today's line after a reload", async ({ page, request }) => {
  const second = process.env.FOUNDRY_E2E_REPO!.replace(/remote\.git$/, "second.git");
  cpSync(process.env.FOUNDRY_E2E_REPO!, second, { recursive: true });
  const added = await request.post(api("/api/projects"), { data: { name: "second", repo: second } });
  expect(added.status()).toBe(201);

  await page.goto(`${process.env.FOUNDRY_E2E_URL}/settings/schedules`);
  await add(page, "demo");
  await add(page, "second");

  const group = page.getByRole("region", { name: TASK, exact: true });
  await expect(group).toHaveCount(1);
  await expect(group).toContainText("every day · 2 projects");
  await expect(group.getByRole("listitem")).toHaveCount(2);

  const today = page.getByRole("region", { name: /^Today · / });
  const mark = today.getByRole("img");
  await expect(mark).toHaveAccessibleName(/^23:59 (demo, due; second, due|second, due; demo, due)$/);

  const row = group.getByRole("listitem").filter({ hasText: "second" });
  const power = row.getByRole("switch");
  await expect(power).toBeChecked();
  await power.click();
  await expect(power).not.toBeChecked();
  await expect(row).toContainText("paused");
  await page.reload();
  await expect(power).not.toBeChecked();
  await expect(row).toContainText("paused");
  await expect(mark).toHaveAccessibleName("23:59 demo, due");
  await expect(today).toContainText("next: demo today 23:59");

  const size = page.viewportSize()!;
  await page.setViewportSize({ width: 700, height: 320 });
  await row.getByRole("button", { expanded: false }).click();
  await page.getByRole("button", { name: "The week" }).click();
  const week = page.getByRole("region", { name: "The week" });
  await expect(week).toBeVisible();
  const behind = await power.evaluate((input) => {
    input.scrollIntoView({ block: "start" });
    const box = input.getBoundingClientRect();
    const over = document.querySelector("[aria-label^='When each schedule runs']")!.closest("section")!;
    const cover = over.getBoundingClientRect();
    const [x, y] = [box.left + box.width / 2, box.top + box.height / 2];
    return { covered: y > cover.top && y < cover.bottom && x > cover.left && x < cover.right, onTop: over.contains(document.elementFromPoint(x, y)) };
  });
  expect(behind).toEqual({ covered: true, onTop: true });
  await page.getByRole("button", { name: "The week" }).click();
  await page.setViewportSize(size);

  for (let left = 2; left > 0; left--) {
    await group.getByRole("button", { name: /^More actions for / }).first().click();
    await page.getByRole("menuitem", { name: "Remove" }).click();
    await group.getByRole("button", { name: "Remove schedule" }).click();
    if (left > 1) await expect(group.getByRole("listitem")).toHaveCount(left - 1);
  }
  await expect(page.getByText("No schedules. Choose Repeat in New task to add one.")).toBeVisible();
  const { id } = (await added.json()) as { id: string };
  expect((await request.post(api(`/api/projects/${id}/remove`))).ok()).toBe(true);
});
