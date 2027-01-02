import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";
import { type Case, cases, type Choice, INSTRUCTION, openAt, PLACES, showsAll } from "./decision-card";
import { BUILDER, DIRECTOR, type FactoryDaemon, type GitHere, OWNER, type Played, startFactory, type Turn } from "./factory-daemon";
import type { FakeGithub } from "./fake-github";

const REPOS = { settle: "original-solutions/foundry", fix: "original-solutions/foundry-fixes" };
const CRITERION = "The change does what the issue says.";
const COMMENT = "<!-- review-gate-v2:comment -->";
const STATE = /<!-- review-gate-v2:state (\S+) -->/;

interface Finding {
  id: string;
  severity: string;
  status: string;
  title: string;
  fix: string;
  sites: string[];
}

interface State {
  round: number;
  head: string;
  status: string;
  score: number;
  findings: Finding[];
}

interface Driven {
  recorded: Case;
  choice: Choice;
  repo: string;
  answer: string;
  site: string;
  rulings: number;
  reviews: State[];
  answered: number;
  builds: { session: string; told: string }[];
}

const driven: Driven[] = cases.flatMap((original) =>
  original.told.questions[0].choices.map((choice) => {
    const repo = REPOS[choice.kind];
    const pr = original.told.pr + (choice.kind === "fix" ? 10_000 : 0);
    const recorded: Case = {
      ...original,
      title: `${original.title} (${choice.kind})`,
      told: { ...original.told, issue_url: `https://github.com/${repo}/issues/${original.issue}`, pr, pr_url: `https://github.com/${repo}/pull/${pr}` },
    };
    return { recorded, choice, repo, answer: choice.needs_text ? INSTRUCTION : choice.text, site: recorded.told.questions[0].site.split(":")[0], rulings: 0, reviews: [], answered: 0, builds: [] };
  }),
);

const written = ({ title }: Case) => `## Outcome\n\n${title}\n\n## Acceptance criteria\n\n- [ ] ${CRITERION}\n`;

const fixOf = (id: string) => `The fix for ${id}.`;

const byPull = (pr: string) => driven.find(({ recorded }) => String(recorded.told.pr) === pr)!;

const whole = (prompt: string) => [prompt, ...(prompt.match(/\/\S+\.md/g) ?? []).filter((file) => existsSync(file)).map((file) => readFileSync(file, "utf8"))].join("\n");

function findings({ recorded }: Driven): Finding[] {
  const [question] = recorded.told.questions;
  const open = { severity: "action", status: "open", fix: "none" };
  const decided = recorded.told.decided.map(({ id }) => ({ ...open, id, title: "The reason cuts the install command", sites: [question.site] }));
  return [...decided, { ...open, id: question.id, title: question.title, sites: [question.site] }];
}

function played(github: FakeGithub): Played {
  for (const { repo, recorded } of driven) {
    github.addIssue(repo, recorded.issue, recorded.title, written(recorded), OWNER);
    github.label(repo, recorded.issue, "factory:ready", OWNER);
  }
  const posted = ({ repo, recorded }: Driven) => github.commentsOn(repo, recorded.told.pr).find(({ body }) => body.startsWith(COMMENT));
  const stateOf = (run: Driven): State | undefined => {
    const kept = STATE.exec(posted(run)?.body ?? "");
    if (!kept) return undefined;
    const state = JSON.parse(Buffer.from(kept[1], "base64").toString("utf8")) as State;
    for (const { login, body } of github.commentsOn(run.repo, run.recorded.told.pr))
      for (const [, id] of login === DIRECTOR ? body.matchAll(/^settle (\S+): .+$/gm) : [])
        for (const finding of state.findings) if (finding.id === id) finding.status = "settled";
    return state;
  };

  const build = async (run: Driven, { session, turn, prompt, cwd, branch }: Turn, git: GitHere) => {
    const { recorded, repo, site, answer, choice } = run;
    const { pr, pr_url, decided, report } = recorded.told;
    const said = whole(prompt);
    run.builds.push({ session, told: said });
    const attempt = new Set(run.builds.map((at) => at.session)).size;
    const commit = async (text: string) => {
      mkdirSync(path.dirname(path.join(cwd, site)), { recursive: true });
      appendFileSync(path.join(cwd, site), `${text}\n`);
      await git("add", "--", site);
      await git("commit", "-q", "-m", text);
    };
    if (attempt === 1 && turn === 1) {
      await commit("The first attempt.");
      await git("push", "-q", "origin", "HEAD");
      github.openPull({ repo, number: pr, issue: recorded.issue, head: branch, author: BUILDER });
      return `The pull request is open.\n\nFACTORY-DONE: ${pr_url}`;
    }
    if (attempt === 1) {
      for (const { id } of decided) await commit(fixOf(id));
      if (decided.length > 0) await git("push", "-q", "origin", "HEAD");
      return [...decided.map(({ id }) => `${id}: the head has the fix.`), report, "FACTORY-STOP: stuck"].join("\n\n");
    }
    if (turn === 1 && choice.kind === "fix" && said.includes(answer)) {
      await commit(answer);
      await git("push", "-q", "origin", `HEAD:refs/heads/${github.pull(repo, pr)!.head}`);
    }
    return `The pull request is up to date.\n\nFACTORY-DONE: ${pr_url}`;
  };

  return {
    agent: async (turn, git) => {
      const { tools, branch, cwd, prompt } = turn;
      if (tools === "Read") return null;
      const [, here] = /([\w-]+\/[\w-]+?)(?:\.git)?\s*$/.exec(await git("remote", "get-url", "origin")) ?? [];
      if (tools !== null) {
        const body = path.join(cwd, ".factory/arbiter-body.md");
        const said = whole(prompt) + (existsSync(body) ? readFileSync(body, "utf8") : "");
        const run = driven.find(({ recorded, repo }) => said.includes(recorded.told.questions[0].title) && repo === here);
        if (!run) throw new Error(`no case for the ruling asked in ${said}`);
        run.rulings += 1;
        return run.recorded.director;
      }
      const issue = /^fac\/(\d+)-\d+$/.exec(branch)?.[1];
      if (issue === undefined) {
        mkdirSync(path.join(cwd, ".factory"), { recursive: true });
        writeFileSync(path.join(cwd, ".factory/ac-receipt.txt"), `criterion: ${CRITERION}\ntest: README.md\nimplementation: ${driven[0].site}\nresult: pass\n`);
        return "The receipt is written.";
      }
      const run = driven.find((at) => String(at.recorded.issue) === issue && at.repo === here);
      if (!run) throw new Error(`no case for ${branch} of ${here}`);
      return build(run, turn, git);
    },
    review: async ({ args, state }, git) => {
      const after = (flag: string) => args[args.indexOf(flag) + 1];
      const run = byPull(after("--pr"));
      if (args[0] === "pr-state") {
        const kept = stateOf(run);
        return { out: kept ? JSON.stringify({ ...kept, comment: github.commentUrl(posted(run)!) }) : "" };
      }
      if (args[0] === "review") {
        const before = state ? (JSON.parse(state) as State) : undefined;
        const head = (await git("rev-parse", "HEAD")).trim();
        const text = await git("show", `${head}:${run.site}`);
        const now = findings(run).map((finding) => {
          const settled = before?.findings.some(({ id, status }) => id === finding.id && status === "settled");
          const wanted = finding.id === run.recorded.told.questions[0].id ? run.answer : fixOf(finding.id);
          return { ...finding, status: settled ? "settled" : text.includes(wanted) ? "fixed" : "open" };
        });
        const action = now.filter(({ status }) => status === "open").length;
        const settled = now.filter(({ status }) => status === "settled").length;
        const verdict = { status: action ? "open" : "done", round: (before?.round ?? 0) + 1, score: action ? 3 : 5, head, counts: { blocker: 0, action, settled }, findings: now };
        return { code: action ? 1 : 0, files: { "verdict.json": JSON.stringify(verdict) } };
      }
      run.reviews.push(JSON.parse(state) as State);
      const body = `${COMMENT}\n<!-- review-gate-v2:state ${Buffer.from(state).toString("base64")} -->`;
      const kept = posted(run);
      if (kept) kept.body = body;
      const comment = kept ?? github.comment(run.repo, run.recorded.told.pr, after("--poster"), body);
      return { out: `${github.commentUrl(comment)}\n` };
    },
  };
}

let factory: FactoryDaemon;

test.use({ viewport: { width: 1440, height: 1420 } });

test.describe.configure({ mode: "serial" });

test.beforeAll(async () => {
  test.setTimeout(300_000);
  factory = await startFactory(Object.values(REPOS), { "README.md": "The first text.\n", ...Object.fromEntries(driven.map(({ site }) => [site, "The first text.\n"])) }, played);
  await factory.advancing(() => expect.poll(() => driven.map(({ rulings }) => rulings), { timeout: 240_000 }).toEqual(driven.map(() => 1)));
});

test.afterAll(async () => {
  await factory?.stop();
});

const called = ({ recorded, choice }: Driven) => `#${recorded.issue} answered with ${choice.kind}`;

for (const [at, run] of driven.entries()) {
  const { recorded, choice, answer } = run;
  const [question] = recorded.told.questions;
  const place = PLACES[at % PLACES.length];
  test(`a real daemon takes the answer: ${called(run)} from ${place}`, async ({ page }) => {
    await page.goto(`${factory.ui}/`);
    const asks = await factory.advancing(() => openAt(page, place, recorded));
    await showsAll(asks, recorded);
    const before = run.builds.length;
    await asks.getByRole("button", { name: choice.text, exact: true }).click();
    if (choice.needs_text) await asks.getByRole("textbox", { name: `Instruction for ${question.id}` }).fill(answer);
    await asks.getByRole("button", { name: "Continue", exact: true }).click();
    await expect(asks.getByRole("status")).toHaveText("The question is answered, and the run goes on.");
    run.answered = before;
  });
}

test("the daemon starts again with the answers it was given", async () => {
  await factory.restart();
});

for (const run of driven) {
  const { recorded, choice, repo, answer } = run;
  const { pr, questions } = recorded.told;
  const [{ id }] = questions;
  test(`a real daemon goes on to a reviewed pull request: ${called(run)}`, async ({ page }) => {
    expect(run.answered).toBeGreaterThan(0);
    await factory.advancing(() => expect.poll(() => factory.github.labels(repo, recorded.issue), { timeout: 150_000 }).toContain("factory:pr-open"));
    expect(factory.github.pull(repo, pr)?.draft).toBe(false);

    const posted = factory.github.commentsOn(repo, pr).filter(({ body }) => body.includes(`<!-- foundry-decision ${recorded.issue}-1 -->`));
    expect(posted.map(({ login }) => login)).toEqual([DIRECTOR]);
    const told = run.builds.slice(run.answered);
    expect(new Set(told.map(({ session }) => session)).size).toBe(1);
    expect(told.filter((message) => message.told.includes("The factory review found"))).toEqual([]);
    if (choice.kind === "settle") {
      expect(posted[0].body.split("\n")).toContain(`settle ${id}: ${answer}`);
    } else {
      expect(posted[0].body).not.toContain(`settle ${id}:`);
      expect(told[0].told).toContain(answer);
    }
    expect(run.reviews.map(({ findings: found }) => found.find((finding) => finding.id === id)?.status)).toEqual(["open", choice.kind === "settle" ? "settled" : "fixed"]);
    expect(run.rulings).toBe(1);
    expect(factory.github.issueBody(repo, recorded.issue)).toBe(written(recorded));

    await page.goto(`${factory.ui}/`);
    await expect(page.getByRole("region", { name: "Need you", exact: true })).toBeVisible();
    await expect(page.getByRole("article", { name: recorded.title, exact: true }).getByRole("region", { name: "The Director asks" })).toHaveCount(0);
  });
}

test("the stand-in for GitHub knew every call", () => {
  expect(factory.github.unknown).toEqual([]);
});
