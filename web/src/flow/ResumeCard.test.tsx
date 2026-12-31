import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { HeldUp } from "../api";
import type { AttentionItem } from "../attention/attention";
import { Shell, type ShellValue } from "../pages";
import { heldUp, ME } from "../test-fixtures";
import { fakeDaemon, json, renderApp, type Reply } from "../test-utils";
import { FlowCard } from "./FlowCard";
import { look } from "./look";
import type { FlowCard as Placed } from "./place";

const RUN = "o__r__42__1";
const RESUME = `POST /api/factory/runs/:id/resume`;
const FAILED = "Resume failed (gone): The conversation is gone. Set `factory:ready` to start a fresh run.";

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

const retry: AttentionItem = {
  id: `run_stuck:${RUN}`,
  kind: "run_stuck",
  project: "p0",
  machine: ME,
  machine_name: "foundry-studio",
  what: "Run stuck: o/r#42",
  todo: "",
  terminal: null,
  issue_url: null,
  pr_url: null,
  retryable: true,
};

const stuck = (extra: Partial<HeldUp> = {}): HeldUp => heldUp({ run: RUN, reason: "gate red three times", sessions: ["s1"], retryable: true, approved_at: "2026-12-01T00:00:00Z", ...extra });

const cardOf = (held: HeldUp, items: AttentionItem[] = [retry]): Placed => ({
  key: held.run,
  kind: "run",
  column: "need",
  project: "p0",
  issue: 42,
  title: "Fix login",
  run: { item: held, held: held.kind },
  resumable: true,
  workspaces: [],
  terminals: [],
  items,
  feedbackWaiting: false,
  dead: false,
  waitsForGateSlot: false,
  blocked: false,
});

let swap: (card: Placed) => void = () => {};

function Swappable({ first, times, onPick }: { first: Placed; times: number; onPick?: () => void }) {
  const [card, setCard] = useState(first);
  useEffect(() => {
    swap = setCard;
  }, []);
  return (
    <Shell.Provider value={shell}>
      {Array.from({ length: times }, (_, at) => (
        <FlowCard key={at} card={card} now={1_800_000_000_000} projects={[{ id: "p0", name: "foundry", repo: "https://github.com/o/r" }]} machines={[]} typical={undefined} onPick={onPick} />
      ))}
    </Shell.Provider>
  );
}

const show = (card: Placed, times = 1, onPick?: () => void) => renderApp(<Swappable first={card} times={times} onPick={onPick} />, "/");
const give = (held: HeldUp) => act(() => swap(cardOf(held)));

const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
const resume = () => screen.getByTestId<HTMLButtonElement>("resume-run");
const box = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Message for the resumed session" });
const actions = () => [...document.querySelectorAll("[data-actions] > *")].map((e) => e.textContent);

function open() {
  fireEvent.click(resume());
}

function send(message?: string) {
  open();
  if (message !== undefined) fireEvent.change(box(), { target: { value: message } });
  fireEvent.click(button("Resume now"));
}

const asked: Reply = () => json(200, { asked: true });

afterEach(() => vi.unstubAllGlobals());

describe("resume on a stuck run's card", () => {
  it("sits beside Retry, before the other actions, as a secondary button", async () => {
    fakeDaemon({});
    await show(cardOf(stuck()));
    expect(actions()).toEqual(["Retry", "Resume"]);
    expect(resume().className).toContain(look(false));
    expect(resume().disabled).toBe(false);
  });

  it("is there when the run has no Retry", async () => {
    fakeDaemon({});
    await show(cardOf(stuck({ retryable: false }), []));
    expect(actions()).toEqual(["Resume"]);
  });

  it.each([
    ["a stuck run with no session", stuck({ sessions: [] })],
    ["a run that needs information", stuck({ kind: "needs_info" })],
    ["a stuck run that cannot be retried and says why", stuck({ retryable: false, code: "text-changed-during-build" })],
    ["a stuck run with no recorded approval", stuck({ approved_at: null })],
    ["a stuck run whose machine is too old to send its approval", stuck({ approved_at: undefined })],
  ])("is not offered on %s", async (_, held) => {
    fakeDaemon({});
    await show(cardOf(held));
    expect(screen.queryByTestId("resume-run")).toBeNull();
  });

  it("is offered on a stuck run that says why and can be retried", async () => {
    fakeDaemon({});
    await show(cardOf(stuck({ code: "gate-no-change" })));
    expect(actions()).toEqual(["Retry", "Resume"]);
  });

  it("is not offered when the run's build session has no conversation to resume, and Retry still is", async () => {
    fakeDaemon({});
    await show({ ...cardOf(stuck()), resumable: undefined });
    expect(actions()).toEqual(["Retry"]);
  });

  it("sits beside the Retry of a Director draft", async () => {
    fakeDaemon({});
    const held = stuck({ draft: { kind: "stuck_retry", state: "drafted", retry: { reason: "failing on main too", checks: ["test (6)"], commit: "1ab261f" } } });
    await show(cardOf(held));
    const shown = actions();
    expect(shown).toContain("Retry");
    expect(shown.indexOf("Resume")).toBe(shown.indexOf("Retry") + 1);
  });

  it("opens a message box and sends nothing until Resume now", async () => {
    const daemon = fakeDaemon({ [RESUME]: asked });
    await show(cardOf(stuck()));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(resume().getAttribute("aria-expanded")).toBe("false");
    open();
    expect(resume().getAttribute("aria-expanded")).toBe("true");
    expect(document.activeElement).toBe(box());
    expect(daemon.reads.filter((r) => r.method === "POST")).toEqual([]);
    for (const name of ["Resume now", "Cancel"]) expect(button(name).className).toContain(look(false));
    fireEvent.click(button("Cancel"));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(document.activeElement).toBe(resume());
  });

  it("does not open the run's preview when the box's label is pressed", async () => {
    fakeDaemon({});
    const onPick = vi.fn();
    await show(cardOf(stuck()), 1, onPick);
    open();
    fireEvent.click(screen.getByText("Message for the resumed session"));
    expect(onPick).not.toHaveBeenCalled();
  });

  it("posts the message to the run's resume route, never to unsettle", async () => {
    const daemon = fakeDaemon({ [RESUME]: asked });
    await show(cardOf(stuck()));
    send("  Try the other login page. ");
    await waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toEqual([{ url: `/api/factory/runs/${RUN}/resume`, method: "POST", body: { message: "Try the other login page." } }]));
  });

  it("posts no message when the box is blank", async () => {
    const daemon = fakeDaemon({ [RESUME]: asked });
    await show(cardOf(stuck()));
    send("   ");
    await waitFor(() => expect(daemon.reads.filter((r) => r.method === "POST")).toEqual([{ url: `/api/factory/runs/${RUN}/resume`, method: "POST", body: undefined }]));
  });

  it("is off and reads Resuming… while the call runs", async () => {
    let answer: (r: Response) => void = () => {};
    const daemon = fakeDaemon({ [RESUME]: () => new Promise<Response>((done) => (answer = done)) });
    await show(cardOf(stuck()));
    open();
    const now = button("Resume now");
    fireEvent.click(now);
    fireEvent.click(now);
    await waitFor(() => expect(resume().textContent).toBe("Resuming…"));
    expect(resume().disabled).toBe(true);
    expect(resume().getAttribute("aria-busy")).toBe("true");
    answer(json(200, { asked: true }));
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe("Resume asked. The factory takes it up on its next pass."));
    expect(resume().disabled).toBe(true);
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(daemon.reads.filter((r) => r.method === "POST")).toHaveLength(1);
  });

  it.each(["the text of issue 42 changed since it was approved", "no run slot is free, so the resume was not asked; try again once one is"])("shows the refusal %s, keeps the message, and can ask again", async (reason) => {
    const answers = [() => json(409, { error: reason }), () => json(200, { asked: true })];
    const daemon = fakeDaemon({ [RESUME]: () => answers.shift()!() });
    await show(cardOf(stuck()));
    send("look again");
    expect((await screen.findByRole("alert")).textContent).toBe(reason);
    expect(resume().disabled).toBe(false);
    expect(button("Retry").disabled).toBe(false);
    expect(box().value).toBe("look again");
    fireEvent.click(button("Resume now"));
    await screen.findByRole("status");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(daemon.reads.filter((r) => r.method === "POST").map((r) => r.body)).toEqual([{ message: "look again" }, { message: "look again" }]);
  });

  it("drops a refusal when the box is cancelled", async () => {
    fakeDaemon({ [RESUME]: () => json(409, { error: "no" }) });
    await show(cardOf(stuck()));
    send();
    await screen.findByRole("alert");
    fireEvent.click(button("Cancel"));
    await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
  });

  it.each([
    ["the same card's next ask", [() => json(503, { error: "no slot" }), () => json(200, { asked: true })]],
    ["another viewer's ask", [() => json(503, { error: "no slot" })]],
  ])("does not bring an earlier refusal back when %s fails", async (_, answers) => {
    fakeDaemon({ [RESUME]: () => answers.shift()!() });
    await show(cardOf(stuck()));
    send();
    expect((await screen.findByRole("alert")).textContent).toBe("no slot");
    if (answers.length > 0) {
      fireEvent.click(button("Resume now"));
      await screen.findByRole("status");
    }
    give(stuck({ resume: { state: "starting", version: 5 } }));
    give(stuck({ reason: FAILED, resume: { state: "failed", version: 6 } }));
    expect(resume().disabled).toBe(false);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("is off and shows the ask's state while it is starting, with Retry left on", async () => {
    fakeDaemon({});
    await show(cardOf(stuck({ resume: { state: "starting", version: 3 } })));
    expect(resume().disabled).toBe(true);
    expect(resume().textContent).toBe("Resuming…");
    expect(screen.getByRole("status").textContent).toBe("Resume is starting. The run goes back to building once its session is up.");
    expect(button("Retry").disabled).toBe(false);
  });

  it("closes an open box when another viewer's ask starts, and keeps its message for the next time it is opened", async () => {
    fakeDaemon({});
    await show(cardOf(stuck()));
    open();
    fireEvent.change(box(), { target: { value: "use the new key" } });
    give(stuck({ resume: { state: "starting", version: 3 } }));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(resume().disabled).toBe(true);
    give(stuck({ reason: FAILED, resume: { state: "failed", version: 4 } }));
    expect(screen.queryByRole("textbox")).toBeNull();
    open();
    expect(box().value).toBe("use the new key");
  });

  it("shows a failed ask's cause with Resume and Retry both on", async () => {
    fakeDaemon({});
    await show(cardOf(stuck({ reason: FAILED, resume: { state: "failed", version: 4 } })));
    expect(document.querySelector("[data-run-text]")?.textContent).toContain("Resume failed (gone): The conversation is gone.");
    expect(resume().disabled).toBe(false);
    expect(resume().textContent).toBe("Resume");
    expect(button("Retry").disabled).toBe(false);
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("reads a resume state it does not know as none", async () => {
    fakeDaemon({});
    await show(cardOf(stuck({ resume: { state: "unknown", version: 4 } })));
    expect(resume().disabled).toBe(false);
  });

  it("stays off after an ask until a status newer than the ask says how it went", async () => {
    fakeDaemon({ [RESUME]: asked });
    await show(cardOf(stuck({ reason: FAILED, resume: { state: "failed", version: 4 } })));
    send();
    await screen.findByText("Resume asked. The factory takes it up on its next pass.");
    give(stuck({ reason: FAILED, resume: { state: "failed", version: 4 } }));
    expect(resume().disabled).toBe(true);
    give(stuck({ resume: { state: "starting", version: 5 } }));
    expect(screen.getByRole("status").textContent).toContain("Resume is starting.");
    give(stuck({ reason: FAILED, resume: { state: "failed", version: 6 } }));
    expect(resume().disabled).toBe(false);
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("is off on every surface that shows the run once one of them asked", async () => {
    fakeDaemon({ [RESUME]: asked });
    await show(cardOf(stuck()), 2);
    const first = within(screen.getAllByRole("article")[0]);
    fireEvent.click(first.getByTestId("resume-run"));
    fireEvent.click(first.getByRole("button", { name: "Resume now" }));
    await waitFor(() => expect(screen.getAllByTestId<HTMLButtonElement>("resume-run").map((b) => b.disabled)).toEqual([true, true]));
    expect(await screen.findAllByRole("status")).toHaveLength(2);
    cleanup();
  });
});
