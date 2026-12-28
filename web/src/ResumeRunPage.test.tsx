import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, HeldUp } from "./api";
import { emptyState, fleet } from "./fleet";
import { fieldLook } from "./Modal";
import { TerminalActions } from "./TerminalMenu";
import { TerminalPane } from "./TerminalPane";
import { factoryStatus, heldUp, ME, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp, withFleet } from "./test-utils";

const RUN = "o__r__12__1";
const RESUME = "POST /api/factory/runs/:id/resume";
const FEED = "GET /api/attention";

const stuck = (extra: Partial<HeldUp> = {}): HeldUp => heldUp({ run: RUN, kind: "stuck", reason: "gate red three times", sessions: ["s1"], retryable: true, approved_at: "2026-12-01T00:00:00Z", ...extra });

const ITEM = { id: `run_stuck:${RUN}`, kind: "run_stuck", project: "p1", machine: ME, machine_name: "studio", what: "Run stuck", todo: "", terminal: null, issue_url: null, pr_url: null, retryable: true };
const feed = () => json(200, { items: [ITEM] });
const dismissedFeed = () => json(200, { items: [], dismissed: [ITEM] });

const built = (run: string, extra: object = {}): AnyRecord =>
  ({
    kind: "session",
    owner: ME,
    version: 3,
    deleted: false,
    body: { id: "s1", workspace: "w1", terminal: "t1", model: "opus", state: "failed", name: null, since: Date.now(), conversation: "c1", run, ...extra },
  }) as AnyRecord;

const statusesOf = (held: HeldUp[]) => {
  const all = factoryStatus("p1", {});
  return { p1: { ...all.p1, held_up: held } };
};

function page(held: HeldUp[], { look, run = RUN, from = {}, dismissed = [] }: { look?: "flow"; run?: string; from?: object; dismissed?: string[] } = {}) {
  const records = [workspace(ME, "w1", "fac/12-1"), terminal(ME, "t1", "w1", "running", { deleted: true, version: 2 }), built(run, from)];
  const state = { ...emptyState, synced: true, records, factory: statusesOf(held), settings: settings({ dismissed }) };
  return renderApp(
    withFleet(
      <TerminalActions onOpen={vi.fn()} onBeside={vi.fn()} onSteps={vi.fn()} onChanges={vi.fn()} onFind={vi.fn()} onNewSession={vi.fn()}>
        <TerminalPane id="t1" running={false} name="opus" here look={look} />
      </TerminalActions>,
      { state, sent: state, machines: fleet(records, settings(), {}, [ME]) },
    ),
    "/terminals/t1",
  );
}

const posts = (daemon: ReturnType<typeof fakeDaemon>) => daemon.reads.filter((r) => r.method === "POST");
const resume = () => screen.getByTestId<HTMLButtonElement>("resume-run");
const names = () => [...document.querySelectorAll("[data-run-actions] > button")].map((b) => b.textContent);

afterEach(() => vi.unstubAllGlobals());

describe("a stuck build session's page", () => {
  it("shows why the run is stuck, with Retry and Resume, and no Forget", async () => {
    fakeDaemon({ [FEED]: feed });
    await page([stuck()]);
    const shown = within(screen.getByTestId("terminal-pane"));
    await waitFor(() => expect(names()).toEqual(["Retry", "Resume"]));
    expect(shown.getByText("gate red three times")).toBeTruthy();
    expect(shown.queryByText("Ended. It resumes through its run.")).toBeNull();
    expect(shown.queryByRole("button", { name: "Forget" })).toBeNull();
  });

  it("still offers Retry while the run's card is dismissed", async () => {
    const daemon = fakeDaemon({ [FEED]: dismissedFeed, "POST /api/attention/:id/retry": () => json(200, {}) });
    await page([stuck()], { dismissed: [`run_stuck:${RUN}`] });
    await waitFor(() => expect(names()).toEqual(["Retry", "Resume"]));
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(posts(daemon).map((r) => decodeURIComponent(r.url))).toEqual([`/api/attention/run_stuck:${RUN}/retry`]));
  });

  describe("when the Director asked a question", () => {
    const pr_url = "https://github.com/o/r/pull/9";
    const asked = (answer?: { kind: "settle"; text: string; by: string }) => stuck({ code: "arbiter-unsure", decision: { pr_url, questions: [{ id: "f3", question: "Is the risk accepted?", choices: [], ...(answer && { answer }) }] } });

    const stuckSince = (held_since: number) => ({ ...asked(), held_since });

    it("sends the person to the question on the board in place of Retry", async () => {
      fakeDaemon({ [FEED]: feed });
      await page([asked()]);
      const shown = within(screen.getByTestId("terminal-pane"));
      const said = await shown.findByText((_, node) => node?.tagName === "P" && node.textContent === "The Director asks a question. Answer it on the run's card on the Flow board, or on the pull request.");
      expect(within(said).getByRole("link", { name: "Flow board" }).getAttribute("href")).toBe(`/?card=${RUN}`);
      expect(within(said).getByRole("link", { name: "pull request" }).getAttribute("href")).toBe(pr_url);
      expect(names()).toEqual(["Resume"]);
    });

    it("links to the board and says to restore the card while it is dismissed", async () => {
      fakeDaemon({ [FEED]: dismissedFeed });
      const held = stuckSince(7);
      await page([held], { dismissed: [`run_stuck:${RUN}@7`] });
      const shown = within(screen.getByTestId("terminal-pane"));
      const said = await shown.findByText((_, node) => node?.tagName === "P" && node.textContent === "The Director asks a question. The run's card is dismissed: restore it in Need you on the Flow board to answer it there, or answer on the pull request.");
      expect(within(said).getByRole("link", { name: "Flow board" }).getAttribute("href")).toBe("/");
      expect(within(said).getByRole("link", { name: "pull request" }).getAttribute("href")).toBe(pr_url);
      expect(names()).toEqual(["Resume"]);
    });

    it("sends the person to the card again when a dismissed run is held once more", async () => {
      fakeDaemon({ [FEED]: feed });
      await page([stuckSince(8)], { dismissed: [`run_stuck:${RUN}@7`] });
      expect((await within(screen.getByTestId("terminal-pane")).findByRole("link", { name: "Flow board" })).getAttribute("href")).toBe(`/?card=${RUN}`);
    });

    it("offers Retry again once the question is answered", async () => {
      fakeDaemon({ [FEED]: feed });
      await page([asked({ kind: "settle", text: "Yes.", by: "ops" })]);
      await waitFor(() => expect(names()).toEqual(["Retry", "Resume"]));
      expect(screen.queryByText(/The Director asks a question/)).toBeNull();
    });
  });

  it("posts the message to the run's resume route, never to unsettle, and says it was asked", async () => {
    const daemon = fakeDaemon({ [FEED]: feed, [RESUME]: () => json(200, { asked: true }) });
    await page([stuck()]);
    fireEvent.click(resume());
    fireEvent.change(screen.getByRole("textbox", { name: "Message for the resumed session" }), { target: { value: "use the new key" } });
    fireEvent.click(screen.getByRole("button", { name: "Resume now" }));
    await screen.findByText("Resume asked. The factory takes it up on its next pass.");
    expect(posts(daemon)).toEqual([{ url: `/api/factory/runs/${RUN}/resume`, method: "POST", body: { message: "use the new key" } }]);
    expect(resume().disabled).toBe(true);
  });

  it("gives the message box the page's own field look and focus outline", async () => {
    fakeDaemon({ [FEED]: feed });
    await page([stuck()]);
    fireEvent.click(resume());
    const box = screen.getByRole("textbox", { name: "Message for the resumed session" });
    expect(box.className).toContain(fieldLook);
    expect(box.className).not.toContain("outline-none");
  });

  it("shows a refusal and can ask again", async () => {
    const reason = "no run slot is free, so the resume was not asked; try again once one is";
    fakeDaemon({ [FEED]: feed, [RESUME]: () => json(409, { error: reason }) });
    await page([stuck()]);
    fireEvent.click(resume());
    fireEvent.click(screen.getByRole("button", { name: "Resume now" }));
    expect((await screen.findByRole("alert")).textContent).toBe(reason);
    expect(resume().disabled).toBe(false);
  });

  it("is off and shows the ask's state while it is starting", async () => {
    fakeDaemon({ [FEED]: feed });
    await page([stuck({ resume: { state: "starting", version: 2 } })]);
    expect(resume().disabled).toBe(true);
    expect(screen.getByRole("status").textContent).toBe("Resume is starting. The run goes back to building once its session is up.");
  });

  it("shows a failed ask's cause with Resume and Retry both on", async () => {
    fakeDaemon({ [FEED]: feed });
    await page([stuck({ reason: "Resume failed (gone): The conversation is gone.", resume: { state: "failed", version: 2 } })]);
    expect(screen.getByText("Resume failed (gone): The conversation is gone.")).toBeTruthy();
    await waitFor(() => expect(names()).toEqual(["Retry", "Resume"]));
    expect(resume().disabled).toBe(false);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Retry" }).disabled).toBe(false);
  });

  it("sends Retry to the attention route and says so", async () => {
    const daemon = fakeDaemon({ [FEED]: feed, "POST /api/attention/:id/retry": () => new Response(null, { status: 204 }) });
    await page([stuck()]);
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    await screen.findByText("Retry sent. The factory takes the issue up on its next pass.");
    expect(posts(daemon).map((r) => decodeURIComponent(r.url))).toEqual([`/api/attention/run_stuck:${RUN}/retry`]);
  });

  it("shows why a Retry was refused, and leaves Retry on", async () => {
    fakeDaemon({ [FEED]: feed, "POST /api/attention/:id/retry": () => json(409, { error: "the run already moved on" }) });
    await page([stuck()]);
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect((await screen.findByRole("alert")).textContent).toBe("the run already moved on");
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Retry" }).disabled).toBe(false);
    expect(screen.queryByText(/^Retry sent\./)).toBeNull();
  });

  it("resumes the stuck run on the page of the attempt that replaced it", async () => {
    const next = "o__r__12__2";
    const daemon = fakeDaemon({ [RESUME]: () => json(200, { asked: true }) });
    await page([stuck()], { run: next, from: { resumed_from: "s0" } });
    fireEvent.click(resume());
    fireEvent.click(screen.getByRole("button", { name: "Resume now" }));
    await waitFor(() => expect(posts(daemon).map((r) => r.url)).toEqual([`/api/factory/runs/${RUN}/resume`]));
  });

  it("offers nothing on the page once the run is not stuck", async () => {
    fakeDaemon({ [FEED]: feed });
    await page([]);
    expect(screen.getByText("Ended. It resumes through its run.")).toBeTruthy();
    expect(screen.queryByTestId("resume-run")).toBeNull();
  });

  it("leaves the actions to the peek that shows the page", async () => {
    fakeDaemon({ [FEED]: feed });
    await page([stuck()], { look: "flow" });
    expect(screen.getByText("Ended. It resumes through its run.")).toBeTruthy();
    expect(screen.queryByTestId("resume-run")).toBeNull();
  });
});
