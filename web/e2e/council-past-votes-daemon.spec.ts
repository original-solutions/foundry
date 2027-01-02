import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { type FactoryDaemon, OWNER, type Played, startFactory, type Turn } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const ISSUE = 41;
const SEATS = "Read,Grep,Glob";
const HEARD = "The council has answered.";

interface Asked {
  question: string;
  choices: string[];
  picks: Record<string, string>;
}

const UNANIMOUS: Asked = {
  question: "Is the seeded funding still wanted?",
  choices: ["Keep the issue", "Close the issue"],
  picks: { opus: "1", sonnet: "1", haiku: "1" },
};
const SPLIT: Asked = {
  question: "Which quarter should the seed match?",
  choices: ["Match last quarter", "Match this quarter"],
  picks: { opus: "1", sonnet: "2", haiku: "person" },
};
const ENTRIES = [
  [SPLIT.question, ["Claude · opus", "Match last quarter"], ["Claude · sonnet", "Match this quarter"], ["Claude · haiku", "The person"]],
  [UNANIMOUS.question, ["Claude · opus", "Keep the issue"], ["Claude · sonnet", "Keep the issue"], ["Claude · haiku", "Keep the issue"]],
];

let factory: FactoryDaemon;
let toAsk: Asked | undefined;
const models = new Map<string, string>();
const asked = new Map<string, Asked>();

async function modelOf(session: string): Promise<string> {
  const { records } = (await factory.api("/api/state")) as { records: { kind: string; body: { id: string; model: string } }[] };
  const found = records.find(({ kind, body }) => kind === "session" && body.id === session);
  if (!found) throw new Error(`no session ${session}`);
  return found.body.model;
}

async function member({ session, prompt }: Turn): Promise<string> {
  const body = / (?:is|are) in (.+?)\. Read /.exec(prompt)?.[1];
  const id = /\/sessions\/([^/]+)\/messages\//.exec(body ?? "")?.[1];
  if (!body || !id) throw new Error(`no part for ${prompt}`);
  if (!models.has(session)) {
    const brief = readFileSync(body, "utf8");
    models.set(session, await modelOf(id));
    asked.set(session, [UNANIMOUS, SPLIT].find(({ question }) => brief.includes(question))!);
  }
  return `CHOICE: ${asked.get(session)!.picks[models.get(session)!]}\nWHY: A reason the page does not show.`;
}

function director(): string {
  const now = toAsk;
  toAsk = undefined;
  if (!now) return HEARD;
  const { question, choices } = now;
  const action = { do: "council", question, choices, leaning: 1, why: "I am not sure.", issues: [{ repo: REPO, issue: ISSUE }], runs: [] };
  return `I asked the council.\n\n\`\`\`actions\n${JSON.stringify([action])}\n\`\`\``;
}

function played(github: FakeGithub): Played {
  github.addIssue(REPO, ISSUE, "Raise the seeded funding", "## Outcome\n\nRaise it.\n", OWNER);
  return {
    agent: async (turn) => {
      if (turn.tools !== SEATS) throw new Error(`no part for ${turn.branch}`);
      return existsSync(path.join(turn.cwd, "conversation.md")) ? director() : member(turn);
    },
    review: () => Promise.reject(new Error("no review was asked for")),
  };
}

const past = (page: Page) => page.getByRole("region", { name: "Past votes" });

const entries = (page: Page) =>
  past(page)
    .getByRole("article")
    .evaluateAll((all) => all.map((entry) => [entry.querySelector("h3")?.textContent, ...[...entry.querySelectorAll("li")].map((line) => [...line.children].map((part) => part.textContent))]));

async function ask(page: Page, question: Asked) {
  toAsk = question;
  await page.goto(`${factory.ui}/director`);
  await page.getByRole("textbox", { name: "Message to the Director" }).fill(`Ask the council about #${ISSUE}.`);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  const votes = async () => JSON.stringify(await factory.api("/api/council/votes"));
  await factory.advancing(() => expect.poll(votes, { timeout: 150_000 }).toContain(question.question));
}

async function decisionHeard() {
  const thread = async () => JSON.stringify(await factory.api("/api/director/thread"));
  await factory.advancing(() => expect.poll(thread, { timeout: 150_000 }).toContain(HEARD));
}

test.describe.configure({ mode: "serial" });

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
  const members = Object.keys(SPLIT.picks).map((model) => ({ model, effort: "high" }));
  await factory.api("/api/council/settings", { members, gate: "off" });
});

test.afterAll(async () => factory?.stop());

test("the section is not on the page before the council has voted", async ({ page }) => {
  await page.goto(`${factory.ui}/settings/council`);
  await expect(page.getByTestId("example-vote")).toBeVisible();
  expect(await factory.api("/api/council/votes")).toEqual({ votes: [] });
  await expect(past(page)).toHaveCount(0);
});

test("one unanimous and one split vote are listed, the newer first, and a reload shows the same", async ({ page }) => {
  test.setTimeout(540_000);
  await ask(page, UNANIMOUS);
  await decisionHeard();
  await ask(page, SPLIT);

  await page.goto(`${factory.ui}/settings/council`);
  await expect(past(page)).toBeVisible();
  expect(await entries(page)).toEqual(ENTRIES);
  await expect(past(page)).not.toContainText("A reason the page does not show.");
  const times = await past(page).locator("time").allTextContents();
  for (const time of times) expect(time).toMatch(/^\d{1,2} [A-Z][a-z]{2,3} \d{4}, \d{2}:\d{2}$/);

  await page.reload();
  await expect(past(page)).toBeVisible();
  expect(await entries(page)).toEqual(ENTRIES);
  expect(await past(page).locator("time").allTextContents()).toEqual(times);
});

test("the list reads without sideways scrolling at 390 wide", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`${factory.ui}/settings/council`);
  await expect(past(page)).toBeVisible();
  expect(await entries(page)).toEqual(ENTRIES);
  const wider = await page.evaluate(() => [...document.querySelectorAll("html, main, main *")].filter((part) => part.scrollWidth > part.clientWidth && ["auto", "scroll"].includes(getComputedStyle(part).overflowX)).length);
  expect(wider).toBe(0);
  const box = (await past(page).boundingBox())!;
  expect(box.x).toBeGreaterThanOrEqual(0);
  expect(box.x + box.width).toBeLessThanOrEqual(390);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});
