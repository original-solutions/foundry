import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, type Page, test } from "@playwright/test";
import type { Session, Workspace } from "../src/generated/wire";
import { BUILDER, type FactoryDaemon, type GitHere, OWNER, type Played, type Reviewed, type ReviewStep, startFactory, type Turn } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const ISSUE = 1;
const PR = 101;
const CRITERION = "The change does what the issue says.";
const REVIEW = "<!-- review-gate-v2:comment -->";
const STATE = /<!-- review-gate-v2:state (\S+) -->/;
const READS_ONLY = "Read,Grep,Glob";
const QUESTION = "what did you judge?";
const ENDED: Session["state"][] = ["finished", "failed"];
const HALF_DONE = "The change is half done.";

const sentIn = (prompt: string) => readFileSync(prompt.slice(prompt.lastIndexOf(" ") + 1).trim(), "utf8");

const seen = { builds: [] as string[], receipts: 0, reviews: 0, resumed: [] as Turn[] };

async function build({ cwd, branch, prompt }: Turn, git: GitHere, github: FakeGithub) {
  seen.builds.push(sentIn(prompt));
  const text = `Change ${seen.builds.length} for #${ISSUE}.`;
  appendFileSync(path.join(cwd, "README.md"), `${text}\n`);
  await git("add", "--", "README.md");
  await git("commit", "-q", "-m", text);
  await git("push", "-q", "origin", "HEAD");
  if (!github.pull(REPO, PR)) github.openPull({ repo: REPO, number: PR, issue: ISSUE, head: branch, author: BUILDER });
  return `The change is pushed.\n\nFACTORY-DONE: https://github.com/${REPO}/pull/${PR}`;
}

function judge(cwd: string) {
  seen.receipts += 1;
  const result = seen.receipts === 1 ? `result: fail\nreason: ${HALF_DONE}` : "result: pass";
  mkdirSync(path.join(cwd, ".factory"), { recursive: true });
  writeFileSync(path.join(cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: README.md\n${result}\n`);
  return "The receipt is written.";
}

async function review(github: FakeGithub, { args, state }: ReviewStep, git: GitHere): Promise<Reviewed> {
  const posted = github.commentsOn(REPO, PR).find(({ body }) => body.includes(REVIEW));
  if (args[0] === "pr-state") {
    const kept = STATE.exec(posted?.body ?? "");
    if (!posted || !kept) return { out: "" };
    return { out: JSON.stringify({ ...JSON.parse(Buffer.from(kept[1], "base64").toString("utf8")), comment: github.commentUrl(posted) }) };
  }
  if (args[0] === "review") {
    seen.reviews += 1;
    const head = (await git("rev-parse", "HEAD")).trim();
    const verdict = { status: "done", round: seen.reviews, score: 5, head, counts: { blocker: 0, action: 0, settled: 0 }, findings: [] };
    return { code: 0, files: { "verdict.json": JSON.stringify(verdict) } };
  }
  const body = `${REVIEW}\n<!-- review-gate-v2:state ${Buffer.from(state).toString("base64")} -->`;
  return { out: `${github.commentUrl(github.comment(REPO, PR, args[args.indexOf("--poster") + 1], body))}\n` };
}

const played = (github: FakeGithub): Played => ({
  transcripts: true,
  agent: async (turn, git) => {
    if (turn.args.includes("--resume")) {
      seen.resumed.push(turn);
      return `I judged ${(await git("rev-parse", "HEAD")).trim()}.`;
    }
    if (turn.tools === "Read") return null;
    if (/^fac\/\d+-\d+$/.test(turn.branch)) return build(turn, git, github);
    if (turn.tools === null) return judge(turn.cwd);
    throw new Error(`no answer for a session with ${turn.tools}`);
  },
  review: (step, git) => review(github, step, git),
});

let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": "The first text.\n" }, played);
});

test.afterAll(async () => {
  await factory?.stop();
});

async function records<T>(kind: string): Promise<T[]> {
  const { records } = (await factory.api("/api/state")) as { records: { kind: string; deleted: boolean; body: T }[] };
  return records.filter((record) => record.kind === kind && !record.deleted).map(({ body }) => body);
}

async function archived(part: string, which: 0 | -1): Promise<Session> {
  let found: Session | undefined;
  await expect
    .poll(
      async () => {
        const places = new Set((await records<Workspace>("workspace")).map(({ id }) => id));
        const all = await records<Session>("session");
        const seats = all.filter(({ gate }) => gate?.part === part).sort((one, other) => one.gate!.k - other.gate!.k);
        const seat = seats.at(which);
        found = seat && !places.has(seat.workspace) && ENDED.includes(seat.state) && seat.conversation ? seat : undefined;
        return found ? "archived" : all.map(({ workspace, state, conversation, gate }) => ({ state, conversation, gate, archived: !places.has(workspace) }));
      },
      { timeout: 60_000 },
    )
    .toBe("archived");
  return found!;
}

const asked = (page: Page, terminal: string, answer: string) =>
  page.evaluate(
    ({ url, question, answer }) =>
      new Promise<string>((resolve, reject) => {
        let screen = "";
        const bytes = new TextDecoder();
        const socket = new WebSocket(url);
        socket.binaryType = "arraybuffer";
        const late = setTimeout(() => reject(new Error(`no answer in ${screen}`)), 60_000);
        socket.onopen = () => socket.send(new TextEncoder().encode(`${question}\r`));
        socket.onclose = () => reject(new Error(`the terminal closed after ${screen}`));
        socket.onmessage = ({ data }) => {
          screen += typeof data === "string" ? "" : bytes.decode(data as ArrayBuffer, { stream: true });
          if (!screen.includes(answer)) return;
          clearTimeout(late);
          resolve(screen);
        };
      }),
    { url: `${factory.ui.replace(/^http/, "ws")}/api/terminals/${terminal}`, question: QUESTION, answer },
  );

async function resumes(page: Page, settled: Session) {
  const { terminal } = (await factory.api(`/api/sessions/${settled.id}/unsettle`, {})) as { terminal: string };
  const open = async () => (await records<Session>("session")).find((session) => session.terminal === terminal);
  await expect.poll(async () => (await open())?.state).toBe("idle");
  expect(await asked(page, terminal, settled.gate!.head)).toContain(`I judged ${settled.gate!.head}.`);
  const session = (await open())!;
  expect(session.gate).toEqual(settled.gate);
  expect(session.conversation).toBe(settled.conversation);
  expect(session.run).toBeUndefined();
  expect((await records<Workspace>("workspace")).find(({ id }) => id === session.workspace)?.name).toBe(`gate #${ISSUE} · 1-${settled.gate!.k}`);
  const turn = seen.resumed.at(-1)!;
  expect(turn.prompt).toBe(QUESTION);
  expect(turn.tools).toBe(READS_ONLY);
  expect(turn.github).toBe(false);
  expect(turn.args[turn.args.indexOf("--resume") + 1]).toBe(settled.conversation);
  return terminal;
}

test("the sessions of a run's two gates answer after the gates ended, and the run stays as it was", async ({ page }) => {
  test.setTimeout(480_000);
  const { github } = factory;
  github.addIssue(REPO, ISSUE, "A change judged twice", `## Outcome\n\nA change.\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
  github.label(REPO, ISSUE, "factory:ready", OWNER);
  await factory.advancing(() => expect.poll(() => github.labels(REPO, ISSUE), { timeout: 150_000 }).toContain("factory:pr-open"));
  expect(seen.builds).toHaveLength(2);
  expect(seen.builds[1]).toContain("The acceptance receipt failed");
  expect(seen.builds[1]).toContain(HALF_DONE);

  const criteria = await factory.advancing(() => archived("criteria", 0));
  const reviewed = await factory.advancing(() => archived("review", -1));
  expect(criteria.gate!.k).toBeLessThan(reviewed.gate!.k);
  expect(criteria.gate!.head).not.toBe(reviewed.gate!.head);
  expect(criteria.conversation).not.toBe(reviewed.conversation);

  const before = { ...seen, builds: seen.builds.length, labels: github.labels(REPO, ISSUE), comments: github.commentsOn(REPO, PR).length };
  await page.goto(factory.ui);
  const terminals = [await resumes(page, criteria), await resumes(page, reviewed)];

  await factory.twoPasses(REPO);
  const open = (await records<Session>("session")).filter(({ terminal, state }) => terminals.includes(terminal) && state === "idle");
  expect(open).toHaveLength(2);
  expect(seen.builds).toHaveLength(before.builds);
  expect(seen.receipts).toBe(before.receipts);
  expect(seen.reviews).toBe(before.reviews);
  expect(github.labels(REPO, ISSUE)).toEqual(before.labels);
  expect(github.commentsOn(REPO, PR)).toHaveLength(before.comments);
  expect(github.unknown).toEqual([]);
});
