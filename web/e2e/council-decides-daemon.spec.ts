import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, type Page, test } from "@playwright/test";
import { BUILDER, DIRECTOR, type FactoryDaemon, type GitHere, OWNER, type Played, type Reviewed, type ReviewStep, startFactory, type Turn } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const CRITERION = "The change does what the issue says.";
const REVIEW = "<!-- review-gate-v2:comment -->";
const STATE = /<!-- review-gate-v2:state (\S+) -->/;
const COUNCIL = "<!-- foundry-council ";
const QUEUED_WITHIN = 200_000;
const FOUND = "The change drops the last line of the file.";

interface Asked {
  issue: number;
  pr: number;
  title: string;
  prompts: string[];
  reviews: number;
  seats: number;
}

const asked = (issue: number, title: string): Asked => ({ issue, pr: issue + 100, title, prompts: [], reviews: 0, seats: 0 });
const before = asked(1, "A change review-gate passes first");
const after = asked(2, "A change opened once the council decides");
const all = [before, after];

const file = ({ issue }: Asked) => `issue-${issue}.md`;
const subject = (run: Asked) => `The change for #${run.issue}, build ${run.prompts.length}.`;
const ofPull = (github: FakeGithub, { pr }: Asked, holds: string) => github.commentsOn(REPO, pr).filter(({ body }) => body.includes(holds));

const verdict = (finds: boolean) =>
  [`COUNCIL-READY: ${finds ? "no" : "yes"}`, "WIN: high", "RISK: low", ...(finds ? [`FINDING: new | issue-2.md:1 | ${FOUND}`] : []), "STILL-OPEN: none"].join("\n");

const given = (prompt: string) => {
  const message = /(\/\S+\/messages\/[^/\s]+\.md)/.exec(prompt)?.[1];
  return message ? readFileSync(message, "utf8") : prompt;
};

async function build(github: FakeGithub, run: Asked, { cwd, branch, prompt }: Turn, git: GitHere) {
  run.prompts.push(given(prompt));
  appendFileSync(path.join(cwd, file(run)), `${subject(run)}\n`);
  await git("add", "--", file(run));
  await git("commit", "-q", "-m", subject(run));
  await git("push", "-q", "origin", "HEAD");
  if (!github.pull(REPO, run.pr)) github.openPull({ repo: REPO, number: run.pr, issue: run.issue, head: branch, author: BUILDER });
  return `The pull request is open.\n\nFACTORY-DONE: https://github.com/${REPO}/pull/${run.pr}`;
}

async function review(github: FakeGithub, { args, state }: ReviewStep, git: GitHere): Promise<Reviewed> {
  const option = (flag: string) => args[args.indexOf(flag) + 1];
  const run = all.find(({ pr }) => String(pr) === option("--pr"))!;
  const [posted] = ofPull(github, run, REVIEW);
  if (args[0] === "pr-state") {
    const kept = STATE.exec(posted?.body ?? "");
    if (!kept) return { out: "" };
    return { out: JSON.stringify({ ...JSON.parse(Buffer.from(kept[1], "base64").toString("utf8")), comment: github.commentUrl(posted) }) };
  }
  if (args[0] === "review") {
    run.reviews += 1;
    const head = (await git("rev-parse", "HEAD")).trim();
    const passed = { status: "done", round: run.reviews, score: 5, head, counts: { blocker: 0, action: 0, settled: 0 }, findings: [] };
    return { code: 0, files: { "verdict.json": JSON.stringify(passed) } };
  }
  const body = `${REVIEW}\n<!-- review-gate-v2:state ${Buffer.from(state).toString("base64")} -->`;
  return { out: `${github.commentUrl(github.comment(REPO, run.pr, option("--poster"), body))}\n` };
}

const played = (github: FakeGithub): Played => {
  github.checksPass = true;
  return {
    agent: async (turn, git) => {
      const { tools, branch, cwd } = turn;
      if (tools === "Read") return null;
      if (tools !== null) {
        const read = await git("log", "--format=%s", "-5");
        const run = all.find(({ issue }) => read.includes(`The change for #${issue},`));
        if (!run) return null;
        run.seats += 1;
        return `The seat read the change.\n\n${verdict(run === after && run.prompts.length === 1)}`;
      }
      const issue = /^fac\/(\d+)-\d+$/.exec(branch)?.[1];
      if (issue !== undefined) return build(github, all.find((at) => String(at.issue) === issue)!, turn, git);
      mkdirSync(path.join(cwd, ".factory"), { recursive: true });
      writeFileSync(path.join(cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: README.md\nresult: pass\n`);
      return "The receipt is written.";
    },
    review: (step, git) => review(github, step, git),
  };
};

let factory: FactoryDaemon;

test.describe.configure({ mode: "serial", timeout: QUEUED_WITHIN + 60_000 });

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
  const { projects } = (await factory.api("/api/factory")) as { projects: { id: string }[] };
  await factory.api(`/api/projects/${projects[0].id}/factory`, { on: true, logins: [BUILDER], paused: false, priority: "normal", arbiter: "", director: DIRECTOR, machines: [], merge_queue: "auto" });
  await factory.api("/api/council/settings", {
    seats: [{ lens: "correctness", model: "opus", effort: "high" }],
    members: [
      { model: "opus", effort: "high" },
      { model: "sonnet", effort: "high" },
    ],
    gate: "advises",
  });
});

test.afterAll(async () => {
  await factory?.stop();
});

interface Queued {
  run: string;
  queue?: { place?: number };
}

async function places(): Promise<Record<string, number>> {
  const { projects } = (await factory.api("/api/factory")) as { projects: { status: { runs: Queued[] } | null }[] };
  const waiting = projects[0].status?.runs.filter(({ queue }) => queue?.place !== undefined) ?? [];
  return Object.fromEntries(waiting.map(({ run, queue }) => [run.split("__")[2], queue!.place!]));
}

const seen = () => `${JSON.stringify({ all, unknown: [...new Set(factory.github.unknown)] }, null, 1)}\n${factory.log().split("\n").slice(-40).join("\n")}`;

async function reviewed(run: Asked) {
  const { github } = factory;
  github.addIssue(REPO, run.issue, run.title, `## Outcome\n\n${run.title}\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
  github.label(REPO, run.issue, "factory:ready", OWNER);
  await factory.advancing(() => expect.poll(places, { timeout: QUEUED_WITHIN, message: "the pull request joins the queue" }).toHaveProperty(String(run.issue)));
}

const gate = (page: Page) => page.getByRole("radiogroup", { name: "Council Review Gate" });

test("a person makes the council the only gate, and the pull request review-gate passed is named and keeps its place", async ({ page }) => {
  await reviewed(before).catch((error) => {
    throw new Error(`${error}\n${seen()}`);
  });
  expect(before.reviews).toBe(1);
  const held = await places();

  await page.goto(`${factory.ui}/settings/council-gate`);
  await expect(gate(page).getByRole("radio", { name: "Advises" })).toBeChecked();
  await gate(page).getByRole("radio", { name: "Decides" }).click();
  const dialog = page.getByRole("dialog", { name: "Make Council the only gate?" });
  await expect(dialog.getByText("Review Gate stops running on foundry, except on the pull requests that stay with it.")).toBeVisible();
  await expect(dialog.getByRole("list", { name: "Passed by Review Gate on foundry" }).getByRole("link")).toHaveText([`#${before.pr}`]);
  await expect(page.getByText("Council is the only gate")).toHaveCount(0);

  await dialog.getByRole("button", { name: "Let Council decide" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Council is the only gate" })).toContainText("On foundry.");
  await expect(page.getByText("No seat checks shipping risk. foundry can merge without it.")).toBeVisible();
  await expect(gate(page).getByRole("radio", { name: "Advises" })).toBeChecked();
  expect(await places()).toEqual(held);
});

test("then only the council reviews a new pull request, and its finding sends it back", async () => {
  const { github } = factory;
  const held = await places();
  await reviewed(after).catch((error) => {
    throw new Error(`${error}\n${seen()}`);
  });
  expect(after.reviews).toBe(0);
  expect(ofPull(github, after, REVIEW)).toEqual([]);
  expect(after.prompts).toHaveLength(2);
  expect(after.prompts[1]).toContain(FOUND);
  const records = ofPull(github, after, COUNCIL);
  expect(records).toHaveLength(2);
  expect(records[0].body).toContain(FOUND);

  expect(await places()).toMatchObject(held);
  expect(before.reviews).toBe(1);
  expect(before.prompts).toHaveLength(1);
  expect(github.pull(REPO, before.pr)?.draft).toBe(false);
});
