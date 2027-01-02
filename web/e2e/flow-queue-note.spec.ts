import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import { BUILDER, DIRECTOR, type FactoryDaemon, type GitHere, OWNER, type Played, startFactory } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const CRITERION = "The change does what the issue says.";
const COMMENT = "<!-- review-gate-v2:comment -->";
const ISSUES = [21, 22, 23];
const pullOf = (issue: number) => issue + 100;
const PULLS = ISSUES.map(pullOf);
const LAST = 123;
const FIRST_ORDER = PULLS;
const NOTED_ORDER = [LAST, 121, 122];
const NOTE = `Merge #${LAST} first, it unblocks the release.`;
const MESSAGE = `Ask the merge queue to take #${LAST} first`;
const ANSWER = `#${LAST} goes first now.`;
const ACT = JSON.stringify([{ do: "queue_note", repo: REPO, note: NOTE }]);
const REPLY = `I am passing that on.\n\n\`\`\`actions\n${ACT}\n\`\`\``;

const requests: string[] = [];

const order = (pulls: number[]) => [`ORDER: ${pulls.join(" ")}`, ...pulls.map((pull) => `WHY ${pull}: it is ready.`)].join("\n");

function played(github: FakeGithub): Played {
  github.checksPass = true;
  for (const issue of ISSUES) {
    github.addIssue(REPO, issue, `Issue ${issue}`, `## Outcome\n\nIt works.\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
    github.label(REPO, issue, "factory:ready", OWNER);
  }

  const build = async (issue: number, branch: string, cwd: string, git: GitHere) => {
    const file = `issue-${issue}.md`;
    appendFileSync(path.join(cwd, file), "The change.\n");
    await git("add", "--", file);
    await git("commit", "-q", "-m", `issue ${issue}`);
    await git("push", "-q", "origin", "HEAD");
    github.openPull({ repo: REPO, number: pullOf(issue), issue, head: branch, author: BUILDER });
    return `The pull request is open.\n\nFACTORY-DONE: https://github.com/${REPO}/pull/${pullOf(issue)}`;
  };

  return {
    agent: async ({ tools, branch, cwd }, git) => {
      if (tools === "Read") return null;
      if (tools !== null) {
        if (existsSync(path.join(cwd, "conversation.md"))) return REPLY;
        const body = readFileSync(path.join(cwd, ".factory/release-manager-body.md"), "utf8");
        requests.push(body);
        return body.includes("## Note") ? `${order(NOTED_ORDER)}\nNOTE: ${ANSWER}` : order(FIRST_ORDER);
      }
      const issue = /^fac\/(\d+)-\d+$/.exec(branch)?.[1];
      if (issue !== undefined) return build(Number(issue), branch, cwd, git);
      mkdirSync(path.join(cwd, ".factory"), { recursive: true });
      writeFileSync(path.join(cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: README.md\nresult: pass\n`);
      return "The receipt is written.";
    },
    review: async ({ args, state }, git) => {
      const after = (flag: string) => args[args.indexOf(flag) + 1];
      const number = Number(after("--pr"));
      const posted = github.commentsOn(REPO, number).find(({ body }) => body.startsWith(COMMENT));
      if (args[0] === "pr-state") {
        const kept = /state (\S+) -->/.exec(posted?.body ?? "");
        return { out: kept ? JSON.stringify({ ...JSON.parse(Buffer.from(kept[1], "base64").toString("utf8")), comment: github.commentUrl(posted!) }) : "" };
      }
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

interface Queued {
  run: string;
  queue?: { state: string; place?: number };
}

let factory: FactoryDaemon;

async function queued(): Promise<string> {
  const { projects } = (await factory.api("/api/factory")) as { projects: { status: { runs: Queued[] } | null }[] };
  const waiting = projects[0].status?.runs.filter(({ queue }) => queue?.place !== undefined) ?? [];
  const pulls = waiting.sort((a, b) => a.queue!.place! - b.queue!.place!).map(({ run }) => pullOf(Number(run.split("__")[2])));
  return pulls.join(" ");
}

const seen = async () => {
  const { projects } = (await factory.api("/api/factory")) as { projects: { status: { runs: Queued[] } | null }[] };
  return JSON.stringify({ requests: requests.length, runs: projects[0].status?.runs, unknown: [...new Set(factory.github.unknown)] }, null, 1);
};

test.describe.configure({ mode: "serial" });

test.beforeAll(async () => {
  test.setTimeout(420_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
  const { projects } = (await factory.api("/api/factory")) as { projects: { id: string }[] };
  await factory.api(`/api/projects/${projects[0].id}/factory`, {
    on: true,
    logins: [BUILDER],
    paused: false,
    priority: "normal",
    arbiter: "",
    director: DIRECTOR,
    machines: [],
    merge_queue: "auto",
  });
  try {
    await factory.advancing(() => expect.poll(queued, { timeout: 300_000 }).toBe(FIRST_ORDER.join(" ")));
  } catch (error) {
    throw new Error(`${error instanceof Error ? error.message : error}\n${await seen()}\n${factory.log().split("\n").slice(-60).join("\n")}`, { cause: error });
  }
});

test.afterAll(async () => {
  await factory?.stop();
});

test("a note asks for one pull request first, the order changes, and the reply shows in the thread", async ({ page }) => {
  await page.goto(`${factory.ui}/director`);
  await page.getByRole("textbox", { name: "Message to the Director" }).fill(MESSAGE);
  await page.getByRole("button", { name: "Send", exact: true }).click();

  const reply = page.getByRole("article", { name: "The Director's reply", exact: true });
  await factory.advancing(() => expect(reply).toBeVisible({ timeout: 90_000 }));
  const line = reply.getByRole("list", { name: "Actions" }).getByRole("listitem");
  await expect(line).toHaveCount(1);
  await expect(line).toContainText(NOTE);
  const before = await seen();
  await factory.advancing(() => expect(line, before).toContainText(`Release Manager: ${ANSWER}`, { timeout: 120_000 }));
  await expect(line).toContainText("Done");

  await factory.advancing(() => expect.poll(queued, { timeout: 60_000 }).toBe(NOTED_ORDER.join(" ")));
  const noted = requests.filter((body) => body.includes("## Note"));
  expect(noted).toHaveLength(1);
  expect(noted[0]).toContain(NOTE);
});

test("the reply stays and the note is not sent again after the daemon starts again", async ({ page }) => {
  await factory.restart();
  await page.goto(`${factory.ui}/director`);
  await expect(page.getByRole("list", { name: "Actions" }).getByRole("listitem")).toContainText(`Release Manager: ${ANSWER}`);
  await factory.advancing(() => expect.poll(queued, { timeout: 60_000 }).toBe(NOTED_ORDER.join(" ")));
  expect(requests.filter((body) => body.includes("## Note"))).toHaveLength(1);
  expect(factory.github.unknown).toEqual([]);
});
