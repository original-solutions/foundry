import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import { BUILDER, type FactoryDaemon, type GitHere, OWNER, type Played, startFactory, TOKENS, type Turn } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPO = "original-solutions/foundry";
const ISSUE = 1;
const PR = 101;
const CRITERION = "The change does what the issue says.";
const REVIEW = "<!-- review-gate-v2:comment -->";
const FIRST = "The first text.";
const WRONG = "The second text drops the total.";
const RIGHT = "The second text keeps the total.";
const FOUND = {
  title: "The second text drops the total",
  scenario: "A reader of README.md never sees the total.",
  severity: "action",
  fix: "Keep the total in the second text.",
  sites: ["README.md:2"],
  evidence: WRONG,
};

interface Seat {
  name: string;
  body: string;
}

const seats: Seat[] = [];
const builds: string[] = [];
let programRuns = 0;

async function outcomes(round: number) {
  const { records } = (await factory.api("/api/state")) as { records: { body: { review?: { round: number; persona: string; outcome?: string } } }[] };
  const ran = records.flatMap(({ body }) => (body.review?.round === round ? [body.review] : []));
  return Object.fromEntries(ran.map(({ persona, outcome }) => [persona, outcome]));
}

const comments = (github: FakeGithub) => github.commentsOn(REPO, PR).filter(({ body }) => body.includes(REVIEW));

async function build(github: FakeGithub, { cwd, branch, prompt }: Turn, git: GitHere) {
  const named = [...prompt.matchAll(/Read (\/\S+)/g)].map(([, file]) => readFileSync(file.replace(/[.,]$/, ""), "utf8"));
  builds.push([prompt, ...named].join("\n"));
  const fixes = github.pull(REPO, PR) !== undefined;
  const text = fixes ? RIGHT : WRONG;
  writeFileSync(path.join(cwd, "README.md"), `${FIRST}\n${text}\n`);
  await git("add", "--", "README.md");
  await git("commit", "-q", "-m", fixes ? "The total is kept." : "The second text is added.");
  await git("push", "-q", "origin", "HEAD");
  if (!fixes) github.openPull({ repo: REPO, number: PR, issue: ISSUE, head: branch, author: BUILDER });
  return `The pull request is open.\n\nFACTORY-DONE: https://github.com/${REPO}/pull/${PR}`;
}

function rows(body: string, block: string): { id: string }[] {
  const held = new RegExp(`<${block}-([0-9a-f]+)>\\s*([\\s\\S]*?)\\s*</${block}-\\1>`).exec(body);
  return held ? JSON.parse(held[2]) : [];
}

function checked(body: string) {
  const keep = rows(body, "new-findings").map(({ id }) => ({ from: [id], ...FOUND, quote: "", at: "" }));
  const open = rows(body, "open-findings").map(({ id }) => ({
    id,
    status: "fixed",
    also: [],
    sites: FOUND.sites,
    why: "",
    quotes: [{ quote: RIGHT, at: "README.md:2", removed: false }],
  }));
  return { keep, drop: [], open };
}

function seat({ cwd, prompt }: Turn) {
  const named = / is in (.+?)\. Read that file/.exec(prompt)?.[1];
  if (!named) throw new Error(`a seat was not told where its task is: ${prompt}`);
  const body = readFileSync(named.replace(/^['"`]|['"`]$/g, ""), "utf8");
  const name = /^# (.+)$/m.exec(body)?.[1] ?? "";
  const mark = /<answer-([0-9a-f]+)>/.exec(body)?.[1];
  seats.push({ name, body: `${prompt}\n${body}` });
  const wrong = readFileSync(path.join(cwd, "README.md"), "utf8").includes(WRONG);
  const found = name === "Security" && wrong ? [{ ...FOUND, ruled_out: "Nothing else prints the total." }] : [];
  const answer = name === "The checker" ? checked(body) : { findings: found };
  return `<answer-${mark}>\n${JSON.stringify(answer)}\n</answer-${mark}>`;
}

const played = (github: FakeGithub): Played => ({
  agent: async (turn, git) => {
    if (turn.tools !== null) return seat(turn);
    if (/^fac\/\d+-\d+$/.test(turn.branch)) return build(github, turn, git);
    mkdirSync(path.join(turn.cwd, ".factory"), { recursive: true });
    writeFileSync(path.join(turn.cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: README.md\nresult: pass\n`);
    return "The receipt is written.";
  },
  review: async () => {
    programRuns += 1;
    throw new Error("the Python program ran with the built-in review on");
  },
});

let factory: FactoryDaemon;

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory([REPO], { "README.md": `${FIRST}\n` }, played);
});

test.afterAll(async () => {
  await factory?.stop();
});

test("the built-in review finds an action, the builder fixes it, and the next review scores 5", async () => {
  test.setTimeout(480_000);
  const { github } = factory;
  await factory.api("/api/review-gate/settings", { built_in: true });
  github.addIssue(REPO, ISSUE, "A second text", `## Outcome\n\nA second text\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`, OWNER);
  github.label(REPO, ISSUE, "factory:ready", OWNER);

  await factory.advancing(() => expect.poll(() => comments(github)[0]?.body ?? "", { timeout: 200_000 }).toContain("score **4/5** · round 1"));
  expect(comments(github)[0].body).toContain(FOUND.title);
  expect(github.threads).toHaveLength(1);
  expect(github.threads[0]).toMatchObject({ path: "README.md", line: 2, number: PR });
  expect(github.threads[0].body).toContain(FOUND.scenario);

  await factory.advancing(() => expect.poll(() => comments(github)[0].body, { timeout: 200_000 }).toContain("score **5/5** · round 2"));
  await expect.poll(() => outcomes(2), { timeout: 30_000 }).toMatchObject({ security: "finished", checker: "finished" });
  await factory.advancing(() => expect.poll(() => github.labels(REPO, ISSUE), { timeout: 60_000 }).toContain("factory:pr-open"));
  expect(github.pull(REPO, PR)?.draft).toBe(false);
  expect(comments(github)).toHaveLength(1);

  expect(builds).toHaveLength(2);
  expect(builds[1]).toContain("The factory review found");
  expect(builds[1]).toContain(FOUND.title);
  expect(seats.filter(({ name }) => name === "Security")).toHaveLength(2);
  expect(seats.filter(({ name }) => name === "The checker")).toHaveLength(2);
  expect(programRuns).toBe(0);

  const said = [factory.log(), ...seats.map(({ body }) => body), ...github.comments.map(({ body }) => body), ...github.threads.map(({ body }) => body)];
  for (const token of Object.values(TOKENS)) expect(said.filter((text) => text.includes(token))).toEqual([]);
  expect(github.unknown).toEqual([]);
});
