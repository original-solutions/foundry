import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { type FactoryDaemon, OWNER, type Played, startFactory } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const ISSUE = 41;
const TITLE = "Raise the seeded funding";
const BODY = `## Outcome\n\n${TITLE}\n\n## Acceptance criteria\n\n- [ ] Each client's seed matches the bill.\n`;
const UNKNOWN = "Is the seed for each client or for each bill?";
const QUESTION = "What does one seed cover?";
const CHOICES = ["One seed for each client", "One seed for each bill"];
const WHY = "The criterion names the client.";
const DRAFT = "Use one seed for each client.";

const directed: string[] = [];
let asked = 0;
let vote: () => void = () => {};
const votes = new Promise<void>((resolve) => {
  vote = resolve;
});

function played(github: FakeGithub): Played {
  github.addIssue(REPO, ISSUE, TITLE, BODY, OWNER);
  return {
    agent: async ({ tools, cwd, branch, prompt }) => {
      if (tools === null) {
        if (branch !== `fac/${ISSUE}-1`) throw new Error(`no part for ${branch}`);
        return `1. ${UNKNOWN}\n\nFACTORY-STOP: needs-info`;
      }
      if (prompt.includes("You are the factory Director.")) {
        directed.push(readFileSync(path.join(cwd, ".factory/director-body.md"), "utf8"));
        if (directed.length > 1) return `${DRAFT}\n\nissue\nFACTORY-DIRECTOR: answer`;
        return [`question: ${QUESTION}`, ...CHOICES.map((choice) => `choice: ${choice}`), "leaning: 1", `why: ${WHY}`, "FACTORY-DIRECTOR: council"].join("\n");
      }
      asked += 1;
      await votes;
      return `CHOICE: 1\nWHY: ${WHY}`;
    },
    review: () => Promise.reject(new Error("no review was asked for")),
  };
}

let factory: FactoryDaemon;

test.use({ viewport: { width: 1440, height: 1420 } });

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
  const settings = { needs_info: "draft", stuck_retry: "off", answers_per_issue: 2, paused: false, disputed_finding: "rule", compact_at: 150000, days_kept: 7 };
  await factory.api("/api/director/settings", { ...settings, loaded: { ...settings, needs_info: "off" } });
  await factory.api("/api/council/settings", {
    members: [
      { model: "opus", effort: "high" },
      { model: "sonnet", effort: "high" },
    ],
  });
});

test.afterAll(async () => {
  vote();
  await factory?.stop();
});

const first = (page: Page) => page.getByRole("switch", { name: "Ask Council before answering for foundry", exact: true });

async function openProject(page: Page) {
  await page.goto(`${factory.ui}/settings/projects`);
  await page.getByRole("button", { name: "Edit foundry", exact: true }).click();
}

test("turn the switch on and find it on after a reload, then a run that misses information shows a council question before any draft", async ({ page }) => {
  test.setTimeout(300_000);
  await openProject(page);
  await expect(first(page)).not.toBeChecked();
  await first(page).click();
  await page.getByRole("button", { name: "Save 1 change", exact: true }).click();
  await expect(page.getByRole("region", { name: "Unsaved changes" })).toHaveCount(0);
  await page.reload();
  await openProject(page);
  await expect(first(page)).toBeChecked();

  factory.github.label(REPO, ISSUE, "factory:ready", OWNER);
  await factory.advancing(() => expect.poll(() => factory.github.labels(REPO, ISSUE), { timeout: 120_000 }).toContain("factory:needs-info"));
  await factory.advancing(() => expect.poll(() => asked, { timeout: 120_000 }).toBe(2));

  await page.goto(`${factory.ui}/`);
  await page.getByRole("region", { name: "Need you", exact: true }).getByRole("article", { name: TITLE, exact: true }).click();
  const peek = page.getByRole("complementary", { name: `Peek at ${TITLE}`, exact: true });
  const council = peek.locator("[data-draft-council]");
  await expect(council).toContainText(QUESTION);
  for (const choice of CHOICES) await expect(council).toContainText(choice);
  await expect(peek.getByText("Waits for the council.", { exact: true })).toBeVisible();
  await expect(page.getByText(DRAFT)).toHaveCount(0);
  await expect(peek.getByRole("button", { name: "Send answer", exact: true })).toHaveCount(0);
  expect(directed).toHaveLength(1);

  vote();
  await factory.advancing(() => expect(council).toContainText(`The council decided: 1. ${CHOICES[0]}`, { timeout: 120_000 }));
  await factory.advancing(() => expect(peek.getByText(DRAFT).first()).toBeVisible({ timeout: 120_000 }));
  expect(directed).toHaveLength(2);
  expect(directed[1]).toContain("## The council's decision");
  expect(JSON.stringify(factory.github.commentsOn(REPO, ISSUE))).not.toContain(DRAFT);
  expect(factory.github.unknown).toEqual([]);
});
