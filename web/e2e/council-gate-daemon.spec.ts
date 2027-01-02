import { appendFileSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, test } from "@playwright/test";
import { PER_PASS } from "./factory-clock";
import { BUILDER, type FactoryDaemon, type GitHere, OWNER, type Played, type Reviewed, type ReviewStep, type Started, startFactory, type Turn, TWO_PASSES_WITHIN } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";
import type { FactoryOverview } from "../src/generated/rest";

const REPO = "original-solutions/foundry";
const CRITERION = "The change does what the issue says.";
const REVIEW = "<!-- review-gate-v2:comment -->";
const STATE = /<!-- review-gate-v2:state (\S+) -->/;
const SHADOW = "<!-- foundry-council-shadow ";
const REVIEWED_WITHIN = 150_000;
const SHADOW_WITHIN = 120_000;
const SET_UP_WITHIN = 300_000;
const FOUND = "The change drops the last line of the file.";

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

test.describe.configure({ mode: "serial", timeout: REVIEWED_WITHIN + SHADOW_WITHIN + TWO_PASSES_WITHIN + 60_000 });

test.beforeAll(async () => {
  test.setTimeout(SET_UP_WITHIN);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
});

test.afterAll(async () => {
  await factory?.stop();
});

async function reviewed(run: Asked) {
  const { github } = factory;
  github.addIssue(REPO, run.issue, run.title, `## Outcome\n\n${run.title}\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
  github.label(REPO, run.issue, "factory:ready", OWNER);
  await factory.advancing(() => expect.poll(() => github.labels(REPO, run.issue), { timeout: REVIEWED_WITHIN }).toContain("factory:pr-open"));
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
  await factory.advancing(() => expect.poll(() => ofPull(factory.github, advised, SHADOW), { timeout: SHADOW_WITHIN }).toHaveLength(1));
  const [comment] = ofPull(factory.github, advised, SHADOW);
  expect(comment.body).toContain("Shadow council: decides nothing");
  expect(comment.body).toContain(FOUND);
  const { seats } = advised;
  expect(seats).toBeGreaterThan(0);
  await factory.twoPasses(REPO);
  onlyReviewGateDecided(advised);
  expect(advised.seats).toBe(seats);
  expect(ofPull(factory.github, advised, SHADOW)).toHaveLength(1);
});

test("a council that is off leaves the pull request to review-gate", async () => {
  await factory.api("/api/council/settings", { gate: "off" });
  await reviewed(alone);
  await factory.twoPasses(REPO);
  onlyReviewGateDecided(alone);
  expect(alone.seats).toBe(0);
  expect(ofPull(factory.github, alone, SHADOW)).toEqual([]);
  expect(factory.github.unknown).toEqual([]);
});

test("a shadow review that the daemon starts one pass late is caught, with its seat and its comment", async () => {
  await factory.twoPasses(REPO, async () => {
    expect(alone.seats).toBe(0);
    await factory.api("/api/council/settings", { gate: "advises" });
  });
  expect(alone.seats).toBeGreaterThan(0);
  expect(ofPull(factory.github, alone, SHADOW)).toHaveLength(1);
  onlyReviewGateDecided(alone);
  await factory.api("/api/council/settings", { gate: "off" });
});

test("a second build that the daemon starts one pass late is caught, after the daemon starts again", async () => {
  const { github } = factory;
  await factory.restart();
  let late = 0;
  await factory.twoPasses(REPO, () => {
    late += 1;
    onlyReviewGateDecided(alone);
    github.label(REPO, alone.issue, "factory:pr-open", OWNER, false);
    void github.answer(["issue", "edit", String(alone.issue), "--repo", REPO, "--remove-assignee", BUILDER], "");
    github.label(REPO, alone.issue, "factory:ready", OWNER);
  });
  expect(late).toBe(1);
  expect(alone.builds).toBe(2);
  expect(() => onlyReviewGateDecided(alone)).toThrow();
});

test("a factory whose clock is left alone goes on in real time, whatever another one does", async () => {
  test.setTimeout(SET_UP_WITHIN + TWO_PASSES_WITHIN + 120_000);
  const other = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
  try {
    const passes = async () => {
      const { projects } = (await other.api("/api/factory")) as FactoryOverview;
      return projects[0].status?.holds ? projects[0].status.pass : 0;
    };
    await expect.poll(passes).toBeGreaterThan(0);
    const before = await passes();
    const began = performance.now();
    await factory.twoPasses(REPO);
    await expect.poll(passes).toBeGreaterThan(before);
    expect((await passes()) - before).toBeLessThanOrEqual(Math.ceil((performance.now() - began) / (PER_PASS * 1000)));
    expect(other.clock.ahead).toBe(0);
  } finally {
    await other.stop();
  }
});

test("a setup that fails leaves nothing behind, before and after its daemon starts", async () => {
  const temp = mkdtempSync(path.join(process.platform === "darwin" ? "/tmp" : tmpdir(), "fds"));
  const began: Started[] = [];
  const watched = { temp, started: (what: Started) => void began.push(what) };
  const refused = (port: number) =>
    new Promise<string>((resolve) => {
      const socket = connect(port, "127.0.0.1", () => {
        socket.destroy();
        resolve("connected");
      });
      socket.on("error", (error: NodeJS.ErrnoException) => resolve(error.code ?? error.message));
    });
  try {
    const unplayed = startFactory(
      [REPO],
      {},
      () => {
        throw new Error("this part cannot be played");
      },
      watched,
    );
    await expect(unplayed).rejects.toThrow("this part cannot be played");
    expect(began).toEqual([]);
    expect(readdirSync(temp)).toEqual([]);

    await expect(startFactory([`original-solutions/${"a".repeat(101)}`], {}, played, watched)).rejects.toThrow("/api/projects answered");
    expect(began).toEqual([{ port: expect.any(Number) }, { port: expect.any(Number), pid: expect.any(Number) }]);
    const [server, daemon] = began;
    expect(() => process.kill(daemon.pid!, 0)).toThrow("ESRCH");
    expect(await Promise.all([server, daemon].map(({ port }) => refused(port)))).toEqual(["ECONNREFUSED", "ECONNREFUSED"]);
    expect(readdirSync(temp)).toEqual([]);
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
});
