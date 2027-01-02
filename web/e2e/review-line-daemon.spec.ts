import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import type { AnyRecord } from "../src/generated/wire";
import { BUILDER, type FactoryDaemon, type GitHere, OWNER, type Played, startFactory, type Turn } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const ISSUE = 1;
const PR = 101;
const TITLE = "A second text";
const CRITERION = "The change does what the issue says.";
const WRONG = "The second text drops the total.";
const FOUND = { title: WRONG, scenario: "A reader of README.md never sees the total.", severity: "action", fix: "Keep the total in the second text.", sites: ["README.md:2"], evidence: WRONG };
const QUESTION = "Which line drops the total?";
const REPLY = "Line 2 of README.md drops it.";

let factory: FactoryDaemon;
let answerSecurity = () => {};
const securityMayAnswer = new Promise<void>((done) => {
  answerSecurity = done;
});
const asked: string[] = [];
const replied: { tools: string | null }[] = [];

async function build(github: FakeGithub, { cwd, branch }: Turn, git: GitHere) {
  if (github.pull(REPO, PR) !== undefined) return null;
  writeFileSync(path.join(cwd, "README.md"), `The first text.\n${WRONG}\n`);
  await git("add", "--", "README.md");
  await git("commit", "-q", "-m", "The second text is added.");
  await git("push", "-q", "origin", "HEAD");
  github.openPull({ repo: REPO, number: PR, issue: ISSUE, head: branch, author: BUILDER });
  return `The pull request is open.\n\nFACTORY-DONE: https://github.com/${REPO}/pull/${PR}`;
}

function newFindings(body: string): { id: string }[] {
  const held = /<new-findings-([0-9a-f]+)>\s*([\s\S]*?)\s*<\/new-findings-\1>/.exec(body);
  return held ? (JSON.parse(held[2]) as { id: string }[]) : [];
}

async function seat({ prompt }: Turn) {
  const named = / is in (.+?)\. Read that file/.exec(prompt)?.[1];
  if (!named) throw new Error(`a seat was not told where its task is: ${prompt}`);
  const body = readFileSync(named.replace(/^['"`]|['"`]$/g, ""), "utf8");
  const name = /^# (.+)$/m.exec(body)?.[1] ?? "";
  const mark = /<answer-([0-9a-f]+)>/.exec(body)?.[1];
  asked.push(name);
  if (name === "Security") await securityMayAnswer;
  const answer =
    name === "The checker"
      ? { keep: newFindings(body).map(({ id }) => ({ from: [id], ...FOUND, quote: "", at: "" })), drop: [], open: [] }
      : { findings: name === "Security" ? [{ ...FOUND, ruled_out: "Nothing else prints the total." }] : [] };
  return `<answer-${mark}>\n${JSON.stringify(answer)}\n</answer-${mark}>`;
}

const played = (github: FakeGithub): Played => ({
  agent: async (turn, git) => {
    if (turn.prompt === QUESTION) {
      replied.push({ tools: turn.tools });
      return REPLY;
    }
    if (turn.tools !== null) return seat(turn);
    if (/^fac\/\d+-\d+$/.test(turn.branch)) return build(github, turn, git);
    mkdirSync(path.join(turn.cwd, ".factory"), { recursive: true });
    writeFileSync(path.join(turn.cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: README.md\nresult: pass\n`);
    return "The receipt is written.";
  },
  review: async () => {
    throw new Error("the Python program ran with the built-in review on");
  },
});

async function security() {
  const { records } = (await factory.api("/api/state")) as { records: AnyRecord[] };
  return records.flatMap((record) => (record.kind === "session" && !record.deleted && record.body.review?.persona === "security" ? [record.body] : []));
}

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
});

test.afterAll(async () => {
  answerSecurity();
  await factory?.stop();
});

test("a review's line opens to its personas, each a terminal to open while it works and to resume after", async ({ page }) => {
  test.setTimeout(480_000);
  const { github } = factory;
  await factory.api("/api/review-gate/settings", { built_in: true });
  github.addIssue(REPO, ISSUE, TITLE, `## Outcome\n\n${TITLE}\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
  github.label(REPO, ISSUE, "factory:ready", OWNER);
  await factory.advancing(() => expect.poll(() => asked, { timeout: 200_000 }).toContain("Security"));
  const [working] = await security();

  await page.setViewportSize({ width: 1440, height: 1200 });
  await page.goto(`${factory.ui}/`);
  const line = page.getByRole("article", { name: TITLE, exact: true }).locator("button[data-review]");
  await expect(line).toHaveText("Review · round 1 · no findings yet");
  await line.click();
  const panel = page.getByRole("complementary", { name: `Peek at ${TITLE}` }).getByRole("region", { name: "Review", exact: true });
  const row = panel.getByRole("list", { name: "Review sessions" }).locator(":scope > li").filter({ hasText: "Security" });
  const opener = row.locator("button[aria-expanded]");
  await expect(opener).toContainText("Working");
  await opener.click();
  await expect(opener).toHaveAttribute("aria-expanded", "true");
  await expect(row.locator(".xterm-rows")).toContainText("PROMPT=");

  answerSecurity();
  await factory.advancing(() => expect(panel.locator("button").first()).toContainText("Review · round 1 · 1 finding", { timeout: 200_000 }));
  await expect(line).toHaveText("Review · round 1 · 1 finding");
  await expect(panel.locator("button").first()).toContainText("4/5");
  await expect(opener).toContainText("1 finding");

  const resume = row.getByRole("button", { name: "Resume", exact: true });
  await expect(resume).toHaveCount(1);
  await resume.click();
  await expect(page).toHaveURL(/\/terminals\/[0-9a-f-]+$/);
  const resumed = page.url().split("/").at(-1)!;
  expect(resumed).not.toBe(working.terminal);
  const pane = page.getByTestId(`pane-${resumed}`);
  await expect.poll(async () => (await security()).find(({ terminal }) => terminal === resumed)?.state).toBe("idle");
  await pane.locator(".xterm").click();
  await page.keyboard.type(QUESTION);
  await page.keyboard.press("Enter");
  await expect(pane.locator(".xterm-rows")).toContainText(REPLY);
  expect(replied).toEqual([{ tools: "Read,Grep,Glob" }]);
  expect((await security()).find(({ terminal }) => terminal === resumed)).toMatchObject({ resumed_from: working.id, conversation: working.conversation });
  expect(github.unknown).toEqual([]);
});
