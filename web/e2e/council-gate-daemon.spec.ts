import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import { BUILDER, type FactoryDaemon, type GitHere, OWNER, type Played, type Reviewed, type ReviewStep, startFactory, type Turn } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const CRITERION = "The change does what the issue says.";
const REVIEW = "<!-- review-gate-v2:comment -->";
const STATE = /<!-- review-gate-v2:state (\S+) -->/;
const SHADOW = "<!-- foundry-council-shadow ";
const FOUND = "The change drops the last line of the file.";
const TWO_PASSES = 25_000;

interface Asked {
  issue: number;
  pr: number;
  title: string;
  builds: number;
  reviews: number;
  seats: number;
}

const asked = (issue: number, title: string): Asked => ({ issue, pr: issue + 100, title, builds: 0, reviews: 0, seats: 0 });
const advised = asked(1, "A change while the council advises");
const alone = asked(2, "A change while the council is off");
const all = [advised, alone];

const subject = ({ issue }: Asked) => `The change for #${issue}.`;
const ofPull = (github: FakeGithub, { pr }: Asked, holds: string) => github.commentsOn(REPO, pr).filter(({ body }) => body.includes(holds));

const VERDICT = ["COUNCIL-READY: no", "WIN: low", "RISK: high", `FINDING: new | README.md:1 | ${FOUND}`, "STILL-OPEN: none"].join("\n");

async function build(github: FakeGithub, run: Asked, { cwd, branch }: Turn, git: GitHere) {
  run.builds += 1;
  const url = `https://github.com/${REPO}/pull/${run.pr}`;
  if (!github.pull(REPO, run.pr)) {
    appendFileSync(path.join(cwd, "README.md"), `${subject(run)}\n`);
    await git("add", "--", "README.md");
    await git("commit", "-q", "-m", subject(run));
    await git("push", "-q", "origin", "HEAD");
    github.openPull({ repo: REPO, number: run.pr, issue: run.issue, head: branch, author: BUILDER });
  }
  return `The pull request is open.\n\nFACTORY-DONE: ${url}`;
}

async function review(github: FakeGithub, { args, state }: ReviewStep, git: GitHere): Promise<Reviewed> {
  const after = (flag: string) => args[args.indexOf(flag) + 1];
  const run = all.find(({ pr }) => String(pr) === after("--pr"))!;
  const [posted] = ofPull(github, run, REVIEW);
  if (args[0] === "pr-state") {
    const kept = STATE.exec(posted?.body ?? "");
    if (!kept) return { out: "" };
    return { out: JSON.stringify({ ...JSON.parse(Buffer.from(kept[1], "base64").toString("utf8")), comment: github.commentUrl(posted) }) };
  }
  if (args[0] === "review") {
    run.reviews += 1;
    const head = (await git("rev-parse", "HEAD")).trim();
    const verdict = { status: "done", round: run.reviews, score: 5, head, counts: { blocker: 0, action: 0, settled: 0 }, findings: [] };
    return { code: 0, files: { "verdict.json": JSON.stringify(verdict) } };
  }
  const body = `${REVIEW}\n<!-- review-gate-v2:state ${Buffer.from(state).toString("base64")} -->`;
  return { out: `${github.commentUrl(github.comment(REPO, run.pr, after("--poster"), body))}\n` };
}

const played = (github: FakeGithub): Played => ({
  agent: async (turn, git) => {
    const { tools, branch, cwd } = turn;
    if (tools === "Read") return null;
    if (tools !== null) {
      const read = await git("log", "--format=%s", "-5");
      const run = all.find((at) => read.includes(subject(at)));
      if (!run) throw new Error(`no pull request for the seat that reads ${read}`);
      run.seats += 1;
      return `The seat read the change.\n\n${VERDICT}`;
    }
    const issue = /^fac\/(\d+)-\d+$/.exec(branch)?.[1];
    if (issue !== undefined) return build(github, all.find((at) => String(at.issue) === issue)!, turn, git);
    mkdirSync(path.join(cwd, ".factory"), { recursive: true });
    writeFileSync(path.join(cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: README.md\nresult: pass\n`);
    return "The receipt is written.";
  },
  review: (step, git) => review(github, step, git),
});

let factory: FactoryDaemon;

test.describe.configure({ mode: "serial" });

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
});

test.afterAll(async () => {
  await factory?.stop();
});

async function reviewed(run: Asked) {
  const { github } = factory;
  github.addIssue(REPO, run.issue, run.title, `## Outcome\n\n${run.title}\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
  github.label(REPO, run.issue, "factory:ready", OWNER);
  await expect.poll(() => github.labels(REPO, run.issue), { timeout: 150_000 }).toContain("factory:pr-open");
}

function onlyReviewGateDecided(run: Asked) {
  const { github } = factory;
  expect(github.labels(REPO, run.issue)).toContain("factory:pr-open");
  expect(github.pull(REPO, run.pr)?.draft).toBe(false);
  expect(ofPull(github, run, REVIEW)).toHaveLength(1);
  expect(run.reviews).toBe(1);
  expect(run.builds).toBe(1);
}

test("a council that advises comments on a pull request and blocks nothing", async () => {
  await factory.api("/api/council/settings", {
    seats: [{ lens: "correctness", model: "opus", effort: "high" }],
    members: [
      { model: "opus", effort: "high" },
      { model: "sonnet", effort: "high" },
    ],
    gate: "advises",
  });
  await reviewed(advised);
  await expect.poll(() => ofPull(factory.github, advised, SHADOW), { timeout: 120_000 }).toHaveLength(1);
  const [comment] = ofPull(factory.github, advised, SHADOW);
  expect(comment.body).toContain("Shadow council: decides nothing");
  expect(comment.body).toContain(FOUND);
  expect(advised.seats).toBeGreaterThan(0);
  await new Promise((done) => setTimeout(done, TWO_PASSES));
  onlyReviewGateDecided(advised);
});

test("a council that is off leaves the pull request to review-gate", async () => {
  await factory.api("/api/council/settings", { gate: "off" });
  await reviewed(alone);
  await new Promise((done) => setTimeout(done, TWO_PASSES));
  onlyReviewGateDecided(alone);
  expect(alone.seats).toBe(0);
  expect(ofPull(factory.github, alone, SHADOW)).toEqual([]);
  expect(factory.github.unknown).toEqual([]);
});
