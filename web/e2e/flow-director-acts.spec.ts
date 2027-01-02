import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import { type FactoryDaemon, OWNER, type Played, startFactory } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const MESSAGE = "unblock all stuck issues";
const STUCK = [12, 13];
const UNSURE = 14;
const run = (issue: number, attempt: number) => `${REPO.replace("/", "__")}__${issue}__${attempt}`;
const QUESTION = `Should run 1 of #${UNSURE} keep the old port or take the new one?`;
const LIST = JSON.stringify(STUCK.map((issue) => ({ do: "retry", run: run(issue, 1) })));
const REPLY = `Both stuck runs can start again.\n\n${QUESTION}\n\n\`\`\`actions\n${LIST}\n\`\`\``;

const built: string[] = [];
const asked: { tools: string; body: string }[] = [];

function played(github: FakeGithub): Played {
  for (const issue of [...STUCK, UNSURE]) {
    github.addIssue(REPO, issue, `Issue ${issue}`, "## Outcome\n\nIt works.\n\n## Acceptance criteria\n\n- [ ] The change does what the issue says.\n", OWNER);
    github.label(REPO, issue, "factory:ready", OWNER);
  }
  return {
    agent: async ({ tools, branch, cwd }) => {
      if (tools === "Read,Grep,Glob") {
        asked.push({ tools, body: readFileSync(path.join(cwd, "conversation.md"), "utf8") });
        return REPLY;
      }
      if (/^fac\/\d+-\d+$/.test(branch)) built.push(branch);
      if (branch === `fac/${UNSURE}-1`) return "1. Keep the old port, or take the new one?\n\nFACTORY-STOP: needs-info";
      return branch.endsWith("-1") ? "The package registry did not answer.\n\nFACTORY-STOP: stuck" : null;
    },
    review: async () => ({ code: 1 }),
  };
}

let factory: FactoryDaemon;

async function cards(): Promise<string[]> {
  const { items } = (await (await fetch(`${factory.ui}/api/attention`)).json()) as { items: { id: string }[] };
  return items.map(({ id }) => id);
}

test.describe.configure({ mode: "serial" });

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
  await factory.advancing(() => expect.poll(() => STUCK.map((issue) => factory.github.labels(REPO, issue).includes("factory:stuck")), { timeout: 240_000 }).toEqual(STUCK.map(() => true)));
  await factory.advancing(() => expect.poll(() => factory.github.labels(REPO, UNSURE), { timeout: 60_000 }).toContain("factory:needs-info"));
  await factory.advancing(() => expect.poll(cards, { timeout: 60_000 }).toEqual(expect.arrayContaining(STUCK.map((issue) => `run_stuck:${run(issue, 1)}`))));
});

test.afterAll(async () => {
  await factory?.stop();
});

test("a message starts both stuck runs again and asks one question about the third", async ({ page }) => {
  expect([...built].sort()).toEqual(["fac/12-1", "fac/13-1", "fac/14-1"]);
  await page.goto(`${factory.ui}/director`);
  await expect(page.getByText("The Director answers and acts here. It never merges or changes settings.")).toBeVisible();
  await page.getByRole("textbox", { name: "Message to the Director" }).fill(MESSAGE);
  await page.getByRole("button", { name: "Send", exact: true }).click();

  const reply = page.getByRole("article", { name: "The Director's reply", exact: true });
  await factory.advancing(() => expect(reply).toBeVisible({ timeout: 90_000 }));
  const lines = reply.getByRole("list", { name: "Actions" }).getByRole("listitem");
  await factory.advancing(() => expect(lines).toHaveText(STUCK.map((issue) => `Retry${REPO}#${issue}, run 1Done`), { timeout: 60_000 }));
  await expect(reply.getByText(QUESTION, { exact: true })).toHaveCount(1);
  await expect(reply).not.toContainText('"do"');

  await factory.advancing(() => expect.poll(() => [...built].sort(), { timeout: 90_000 }).toEqual(["fac/12-1", "fac/12-2", "fac/13-1", "fac/13-2", "fac/14-1"]));
  expect(factory.github.labels(REPO, UNSURE)).toContain("factory:needs-info");
  expect(asked).toHaveLength(1);
  expect(asked[0].body).toContain(MESSAGE);
});

test("the lines fit a page 390 wide", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`${factory.ui}/director`);
  const list = page.getByRole("list", { name: "Actions" });
  await expect(list.getByRole("listitem")).toHaveCount(STUCK.length);
  for (const line of await list.getByRole("listitem").all()) {
    const box = await line.boundingBox();
    expect(box!.x).toBeGreaterThanOrEqual(0);
    expect(box!.x + box!.width).toBeLessThanOrEqual(390);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
  await list.scrollIntoViewIfNeeded();
  await page.screenshot({ path: test.info().outputPath("director-390.png") });
});

test("the actions stay done, and none is done again, after the daemon starts again", async ({ page }) => {
  await factory.restart();
  await page.goto(`${factory.ui}/director`);
  await expect(page.getByRole("list", { name: "Actions" }).getByRole("listitem")).toHaveText([/Done$/, /Done$/]);
  expect(factory.github.unknown).toEqual([]);
  expect(built.filter((branch) => /-[3-9]$/.test(branch))).toEqual([]);
});
