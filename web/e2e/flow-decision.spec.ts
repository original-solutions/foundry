import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, test, type Locator, type Page } from "@playwright/test";

interface Choice {
  kind: "settle" | "fix";
  text: string;
  needs_text: boolean;
}

interface Question {
  id: string;
  question: string;
  site: string;
  title: string;
  reasoning: string;
  objection: string;
  choices: Choice[];
}

interface Told {
  issue: number;
  issue_url: string;
  pr: number;
  pr_url: string;
  questions: Question[];
  decided: { id: string; reason: string }[];
  report: string;
}

interface Case {
  issue: number;
  run: string;
  title: string;
  told: Told;
}

interface Answer {
  id: string;
  kind: string;
  text: string;
}

interface Board {
  now: number;
  snapshot: { protocol: number; settings: { projects: { id: string; name: string }[]; factory: unknown; project_factory: Record<string, unknown> } };
  factory: { project: string; held_up?: { run: string; machine: string }[] }[];
  api: Record<string, unknown>;
}

const read = (file: string): unknown => JSON.parse(readFileSync(path.join(import.meta.dirname, file), "utf8"));

const fixture = read("fixtures/flow-board.json") as Board;
const { cases } = read("../src/recorded_decision_cases.json") as { cases: Case[] };
const INSTRUCTION = "Widen the change.";

function waitingBoard(): Board {
  const board = structuredClone(fixture);
  const project = board.snapshot.settings.projects.find(({ name }) => name === "foundry")!.id;
  const machine = board.factory.flatMap((status) => status.held_up ?? [])[0].machine;
  for (const status of board.factory) status.held_up = [];
  const held = cases.map(({ run, title, told }) => ({
    run,
    kind: "stuck",
    code: "director-unsure",
    reason: "the Director is unsure",
    title,
    workspaces: [],
    sessions: [],
    pr_url: told.pr_url,
    retryable: true,
    approved_at: null,
    machine,
    held_since: board.now - 600_000,
    decision: { pr_url: told.pr_url, questions: told.questions.map(({ id, question, choices }) => ({ id, question, choices: choices.map(({ kind, text }) => ({ kind, text })) })) },
  }));
  board.factory.find((status) => status.project === project)!.held_up = held;
  board.api["GET /api/attention"] = {
    items: cases.map(({ run, title, told }) => ({
      id: `run_stuck:${run}`,
      kind: "run_stuck",
      project,
      machine,
      machine_name: "foundry-w2",
      what: `foundry #${told.issue} asks: ${title}`,
      todo: "Answer the Director's question",
      terminal: null,
      issue_url: told.issue_url,
      pr_url: told.pr_url,
      retryable: true,
    })),
  };
  return board;
}

function factoryRead(board: Board): unknown {
  const { settings } = board.snapshot;
  const writer = (board.api["GET /api/machine"] as { id: string }).id;
  return {
    settings: settings.factory,
    projects: settings.projects.map(({ id, name }) => {
      const status = board.factory.find((entry) => entry.project === id) ?? null;
      return { id, name, factory: settings.project_factory[id], writer: status ? writer : null, status };
    }),
  };
}

interface Sent {
  run: string;
  answers?: Answer[];
}

interface Faked {
  sent: Sent[];
  failing: Set<string>;
}

async function fake(page: Page, board: Board): Promise<Faked> {
  const app = new URL(process.env.FOUNDRY_E2E_URL ?? "");
  const faked: Faked = { sent: [], failing: new Set() };
  const given = new Map<string, Answer[]>();
  const tell = (run: string, failed: boolean) => {
    const { told } = cases.find((at) => at.run === run)!;
    const answers = given.get(run);
    if (!answers) return told;
    const state = failed ? { resumed: false, failed: { part: "resume", reason: "GitHub did not answer" } } : { resumed: true };
    return { ...told, given: { answers, posted: `${told.pr_url}#issuecomment-1`, working: false, ...state } };
  };
  await page.route(
    () => true,
    async (route) => {
      const url = new URL(route.request().url());
      if (url.origin === app.origin && !url.pathname.startsWith("/api/")) return route.continue();
      return route.abort("blockedbyclient");
    },
  );
  await page.route("**/api/**", async (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const key = `${request.method()} ${url.pathname}`;
    const [, run, action] = /^POST \/api\/factory\/runs\/([^/]+)\/(decision|answer)$/.exec(key) ?? [];
    if (run !== undefined) {
      if (action === "answer") {
        const { answers } = request.postDataJSON() as { answers?: Answer[] };
        faked.sent.push(answers ? { run, answers } : { run });
        if (answers) given.set(run, answers);
        return route.fulfill({ status: 200, json: tell(run, faked.failing.delete(run)) });
      }
      return route.fulfill({ status: 200, json: tell(run, false) });
    }
    if (key === "GET /api/factory") return route.fulfill({ status: 200, json: factoryRead(board) });
    if (key in board.api) return route.fulfill({ status: 200, json: board.api[key] });
    return route.abort("blockedbyclient");
  });
  await page.routeWebSocket(
    () => true,
    (ws) => {
      const url = new URL(ws.url());
      if (url.host === app.host && url.pathname === "/api/events") {
        ws.onMessage(() => {});
        ws.send(JSON.stringify(board.snapshot));
        for (const status of board.factory) ws.send(JSON.stringify({ type: "factory_status", protocol: board.snapshot.protocol, status }));
        return;
      }
      void ws.close({ code: 1008, reason: "not faked" });
    },
  );
  return faked;
}

const PLACES = ["card", "peek", "one by one"] as const;

async function openAt(page: Page, place: (typeof PLACES)[number], { title }: Case): Promise<Locator> {
  const card = page.getByRole("region", { name: "Need you", exact: true }).getByRole("article", { name: title, exact: true });
  await expect(card).toBeVisible();
  if (place === "card") return card.getByRole("region", { name: "The Director asks" });
  if (place === "peek") {
    await card.getByRole("heading", { name: title }).click();
    return page.getByRole("complementary", { name: `Peek at ${title}` }).getByRole("region", { name: "The Director asks" });
  }
  await page.getByRole("button", { name: /one by one/ }).click();
  await page.getByRole("list", { name: "What needs you" }).getByRole("button", { name: title }).click();
  await expect(page.getByRole("heading", { name: title, level: 3 })).toBeVisible();
  return page.getByRole("region", { name: "The Director asks" });
}

async function showsAll(asks: Locator, { told }: Case) {
  const [question] = told.questions;
  for (const text of [question.question, question.site, question.title, question.reasoning, question.objection, ...told.decided.map(({ reason }) => reason)]) await expect(asks).toContainText(text);
  await expect(asks.getByRole("link", { name: `Pull request #${told.pr}` })).toHaveAttribute("href", told.pr_url);
  await expect(asks.getByRole("link", { name: `issue #${told.issue}` })).toHaveAttribute("href", told.issue_url);
  await expect(asks).toContainText("Answering does not edit the issue");
  await expect(asks).not.toContainText("FACTORY-STOP: stuck");
  await asks.getByRole("button", { name: "Show the session's report" }).click();
  await expect(asks).toContainText("FACTORY-STOP: stuck");
  await asks.getByRole("button", { name: "Hide the session's report" }).click();
  await expect(asks).not.toContainText("FACTORY-STOP: stuck");
  await expect(asks.page().getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);
}

test.use({ viewport: { width: 1440, height: 1420 }, timezoneId: "Australia/Brisbane", locale: "en-AU" });

for (const [at, recorded] of cases.entries())
  for (const choice of recorded.told.questions[0].choices) {
    const place = PLACES[(at + (choice.kind === "fix" ? 1 : 0)) % PLACES.length];
    test(`the recorded question of #${recorded.issue} is answered with ${choice.kind} from ${place}`, async ({ page }, info) => {
      const board = waitingBoard();
      const { sent } = await fake(page, board);
      await page.clock.setFixedTime(board.now);
      await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);

      const asks = await openAt(page, place, recorded);
      await showsAll(asks, recorded);
      const go = asks.getByRole("button", { name: "Continue", exact: true });
      await expect(go).toBeDisabled();
      await asks.getByRole("button", { name: choice.text, exact: true }).click();
      const { id } = recorded.told.questions[0];
      if (choice.needs_text) {
        await expect(go).toBeDisabled();
        await asks.getByRole("textbox", { name: `Instruction for ${id}` }).fill(INSTRUCTION);
      }
      await info.attach("asked", { body: await page.screenshot(), contentType: "image/png" });
      await go.click();

      await expect(asks.getByRole("status")).toHaveText("The question is answered, and the run goes on.");
      await expect(asks.getByRole("link", { name: "The posted answer" })).toBeVisible();
      expect(sent).toEqual([{ run: recorded.run, answers: [{ id, kind: choice.kind, text: choice.needs_text ? INSTRUCTION : choice.text }] }]);
    });
  }

test("an answer in the person's own words says what it does, and a failed resume is retried without asking again", async ({ page }) => {
  const [recorded] = cases;
  const board = waitingBoard();
  const { sent, failing } = await fake(page, board);
  failing.add(recorded.run);
  await page.clock.setFixedTime(board.now);
  await page.goto(`${process.env.FOUNDRY_E2E_URL}/`);

  const asks = await openAt(page, "card", recorded);
  const { id } = recorded.told.questions[0];
  const go = asks.getByRole("button", { name: "Continue", exact: true });
  await asks.getByRole("button", { name: "Other", exact: true }).click();
  await asks.getByRole("textbox", { name: `Other answer for ${id}` }).fill("Accept it until the next release.");
  await expect(go).toBeDisabled();
  await asks.getByRole("radio", { name: "It settles the finding" }).check();
  await go.click();

  await expect(asks.getByRole("alert")).toContainText("the run could not be resumed: GitHub did not answer");
  await expect(asks.getByRole("form")).toHaveCount(0);
  await asks.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(asks.getByRole("status")).toHaveText("The question is answered, and the run goes on.");
  expect(sent).toEqual([{ run: recorded.run, answers: [{ id, kind: "settle", text: "Accept it until the next release." }] }, { run: recorded.run }]);
});
