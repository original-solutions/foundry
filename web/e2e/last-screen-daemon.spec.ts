import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, type Locator, type Page, test } from "@playwright/test";
import { BUILDER, type FactoryDaemon, type GitHere, OWNER, type Played, startFactory } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const CRITERION = "The change does what the issue says.";
const COMMENT = "<!-- review-gate-v2:comment -->";
const PEEKED = 31;
const PAGED = 32;
const ISSUES = [PEEKED, PAGED];
const titleOf = (issue: number) => `Issue ${issue}`;
const lastLine = (issue: number) => `The gate of ${issue} passed, and this is its last line.`;

const waiting = new Map<number, () => void>();

function played(github: FakeGithub): Played {
  github.checksPass = true;
  for (const issue of ISSUES) {
    github.addIssue(REPO, issue, titleOf(issue), `## Outcome\n\nIt works.\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
    github.label(REPO, issue, "factory:ready", OWNER);
  }

  const build = async (issue: number, branch: string, cwd: string, git: GitHere) => {
    const file = `issue-${issue}.md`;
    appendFileSync(path.join(cwd, file), "The change.\n");
    await git("add", "--", file);
    await git("commit", "-q", "-m", `issue ${issue}`);
    await git("push", "-q", "origin", "HEAD");
    github.openPull({ repo: REPO, number: issue + 100, issue, head: branch, author: BUILDER });
    return `The pull request is open.\n\nFACTORY-DONE: https://github.com/${REPO}/pull/${issue + 100}`;
  };

  return {
    agent: async ({ tools, branch, cwd }, git) => {
      if (tools !== null) return null;
      const building = /^fac\/(\d+)-\d+$/.exec(branch)?.[1];
      if (building !== undefined) return build(Number(building), branch, cwd, git);
      const subjects = await git("log", "--format=%s", "-5");
      const gated = /^issue (\d+)$/m.exec(subjects)?.[1];
      if (gated === undefined) throw new Error(`no answer for ${branch} in ${cwd}, which reads ${subjects}`);
      const issue = Number(gated);
      await new Promise<void>((resolve) => waiting.set(issue, resolve));
      mkdirSync(path.join(cwd, ".factory"), { recursive: true });
      writeFileSync(path.join(cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: README.md\nresult: pass\n`);
      return lastLine(issue);
    },
    review: async ({ args, state }, git) => {
      const after = (flag: string) => args[args.indexOf(flag) + 1];
      const number = Number(after("--pr"));
      if (args[0] === "pr-state") return { out: "" };
      if (args[0] === "review") {
        const head = (await git("rev-parse", "HEAD")).trim();
        const verdict = { status: "done", round: 1, score: 5, head, counts: { blocker: 0, action: 0, settled: 0 }, findings: [] };
        return { code: 0, files: { "verdict.json": JSON.stringify(verdict) } };
      }
      const body = `${COMMENT}\n<!-- review-gate-v2:state ${Buffer.from(state).toString("base64")} -->`;
      return { out: `${github.commentUrl(github.comment(REPO, number, after("--poster"), body))}\n` };
    },
  };
}

interface Kept {
  kind: string;
  deleted: boolean;
  body: { id: string; workspace: string; name?: string; terminal?: string; agent?: string };
}

let factory: FactoryDaemon;

const records = async () => ((await factory.api("/api/state")) as { records: Kept[] }).records;

async function atWork(issue: number) {
  try {
    await expect.poll(() => waiting.has(issue), { timeout: 200_000 }).toBe(true);
  } catch {
    const seen = (await records()).map(({ kind, deleted, body }) => JSON.stringify({ kind, deleted, body }));
    throw new Error([`no gate session of ${issue} at work`, ...factory.github.unknown, ...seen, ...factory.log().split("\n").slice(-60)].join("\n"));
  }
}

async function gateOf(issue: number): Promise<{ workspace: string; terminal: string }> {
  await atWork(issue);
  const all = (await records()).filter(({ deleted }) => !deleted);
  const workspace = all.find(({ kind, body }) => kind === "workspace" && new RegExp(`^fac/${issue}-\\d+-g\\d+$`).test(body.name ?? ""))!;
  const session = all.find(({ kind, body }) => kind === "session" && body.workspace === workspace.body.id)!;
  return { workspace: workspace.body.id, terminal: session.body.terminal! };
}

const live = async (kind: string, id: string) => (await records()).some((record) => record.kind === kind && record.body.id === id && !record.deleted);

async function endsUnderTheReader(page: Page, screen: Locator, issue: number, gate: { workspace: string; terminal: string }) {
  await expect(screen.locator(".xterm-rows")).toContainText("PROMPT=");
  await expect(screen.getByTestId("kept-bar")).toHaveCount(0);
  const sockets: string[] = [];
  page.on("websocket", (socket) => sockets.push(socket.url()));

  waiting.get(issue)!();

  await expect.poll(() => live("workspace", gate.workspace), { timeout: 60_000 }).toBe(false);
  await expect.poll(() => live("terminal", gate.terminal)).toBe(false);
  await expect(screen.getByTestId("kept-bar")).toContainText("Ended. You can resume it until ");
  await expect(screen.getByRole("button", { name: "Resume" })).toHaveCount(1);
  await expect(screen.locator(".xterm-rows")).toContainText(lastLine(issue));
  await expect.poll(() => factory.github.labels(REPO, issue), { timeout: 120_000 }).toContain("factory:pr-open");
  await page.waitForTimeout(3_000);
  await expect(screen.locator(".xterm-rows")).toContainText(lastLine(issue));
  expect(sockets.filter((url) => url.includes(gate.terminal))).toEqual([]);
}

test.use({ viewport: { width: 1440, height: 1000 } });

test.describe.configure({ timeout: 480_000 });

test.beforeAll(async () => {
  test.setTimeout(240_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
});

test.afterAll(async () => {
  await factory?.stop();
});

test("the peek keeps the last screen of a gate session that finishes while it is read", async ({ page }) => {
  const gate = await gateOf(PEEKED);
  await page.goto(`${factory.ui}/`);
  await page.getByRole("article", { name: titleOf(PEEKED), exact: true }).getByRole("heading", { name: titleOf(PEEKED) }).click();
  const peek = page.getByRole("complementary", { name: `Peek at ${titleOf(PEEKED)}` });
  const row = peek.locator("button[aria-expanded]").filter({ hasText: /gate/i });
  if ((await row.getAttribute("aria-expanded")) === "false") await row.click();
  await endsUnderTheReader(page, peek, PEEKED, gate);
  await expect(peek.locator('button[aria-expanded="true"]')).toHaveCount(1);
  await expect(row).toHaveAttribute("aria-expanded", "true");
  await page.screenshot({ path: "test-results/last-screen-peek.png" });

  await page.reload();
  await page.getByRole("article", { name: titleOf(PEEKED), exact: true }).getByRole("heading", { name: titleOf(PEEKED) }).click();
  await expect(peek).toBeVisible();
  await expect(peek.getByText(lastLine(PEEKED))).toHaveCount(0);
});

test("the terminal page keeps the last screen of a gate session that finishes while it is read", async ({ page }) => {
  const gate = await gateOf(PAGED);
  await page.goto(`${factory.ui}/terminals/${gate.terminal}`);
  await endsUnderTheReader(page, page.getByTestId(`pane-${gate.terminal}`), PAGED, gate);
  expect(page.url()).toContain(gate.terminal);
  await page.screenshot({ path: "test-results/last-screen-page.png" });

  await page.reload();
  await expect(page.getByText(lastLine(PAGED))).toHaveCount(0);
});
