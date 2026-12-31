import { act, fireEvent, renderHook, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AttentionItem } from "../attention/attention";
import type { GivenDecision, OpenDecision } from "../generated/rest";
import { Shell, type ShellValue } from "../pages";
import shared from "../recorded_decision_cases.json?raw";
import { heldUp, ME } from "../test-fixtures";
import { fakeDaemon, FakeSocket, json, renderApp, type Routes, withFleet } from "../test-utils";
import { forgetPicks, OTHER, pickAnswer, usePicks } from "./decisionDraft";
import { DecisionPart } from "./DecisionPart";
import { FlowCard } from "./FlowCard";
import { FlowPeek } from "./FlowPeek";
import { NeedView } from "./NeedView";
import type { FlowBoard, FlowCard as Placed } from "./place";

const NOW = 1_800_000_000_000;

const shell: ShellValue = {
  openJump: () => {},
  openKeys: () => {},
  openCreate: () => {},
  openSchedule: () => {},
  openChanges: () => {},
  openSteps: () => {},
  started: () => {},
  notify: { notify: { cards: true, desktop: false, away: true }, desktop: "ask", onChoose: () => {} },
};

interface RecordedDecision {
  issue: number;
  run: string;
  title: string;
  told: OpenDecision;
}

const RECORDED: RecordedDecision[] = (JSON.parse(shared) as { cases: RecordedDecision[] }).cases;
const [ROLLBACK, RELEASE, INSTALL, RULES] = RECORDED;
const read = (at: RecordedDecision) => `POST /api/factory/runs/${at.run}/decision`;
const send = (at: RecordedDecision) => `POST /api/factory/runs/${at.run}/answer`;
const says = (told: OpenDecision) => () => json(200, told);

const alert = (at: RecordedDecision): AttentionItem => ({
  id: `run_stuck:${at.run}`,
  kind: "run_stuck",
  project: null,
  machine: ME,
  machine_name: "studio",
  what: "Run stuck",
  todo: "look",
  terminal: null,
  issue_url: at.told.issue_url ?? null,
  pr_url: at.told.pr_url,
  retryable: true,
});

function cardOf(at: RecordedDecision, answered = false): Placed {
  const item = heldUp({
    run: at.run,
    kind: "stuck",
    code: "arbiter-unsure",
    reason: "the Director is unsure",
    title: at.title,
    retryable: true,
    pr_url: at.told.pr_url,
    decision: {
      pr_url: at.told.pr_url,
      questions: at.told.questions.map(({ id, question, choices }) => ({
        id,
        question,
        choices: choices.map(({ kind, text }) => ({ kind, text })),
        ...(answered ? { answer: { kind: "settle", text: "Fine.", by: "ops" } } : {}),
      })),
    },
  });
  return { key: at.run, kind: "run", column: "need", project: "p0", issue: at.issue, title: at.title, issueUrl: at.told.issue_url, prUrl: at.told.pr_url, run: { item, held: "stuck" }, workspaces: [], terminals: [], items: [alert(at)], feedbackWaiting: false, dead: false, waitsForGateSlot: false, blocked: false };
}

const projects = [{ id: "p0", name: "foundry", repo: "https://github.com/original-solutions/foundry" }];

const PLACES: Record<string, (card: Placed) => ReactNode> = {
  "the card in Need you": (card) => <FlowCard card={card} projects={projects} machines={[]} typical={undefined} now={NOW} />,
  "the peek": (card) => <FlowPeek card={card} projects={projects} here={ME} onClose={() => {}} />,
  "One by one": (card) => {
    const board: FlowBoard = { columns: { need: [card], next: [], building: [], gate: [], merge: [] }, offBoard: [] };
    return <NeedView board={board} all={board} at={card.key} projects={projects} machines={[]} here={ME} now={NOW} onGo={() => {}} onClose={() => {}} />;
  },
};

async function render(ui: ReactNode, routes: Routes) {
  const daemon = fakeDaemon(routes);
  await renderApp(withFleet(<Shell.Provider value={shell}>{ui}</Shell.Provider>));
  return daemon;
}

const show = (at: RecordedDecision, routes: Routes = {}) => render(<DecisionPart card={cardOf(at)} />, { [read(at)]: says(at.told), ...routes });

const given = (at: RecordedDecision, extra: Partial<GivenDecision> = {}): OpenDecision => ({
  ...at.told,
  given: {
    answers: at.told.questions.map(({ id, choices }) => ({ id, kind: choices[0].kind, text: choices[0].text })),
    lines: at.told.questions.map(({ id, choices }) => `${choices[0].kind} ${id}: ${choices[0].text}`),
    resumed: false,
    working: false,
    ...extra,
  },
});

const posts = (daemon: Awaited<ReturnType<typeof render>>, at: RecordedDecision) => daemon.reads.filter((call) => `POST ${call.url}` === send(at)).map((call) => call.body);
const part = () => screen.findByRole("region", { name: "The Director asks" });
const button = (name: string | RegExp) => screen.getByRole("button", { name }) as HTMLButtonElement;
const press = (name: string | RegExp) => fireEvent.click(button(name));
const pressByKey = (name: string) => {
  button(name).focus();
  press(name);
};
const type = (name: string, value: string) => fireEvent.change(screen.getByRole("textbox", { name }), { target: { value } });
const question = () => screen.findByRole("form");
const NOT_EDITED = /^Answering does not edit the issue: to change what the issue asks for, edit issue #\d+\.$/;
const paragraph = (words: string | RegExp) => (_: string, node: Element | null) => node?.tagName === "P" && (typeof words === "string" ? node.textContent === words : words.test(node.textContent ?? ""));

beforeEach(() => FakeSocket.install());
afterEach(() => {
  forgetPicks();
  vi.unstubAllGlobals();
});

describe("answering_the_director", () => {
  describe.each(Object.keys(PLACES))("on %s", (place) => {
    it("answers the question and goes on, with one control", async () => {
      const daemon = await render(PLACES[place](cardOf(ROLLBACK)), { [read(ROLLBACK)]: says(ROLLBACK.told), [send(ROLLBACK)]: says(given(ROLLBACK, { posted: `${ROLLBACK.told.pr_url}#issuecomment-1`, resumed: true })) });
      await question();
      expect(screen.getAllByRole("region", { name: "The Director asks" })).toHaveLength(1);
      expect(button("Continue").disabled).toBe(true);
      press("The documented rollback restriction is accepted.");
      press("Continue");
      expect(await screen.findByText("The question is answered, and the run goes on.")).toBeDefined();
      expect(posts(daemon, ROLLBACK)).toEqual([{ answers: [{ id: "f3", kind: "settle", text: "The documented rollback restriction is accepted." }] }]);
    });

    it("offers no Retry beside a question that waits for its answer", async () => {
      await render(PLACES[place](cardOf(ROLLBACK)), { [read(ROLLBACK)]: says(ROLLBACK.told) });
      await question();
      expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    });

    it("shows no control, and the plain Retry, once each question is answered", async () => {
      const daemon = await render(PLACES[place](cardOf(ROLLBACK, true)), { [read(ROLLBACK)]: says(ROLLBACK.told) });
      expect(screen.queryByRole("region", { name: "The Director asks" })).toBeNull();
      expect(screen.getAllByRole("button", { name: "Retry" }).length).toBeGreaterThan(0);
      expect(daemon.reads.some((call) => `POST ${call.url}` === read(ROLLBACK))).toBe(false);
    });
  });

  it.each(Object.keys(PLACES))("shows no question, and keeps Retry, when the run stopped for another reason on %s", async (place) => {
    const card = cardOf(ROLLBACK);
    if (card.run?.held) card.run.item.code = "gate-failed";
    const daemon = await render(PLACES[place](card), { [read(ROLLBACK)]: says(ROLLBACK.told) });
    expect(screen.queryByRole("region", { name: "The Director asks" })).toBeNull();
    expect(screen.getAllByRole("button", { name: "Retry" }).length).toBeGreaterThan(0);
    expect(daemon.reads.some((call) => `POST ${call.url}` === read(ROLLBACK))).toBe(false);
  });

  it("keeps one draft for the card and the peek", async () => {
    const card = cardOf(ROLLBACK);
    await render(
      <>
        <div data-testid="card">{PLACES["the card in Need you"](card)}</div>
        <div data-testid="peek">{PLACES["the peek"](card)}</div>
      </>,
      { [read(ROLLBACK)]: says(ROLLBACK.told) },
    );
    await waitFor(() => expect(screen.getAllByRole("form")).toHaveLength(2));
    const inside = (id: string) => within(screen.getByTestId(id));
    fireEvent.click(inside("card").getByRole("button", { name: "Other" }));
    fireEvent.change(inside("card").getByRole("textbox", { name: "Other answer for f3" }), { target: { value: "Accept it." } });
    expect((inside("peek").getByRole("textbox", { name: "Other answer for f3" }) as HTMLTextAreaElement).value).toBe("Accept it.");
  });

  it("keeps no draft of an answer the daemon has stored, and leaves another run's alone", async () => {
    await show(ROLLBACK, { [send(ROLLBACK)]: says(given(ROLLBACK, { resumed: true })) });
    await question();
    const other = { at: OTHER, text: "Not yet." } as const;
    act(() => pickAnswer(RULES.run, "f6", other));
    press("The documented rollback restriction is accepted.");
    const { result } = renderHook(() => [usePicks(ROLLBACK.run), usePicks(RULES.run)]);
    expect(Object.keys(result.current[0])).toEqual(["f3"]);
    press("Continue");
    await waitFor(() => expect(result.current).toEqual([{}, { f6: other }]));
  });

  describe("what it shows", () => {
    it.each(RECORDED.map((at) => [at.issue, at] as const))("puts the whole question of #%i on one screen", async (_, at) => {
      await show(at);
      await question();
      const [asked] = at.told.questions;
      const region = await part();
      for (const text of [asked.question, asked.site!, asked.title!, asked.reasoning!, asked.objection!]) expect(region.textContent).toContain(text);
      expect(within(region).getByRole("link", { name: `Pull request #${at.told.pr}` }).getAttribute("href")).toBe(at.told.pr_url);
      expect(region.textContent).not.toContain(at.told.report);
      press("Show the session's report");
      expect(region.textContent).toContain(at.told.report);
      press("Hide the session's report");
      expect(region.textContent).not.toContain(at.told.report);
    });

    it("lists a ruling already decided as decided, with no control", async () => {
      await show(INSTALL);
      await question();
      const decided = (await part()).querySelector("[data-decided]") as HTMLElement;
      expect(decided.textContent).toMatch(/^Already decidedf1 is to be fixed: with the detail before the command/);
      expect(within(decided).queryByRole("button")).toBeNull();
      expect(screen.getAllByRole("form")).toHaveLength(1);
    });

    it("says a finding the Director called wrong needs no fix", async () => {
      await show({ ...INSTALL, told: { ...INSTALL.told, decided: [{ id: "f1", ruling: "wrong", reason: "it is not so" }] } });
      await question();
      expect((await part()).querySelector("[data-decided]")!.textContent).toBe("Already decidedf1 needs no fix: it is not so");
    });

    it("leaves out what the run did not record", async () => {
      const bare = { ...ROLLBACK, told: { ...ROLLBACK.told, report: undefined, questions: ROLLBACK.told.questions.map(({ id, question, choices, lines }) => ({ id, question, choices, lines })) } };
      await show(bare);
      await question();
      expect(screen.queryByText("The Director's reasoning")).toBeNull();
      expect(screen.queryByText("The build session's objection")).toBeNull();
      expect(screen.queryByText("Already decided")).toBeNull();
      expect(screen.queryByRole("button", { name: /session's report/ })).toBeNull();
    });

    it("says the issue is not edited, and links it", async () => {
      await show(ROLLBACK);
      await question();
      expect(screen.getByText(paragraph(NOT_EDITED))).toBeDefined();
      expect(screen.getByRole("link", { name: "issue #2098" }).getAttribute("href")).toBe(ROLLBACK.told.issue_url);
    });

    it("names an issue with no page as text, with no link", async () => {
      await show({ ...ROLLBACK, told: { ...ROLLBACK.told, issue: "ISS-7", issue_url: undefined } });
      await question();
      expect(screen.getByText(/edit issue ISS-7/)).toBeDefined();
      expect(screen.queryByRole("link", { name: /ISS-7/ })).toBeNull();
    });
  });

  describe("the choices", () => {
    it("are the Director's own sentences, then Other", async () => {
      await show(RELEASE);
      expect(within(await question()).getAllByRole("button").map((choice) => choice.textContent)).toEqual(["The manual recovery is enough for this release.", "Skip a row the release cannot read and say so in the log.", "Other"]);
      expect(screen.queryByRole("textbox")).toBeNull();
    });

    it("marks the one picked, and only it", async () => {
      await show(RELEASE);
      const form = within(await question());
      const on = () => form.getAllByRole("button").map((choice) => choice.getAttribute("aria-pressed"));
      expect(on()).toEqual(["false", "false", "false"]);
      press(/^The manual recovery/);
      expect(on()).toEqual(["true", "false", "false"]);
      press("Other");
      expect(on()).toEqual(["false", "false", "true"]);
    });

    it("ask for the instruction when the choice needs one", async () => {
      const daemon = await show(ROLLBACK, { [send(ROLLBACK)]: says(given(ROLLBACK, { resumed: true })) });
      await question();
      press("Send it back with an instruction.");
      expect(button("Continue").disabled).toBe(true);
      type("Instruction for f3", "   ");
      expect(button("Continue").disabled).toBe(true);
      type("Instruction for f3", "  Refuse the rollback.  ");
      press("Continue");
      await waitFor(() => expect(posts(daemon, ROLLBACK)).toEqual([{ answers: [{ id: "f3", kind: "fix", text: "Refuse the rollback." }] }]));
    });

    it.each([
      ["It settles the finding", "settle"],
      ["It sends the finding back to be fixed", "fix"],
    ])("Other asks what the answer does: %s", async (words, kind) => {
      const daemon = await show(RULES, { [send(RULES)]: says(given(RULES, { resumed: true })) });
      await question();
      press("Other");
      expect(screen.getByRole("group", { name: "What does this answer do?" })).toBeDefined();
      expect(button("Continue").disabled).toBe(true);
      type("Other answer for f6", "Keep one of the two.");
      expect(button("Continue").disabled).toBe(true);
      fireEvent.click(screen.getByRole("radio", { name: words }));
      expect(button("Continue").disabled).toBe(false);
      press("Continue");
      await waitFor(() => expect(posts(daemon, RULES)).toEqual([{ answers: [{ id: "f6", kind, text: "Keep one of the two." }] }]));
    });

    it("Other takes no blank answer, whatever it does to the finding", async () => {
      await show(RULES);
      await question();
      press("Other");
      fireEvent.click(screen.getByRole("radio", { name: "It settles the finding" }));
      type("Other answer for f6", "   ");
      expect(button("Continue").disabled).toBe(true);
    });

    it("keep Continue disabled until every open question has an answer", async () => {
      const two = { ...ROLLBACK, told: { ...ROLLBACK.told, questions: [...ROLLBACK.told.questions, ...RULES.told.questions] } };
      const daemon = await show(two, { [send(two)]: says(given(two, { resumed: true })) });
      await waitFor(() => expect(screen.getAllByRole("form")).toHaveLength(2));
      press("The two rules stay in this pull request.");
      expect(button("Continue").disabled).toBe(true);
      press("The documented rollback restriction is accepted.");
      expect(button("Continue").disabled).toBe(false);
      press("Continue");
      await waitFor(() => expect(posts(daemon, two)).toHaveLength(1));
      expect((posts(daemon, two)[0] as { answers: { id: string }[] }).answers.map((answer) => answer.id)).toEqual(["f3", "f6"]);
    });
  });

  describe("a failure part way", () => {
    it.each([
      ["post", undefined, "Your answer is stored, but it could not be posted on the pull request: GitHub answered 502"],
      ["resume", `${ROLLBACK.told.pr_url}#issuecomment-1`, "Your answer is posted on the pull request, but the run could not be resumed: GitHub answered 502"],
    ] as const)("says the %s failed, and Retry goes on without asking again", async (failing, posted, words) => {
      const daemon = await show(ROLLBACK, { [send(ROLLBACK)]: says(given(ROLLBACK, { posted, failed: { part: failing, reason: "GitHub answered 502" } })) });
      await question();
      press("The documented rollback restriction is accepted.");
      press("Continue");
      expect((await screen.findByRole("alert")).textContent).toBe(words);
      expect(screen.queryByRole("form")).toBeNull();
      expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
      expect(screen.getByRole("list", { name: "Your answer" }).textContent).toBe("f3 settled: The documented rollback restriction is accepted.");
      expect(screen.queryByRole("link", { name: "The posted answer" })?.getAttribute("href")).toBe(posted);
      daemon.answer(send(ROLLBACK), says(given(ROLLBACK, { posted: `${ROLLBACK.told.pr_url}#issuecomment-1`, resumed: true })));
      press("Retry");
      expect(await screen.findByText("The question is answered, and the run goes on.")).toBeDefined();
      expect(posts(daemon, ROLLBACK)[1]).toEqual({});
      expect(screen.queryByRole("alert")).toBeNull();
      expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    });

    it("shows a failure someone finds when they open the board, with Retry", async () => {
      const failed = given(ROLLBACK, { failed: { part: "resume", reason: "the label could not be set" } });
      await show(ROLLBACK, { [read(ROLLBACK)]: says(failed) });
      expect((await screen.findByRole("alert")).textContent).toContain("the label could not be set");
      expect(button("Retry").disabled).toBe(false);
    });

    it("waits while the daemon still sends the answer, then says how it ended", async () => {
      const daemon = await show(ROLLBACK, { [read(ROLLBACK)]: says(given(ROLLBACK, { working: true })) });
      expect(await screen.findByText("Sending the answer…")).toBeDefined();
      expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
      daemon.answer(read(ROLLBACK), says(given(ROLLBACK, { resumed: true })));
      expect(await screen.findByText("The question is answered, and the run goes on.", undefined, { timeout: 4000 })).toBeDefined();
    });

    it("sends once, however often Continue is pressed", async () => {
      let done: (answered: Response) => void = () => {};
      const daemon = await show(ROLLBACK, { [send(ROLLBACK)]: () => new Promise<Response>((resolve) => (done = resolve)) });
      await question();
      press("The documented rollback restriction is accepted.");
      press("Continue");
      await waitFor(() => expect(button("Sending the answer…").disabled).toBe(true));
      press("Sending the answer…");
      expect(within(await question()).getAllByRole("button").every((choice) => (choice as HTMLButtonElement).disabled)).toBe(true);
      await act(async () => done(json(200, given(ROLLBACK, { resumed: true }))));
      expect(await screen.findByText("The question is answered, and the run goes on.")).toBeDefined();
      expect(posts(daemon, ROLLBACK)).toHaveLength(1);
    });
  });

  describe("where the keyboard focus goes", () => {
    const failed = says(given(ROLLBACK, { failed: { part: "resume", reason: "GitHub answered 502" } }));
    const answered = "The question is answered, and the run goes on.";
    const pick = "The documented rollback restriction is accepted.";

    it("is on Retry after a failure, then on what Retry came to", async () => {
      const daemon = await show(ROLLBACK, { [send(ROLLBACK)]: failed });
      await question();
      press(pick);
      pressByKey("Continue");
      await waitFor(() => expect(document.activeElement).toBe(button("Retry")));
      daemon.answer(send(ROLLBACK), says(given(ROLLBACK, { resumed: true })));
      pressByKey("Retry");
      await waitFor(() => expect(document.activeElement).toBe(screen.getByText(answered)));
    });

    it("is on the result once the run goes on", async () => {
      await show(ROLLBACK, { [send(ROLLBACK)]: says(given(ROLLBACK, { resumed: true })) });
      await question();
      press(pick);
      pressByKey("Continue");
      await waitFor(() => expect(document.activeElement).toBe(screen.getByText(answered)));
    });

    it("is on the reason when Foundry can no longer post", async () => {
      await show(ROLLBACK, { [send(ROLLBACK)]: says({ ...ROLLBACK.told, cannot_post: "the login is refused" }) });
      await question();
      press(pick);
      pressByKey("Continue");
      await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("alert")));
    });

    it("stays where the person has moved it", async () => {
      await render(
        <>
          <button type="button">Elsewhere</button>
          <DecisionPart card={cardOf(ROLLBACK)} />
        </>,
        { [read(ROLLBACK)]: says(ROLLBACK.told), [send(ROLLBACK)]: failed },
      );
      await question();
      press(pick);
      pressByKey("Continue");
      button("Elsewhere").focus();
      await screen.findByRole("button", { name: "Retry" });
      expect(document.activeElement).toBe(button("Elsewhere"));
    });

    it("is left alone when the board shows a failure nobody here caused", async () => {
      await show(ROLLBACK, { [read(ROLLBACK)]: failed });
      await screen.findByRole("button", { name: "Retry" });
      expect(document.activeElement).toBe(document.body);
    });
  });

  it("tells the second of two people that the question is answered, and shows the answer given", async () => {
    const said = `the question of run ${ROLLBACK.run} is already answered, so nothing more was posted`;
    const daemon = await show(ROLLBACK, { [send(ROLLBACK)]: () => json(409, { error: said }) });
    await question();
    press("Send it back with an instruction.");
    type("Instruction for f3", "Refuse the rollback.");
    daemon.answer(read(ROLLBACK), says(given(ROLLBACK, { posted: `${ROLLBACK.told.pr_url}#issuecomment-1`, resumed: true })));
    press("Continue");
    expect((await screen.findByRole("alert")).textContent).toBe(said.charAt(0).toUpperCase() + said.slice(1));
    expect((await screen.findByRole("list", { name: "Your answer" })).textContent).toBe("f3 settled: The documented rollback restriction is accepted.");
    expect(screen.queryByRole("form")).toBeNull();
    expect(posts(daemon, ROLLBACK)).toHaveLength(1);
  });

  describe("with no way to post", () => {
    const WHY = "no Director login is set for this project";

    it("says so and gives each line to paste, with no button that would fail", async () => {
      await show(ROLLBACK, { [read(ROLLBACK)]: says({ ...ROLLBACK.told, cannot_post: WHY }) });
      expect((await screen.findByRole("alert")).textContent).toBe(`Foundry cannot post the answer: ${WHY}`);
      expect(screen.getAllByRole("listitem").map((line) => line.textContent)).toEqual(["settle f3: The documented rollback restriction is accepted.", "fix f3: <instruction>", "settle f3: <reason>"]);
      expect(screen.getByText(paragraph("An instructor can answer on the pull request: paste one line for each question there, with your own words in place of <instruction> or <reason>, then set factory:ready on the issue."))).toBeDefined();
      expect(screen.queryByRole("form")).toBeNull();
      expect(screen.queryByRole("button", { name: "Continue" })).toBeNull();
    });

    it("gives the very line for an answer already given", async () => {
      await show(ROLLBACK, { [read(ROLLBACK)]: says({ ...given(ROLLBACK, { failed: { part: "post", reason: WHY } }), cannot_post: WHY }) });
      await screen.findByRole("button", { name: "Retry" });
      expect((await part()).querySelector("code")!.textContent).toBe("settle f3: The documented rollback restriction is accepted.");
      expect((await part()).querySelectorAll("code")).toHaveLength(1);
    });

    it("gives the line the daemon wrote for an answer already given, not one of its own", async () => {
      const lines = ["settle f3: Accepted, `@ops` agreed."];
      await show(ROLLBACK, { [read(ROLLBACK)]: says({ ...given(ROLLBACK, { lines, failed: { part: "post", reason: WHY } }), cannot_post: WHY }) });
      await screen.findByRole("button", { name: "Retry" });
      expect([...(await part()).querySelectorAll("code")].map((line) => line.textContent)).toEqual(lines);
    });

    it("copies a line, and says so", async () => {
      const writeText = vi.fn(async () => {});
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
      await show(ROLLBACK, { [read(ROLLBACK)]: says({ ...ROLLBACK.told, cannot_post: WHY }) });
      await screen.findByRole("alert");
      press("Copy fix f3: <instruction>");
      expect(await screen.findByText("Copied")).toBeDefined();
      expect(screen.getByRole("button", { name: "Copied fix f3: <instruction>" })).toBeDefined();
      expect(writeText.mock.calls).toEqual([["fix f3: <instruction>"]]);
    });

    it("names the button for a copy that failed", async () => {
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: async () => Promise.reject(new Error("refused")) } });
      await show(ROLLBACK, { [read(ROLLBACK)]: says({ ...ROLLBACK.told, cannot_post: WHY }) });
      await screen.findByRole("alert");
      press("Copy fix f3: <instruction>");
      expect((await screen.findByRole("button", { name: "Could not copy fix f3: <instruction>" })).textContent).toBe("Could not copy");
    });
  });

  describe("a question that cannot be read", () => {
    it("says why, and reads it again", async () => {
      const daemon = await show(ROLLBACK, { [read(ROLLBACK)]: () => json(503, { error: "GitHub cannot be reached" }) });
      expect((await screen.findByRole("alert")).textContent).toBe("The question could not be read: GitHub cannot be reached");
      daemon.answer(read(ROLLBACK), says(ROLLBACK.told));
      press("Read it again");
      expect(await question()).toBeDefined();
    });

    it("shows what the Director asked, and says where the lines to answer with are", async () => {
      await show(ROLLBACK, { [read(ROLLBACK)]: () => json(503, { error: "the coordinator is on an older build" }) });
      await screen.findByRole("alert");
      expect(screen.getByText(ROLLBACK.told.questions[0].question)).toBeDefined();
      expect(screen.getByText(paragraph("The factory's comment on the issue gives the lines to paste on the pull request."))).toBeDefined();
      expect(screen.getByRole("link", { name: "issue" }).getAttribute("href")).toBe(ROLLBACK.told.issue_url);
      expect(screen.getByRole("link", { name: "pull request" }).getAttribute("href")).toBe(ROLLBACK.told.pr_url);
      expect(screen.queryByRole("form")).toBeNull();
    });

    it("says only what the daemon says when the run no longer waits", async () => {
      await show(ROLLBACK, { [read(ROLLBACK)]: () => json(409, { error: "run x no longer waits for an answer" }) });
      expect((await screen.findByRole("alert")).textContent).toBe("Run x no longer waits for an answer");
    });
  });
});
