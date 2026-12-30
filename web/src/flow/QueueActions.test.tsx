import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveRun, Project } from "../api";
import type { MachineView } from "../fleet";
import type { RunQueue } from "../generated/wire";
import { button, primaryButton } from "../Modal";
import { liveRun, ME } from "../test-fixtures";
import { fakeDaemon, json } from "../test-utils";
import { FlowCard, MergeActions } from "./FlowCard";
import { look } from "./look";
import type { FlowCard as Placed } from "./place";
import { QueueActions } from "./QueueActions";

const PR = "https://github.com/o/r/pull/7";
const RUN = "o__r__42__1";
const HEAD = "1".repeat(40);
const NEXT_HEAD = "2".repeat(40);
const CHECK = { key: "path:.github/workflows/check.yml", text: "It changes the protected file .github/workflows/check.yml." };
const DOOR = { key: "door", text: "The review rated the change one-way." };
const PRESS = { key: "press", text: "Ready. Add it to the queue to merge it." };
const projects: Project[] = [{ id: "p0", name: "alpha", repo: "https://github.com/o/r" }];
const studio: MachineView = { id: ME, name: "foundry-studio", listed: true, status: "online", sample: null, workspaces: [] };

const testing: RunQueue = { state: "testing", head: HEAD, place: 1 };
const waiting: RunQueue = { state: "waiting", head: HEAD, place: 4 };
const person: RunQueue = { state: "person", head: HEAD, holds: [CHECK, DOOR] };
const out: RunQueue = { state: "out", head: HEAD, why: "lint has not finished" };
const unknown: RunQueue = { state: "unknown", head: HEAD };
const UNREAD = "A newer Foundry set this card's place in the queue, and this one cannot read it.";

function queued(queue: RunQueue | undefined, extra: Partial<LiveRun> = {}): Placed {
  const item = liveRun({ run: RUN, title: "Fix login", step: "pr-open", pr_url: PR, ...extra, ...(queue && { queue }) });
  return {
    key: item.run,
    kind: "run",
    column: "merge",
    project: "p0",
    issue: 42,
    issueUrl: "https://github.com/o/r/issues/42",
    title: item.title,
    prUrl: PR,
    run: { item },
    workspaces: [],
    terminals: [],
    items: [],
    feedbackWaiting: false,
    dead: false,
    waitsForGateSlot: false,
    blocked: false,
  };
}

function board(first: Placed, peek = false) {
  const client = new QueryClient({ defaultOptions: { mutations: { retry: false }, queries: { retry: false } } });
  const ui = (card: Placed) => (
    <QueryClientProvider client={client}>
      <FlowCard card={card} now={1_800_000_000_000} projects={projects} machines={[studio]} typical={undefined} />
      {peek && (
        <aside>
          <MergeActions card={card} projects={projects} peek />
        </aside>
      )}
    </QueryClientProvider>
  );
  const { rerender } = render(ui(first));
  return { arrives: (next: Placed) => rerender(ui(next)) };
}

const card = () => screen.getByRole("article");
const drawer = () => screen.getByRole("complementary");
const line = (scope = card()) => scope.querySelector("[data-queue-line]");
const press = (name: string, scope = card()) => within(scope).getByRole<HTMLButtonElement>("button", { name });
const missing = (name: string, scope = card()) => within(scope).queryByRole("button", { name });
const dialog = () => screen.getByRole("dialog", { name: "Add PR #7 to the queue?" });
const POST = `/api/factory/runs/${RUN}/queue`;

function unanswered() {
  let answer: (reply: Response) => void = () => {};
  const reply = new Promise<Response>((resolve) => (answer = resolve));
  return { reply, answer: (r: Response) => answer(r) };
}

beforeEach(() => {
  fakeDaemon({});
});

afterEach(() => vi.unstubAllGlobals());

describe("a queued card's line", () => {
  it.each([
    ["testing", testing, "Testing · 1 in the queue"],
    ["waiting with a reason", { ...waiting, why: "unblocks 3 issues" }, "4 in the queue · unblocks 3 issues"],
    ["waiting with no reason", waiting, "4 in the queue"],
    ["one hold", { ...person, holds: [CHECK] }, `Waits for you: ${CHECK.text}`],
    ["every hold", person, `Waits for you: ${CHECK.text} ${DOOR.text}`],
    ["only the press it waits for", { ...person, holds: [PRESS] }, "Ready. Add it to the queue to merge it."],
    ["another reason beside the press", { ...person, holds: [PRESS, CHECK] }, `Waits for you: ${CHECK.text}`],
    ["out", out, "Not in the queue: lint has not finished"],
    ["a state from a newer Foundry", unknown, UNREAD],
    ["a state from a newer Foundry, whatever else it says", { ...unknown, place: 2, why: "a reason", next: true, holds: [CHECK] }, UNREAD],
  ] as [string, RunQueue, string][])("reads %s", (_name, queue, words) => {
    board(queued(queue));
    expect(line()?.textContent).toBe(words);
  });

  it.each([
    ["testing with no place", { state: "testing", head: HEAD }, "Testing"],
    ["waiting with no place", { state: "waiting", head: HEAD, why: "unblocks 3 issues" }, "In the queue · unblocks 3 issues"],
    ["a person's card with no hold", { state: "person", head: HEAD }, "Waits for you"],
    ["out with no reason", { state: "out", head: HEAD }, "Not in the queue"],
  ] as [string, RunQueue, string][])("leaves out what the daemon did not say: %s", (_name, queue, words) => {
    board(queued(queue));
    expect(line()?.textContent).toBe(words);
  });

  it("is in warn only on a card that waits for a person", () => {
    const { arrives } = board(queued(person));
    expect(line()?.className).toContain("text-(--flow-warn)");
    for (const queue of [testing, waiting, out, unknown]) {
      arrives(queued(queue));
      expect(line()?.className).toContain("text-(--flow-muted)");
    }
  });
});

describe("a queued card has no Merge", () => {
  const today = { merge_note: "Not merged by the factory: a seat rated the risk medium.", merge_blocked: "Checks still running" };

  it.each([
    ["testing", testing],
    ["waiting", waiting],
    ["person", person],
    ["out", out],
    ["in a state from a newer Foundry", unknown],
  ] as [string, RunQueue][])("shows Open PR and no Merge while %s, on a conflicting pull request too", (_name, queue) => {
    const { arrives } = board(queued(queue));
    for (const extra of [{}, { conflict: true }, today]) {
      arrives(queued(queue, extra));
      expect(missing("Merge")).toBeNull();
      const open = within(card()).getByRole("link", { name: "Open PR" });
      expect(open.getAttribute("href")).toBe(PR);
      expect(open.className).toBe(look(false));
      expect(within(card()).queryByText(today.merge_blocked)).toBeNull();
      expect(card().querySelector("[data-merge-note]")).toBeNull();
    }
  });

  it("offers no queue button in a state from a newer Foundry, on the card or in the peek", () => {
    board(queued({ ...unknown, place: 2, holds: [CHECK] }, { conflict: true }), true);
    for (const scope of [card(), drawer()]) {
      expect(line(scope)?.textContent).toBe(UNREAD);
      expect(within(scope).getByRole("link", { name: "Open PR" }).getAttribute("href")).toBe(PR);
      for (const name of ["Add to queue", "Merge next", "Marked to merge next", "Take out of the queue", "Merge", "Resolve conflicts"]) expect(missing(name, scope)).toBeNull();
    }
  });

  it("closes an open Merge dialog when the queue takes the card, and does not open it again once the queue is off", () => {
    const { arrives } = board(queued(undefined));
    fireEvent.click(press("Merge"));
    expect(screen.getByRole("dialog", { name: "Merge PR #7?" })).toBeDefined();
    arrives(queued(waiting));
    expect(screen.queryByRole("dialog")).toBeNull();
    arrives(queued(undefined));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(press("Merge").disabled).toBe(false);
  });

  it("offers a card out of the queue no button but Open PR", () => {
    board(queued(out), true);
    const actions = [card(), drawer()].map((scope) => scope.querySelector("[data-actions]") as HTMLElement);
    for (const scope of actions) {
      expect(within(scope).queryAllByRole("button")).toEqual([]);
      expect(within(scope).getByRole("link", { name: "Open PR" })).toBeDefined();
    }
  });
});

describe("Add to queue", () => {
  it("is only on a card that waits for a person", () => {
    const { arrives } = board(queued(person));
    expect(press("Add to queue").className).toContain("bg-(--flow-ok)");
    for (const queue of [testing, waiting, out]) {
      arrives(queued(queue));
      expect(missing("Add to queue")).toBeNull();
    }
  });

  it("asks first, listing each hold with what Merge's dialog shows, and Cancel sends nothing", async () => {
    const daemon = fakeDaemon({ "/api/factory/runs/:id/pull": () => json(404, { error: "no pull" }), "POST /api/factory/runs/:id/pull": () => json(404, { error: "no pull" }) });
    board(queued(person));
    fireEvent.click(press("Add to queue"));
    expect(within(dialog()).getByText("Fix login")).toBeDefined();
    expect(within(within(dialog()).getByRole("list", { name: "What this lets through" })).getAllByRole("listitem").map((li) => li.textContent)).toEqual([CHECK.text, DOOR.text]);
    expect(dialog().querySelector("[data-merge-check]")).not.toBeNull();
    expect(press("Cancel", dialog()).className).toBe(button);
    expect(press("Add to queue", dialog()).className).toBe(primaryButton);
    fireEvent.click(press("Cancel", dialog()));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(daemon.calls).toEqual([]);
  });

  it("lists nothing to let through when it waits only for the press, and sends that press", async () => {
    const daemon = fakeDaemon({}, json(200, {}));
    board(queued({ ...person, holds: [PRESS] }));
    fireEvent.click(press("Add to queue"));
    expect(within(dialog()).getByText("Fix login")).toBeDefined();
    expect(within(dialog()).queryByRole("list", { name: "What this lets through" })).toBeNull();
    expect(within(dialog()).queryByText(PRESS.text)).toBeNull();
    fireEvent.click(press("Add to queue", dialog()));
    await waitFor(() => expect(daemon.calls).toHaveLength(1));
    expect(daemon.calls[0]).toEqual({ url: POST, method: "POST", body: { do: "add", head: HEAD, waives: [PRESS.key] } });
  });

  it("sends the head and the holds the dialog showed, not the ones that arrived while it was open", async () => {
    const daemon = fakeDaemon({}, json(200, {}));
    const { arrives } = board(queued({ ...person, holds: [CHECK] }));
    fireEvent.click(press("Add to queue"));
    arrives(queued({ state: "person", head: NEXT_HEAD, holds: [DOOR, CHECK] }));
    expect(within(dialog()).queryByText(DOOR.text)).toBeNull();
    expect(within(dialog()).getByText(CHECK.text)).toBeDefined();
    fireEvent.click(press("Add to queue", dialog()));
    await waitFor(() => expect(daemon.calls).toHaveLength(1));
    expect(daemon.calls[0]).toEqual({ url: POST, method: "POST", body: { do: "add", head: HEAD, waives: [CHECK.key] } });
  });

  it("takes the newer head and holds when it is opened again", async () => {
    const daemon = fakeDaemon({}, json(200, {}));
    const { arrives } = board(queued({ ...person, holds: [CHECK] }));
    fireEvent.click(press("Add to queue"));
    fireEvent.click(press("Cancel", dialog()));
    arrives(queued({ state: "person", head: NEXT_HEAD, holds: [DOOR] }));
    fireEvent.click(press("Add to queue"));
    fireEvent.click(press("Add to queue", dialog()));
    await waitFor(() => expect(daemon.calls.map((c) => c.body)).toEqual([{ do: "add", head: NEXT_HEAD, waives: [DOOR.key] }]));
  });

  it("closes the dialog when the card stops waiting for a person", () => {
    const { arrives } = board(queued(person));
    fireEvent.click(press("Add to queue"));
    arrives(queued(waiting));
    expect(screen.queryByRole("dialog")).toBeNull();
    arrives(queued(person));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("reads Adding… while the post is unanswered, then Added until the queue moves the card", async () => {
    const { reply, answer } = unanswered();
    fakeDaemon({}, reply);
    const { arrives } = board(queued(person));
    fireEvent.click(press("Add to queue"));
    fireEvent.click(press("Add to queue", dialog()));
    await waitFor(() => expect(press("Adding…").disabled).toBe(true));
    expect(screen.queryByRole("dialog")).toBeNull();
    answer(json(200, {}));
    await waitFor(() => expect(press("Added").disabled).toBe(true));
    arrives(queued({ ...person, head: NEXT_HEAD }));
    expect(press("Add to queue").disabled).toBe(false);
  });

  it("shows the server's words when it refuses, and can be pressed again", async () => {
    const words = "the pull request has a newer commit than the one you were shown";
    const daemon = fakeDaemon({}, json(409, { error: words }), json(200, {}));
    board(queued(person));
    fireEvent.click(press("Add to queue"));
    fireEvent.click(press("Add to queue", dialog()));
    const alert = await within(card()).findByRole("alert");
    expect(alert.textContent).toBe(words);
    expect(alert.className).toContain("text-(--flow-err)");
    expect(press("Add to queue").disabled).toBe(false);
    fireEvent.click(press("Add to queue"));
    expect(screen.queryByRole("alert", { hidden: true })).toBeNull();
    fireEvent.click(press("Add to queue", dialog()));
    await waitFor(() => expect(press("Added").disabled).toBe(true));
    expect(daemon.calls).toHaveLength(2);
  });
});

describe("Merge next", () => {
  it("is only on a waiting card, and posts at once", async () => {
    const daemon = fakeDaemon({}, json(200, {}));
    const { arrives } = board(queued(testing));
    expect(missing("Merge next")).toBeNull();
    for (const queue of [person, out]) {
      arrives(queued(queue));
      expect(missing("Merge next")).toBeNull();
    }
    arrives(queued(waiting));
    fireEvent.click(press("Merge next"));
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(press("Marked to merge next").disabled).toBe(true));
    expect(daemon.calls).toEqual([{ url: POST, method: "POST", body: { do: "next" } }]);
  });

  it("says a card is already marked, and cannot mark it again", () => {
    const daemon = fakeDaemon({});
    board(queued({ ...waiting, next: true }));
    expect(missing("Merge next")).toBeNull();
    const marked = press("Marked to merge next");
    expect(marked.disabled).toBe(true);
    fireEvent.click(marked);
    expect(daemon.calls).toEqual([]);
  });

  it("reads Marking… while the post is unanswered, and shows a refusal in the server's words", async () => {
    const { reply, answer } = unanswered();
    fakeDaemon({}, reply);
    board(queued(waiting));
    fireEvent.click(press("Merge next"));
    await waitFor(() => expect(press("Marking…").disabled).toBe(true));
    answer(json(409, { error: "this pull request is already being tested" }));
    expect((await within(card()).findByRole("alert")).textContent).toBe("this pull request is already being tested");
    expect(press("Merge next").disabled).toBe(false);
  });

  it("can be pressed again once the mark it made is gone", async () => {
    fakeDaemon({}, json(200, {}));
    const { arrives } = board(queued(waiting));
    fireEvent.click(press("Merge next"));
    await waitFor(() => expect(press("Marked to merge next").disabled).toBe(true));
    arrives(queued({ ...waiting, next: true, place: 2 }));
    expect(press("Marked to merge next").disabled).toBe(true);
    await act(async () => {});
    arrives(queued(waiting));
    expect(press("Merge next").disabled).toBe(false);
  });
});

describe("Take out of the queue", () => {
  const NAME = "Take out of the queue";

  it.each([
    ["testing", testing],
    ["waiting", waiting],
  ] as [string, RunQueue][])("is in the peek of a %s card and not on the card, and posts at once", async (_name, queue) => {
    const daemon = fakeDaemon({}, json(200, {}));
    board(queued(queue), true);
    expect(missing(NAME)).toBeNull();
    expect(within(drawer()).getByRole("link", { name: "Open PR" })).toBeDefined();
    fireEvent.click(press(NAME, drawer()));
    await waitFor(() => expect(press("Taken out", drawer()).disabled).toBe(true));
    expect(daemon.calls).toEqual([{ url: POST, method: "POST", body: { do: "take-out" } }]);
  });

  it.each([
    ["person", person],
    ["out", out],
  ] as [string, RunQueue][])("is not in the peek of a card in %s", (_name, queue) => {
    board(queued(queue), true);
    expect(missing(NAME, drawer())).toBeNull();
  });

  it("holds Merge next while it is sent, and shows a refusal on the card and in the peek until the card leaves the queue", async () => {
    const { reply, answer } = unanswered();
    fakeDaemon({}, reply);
    const { arrives } = board(queued(waiting), true);
    fireEvent.click(press(NAME, drawer()));
    await waitFor(() => expect(press("Taking out…", drawer()).disabled).toBe(true));
    expect(press("Merge next").disabled).toBe(true);
    expect(press("Merge next", drawer()).disabled).toBe(true);
    answer(json(409, { error: "this run is not in the queue" }));
    for (const scope of [card(), drawer()]) expect((await within(scope).findByRole("alert")).textContent).toBe("this run is not in the queue");
    expect(press(NAME, drawer()).disabled).toBe(false);
    arrives(queued(person));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("can be pressed again when the queue moved the card before the answer came", async () => {
    const { reply, answer } = unanswered();
    fakeDaemon({}, reply);
    const { arrives } = board(queued(testing), true);
    fireEvent.click(press(NAME, drawer()));
    await waitFor(() => expect(press("Taking out…", drawer()).disabled).toBe(true));
    arrives(queued(waiting));
    expect(press("Taking out…", drawer()).disabled).toBe(true);
    answer(json(200, {}));
    await waitFor(() => expect(press(NAME, drawer()).disabled).toBe(false));
    expect(press("Merge next").disabled).toBe(false);
  });

  it("leaves Merge next open once it is done, and the other way round", async () => {
    fakeDaemon({}, json(200, {}), json(200, {}));
    board(queued(waiting), true);
    fireEvent.click(press("Merge next"));
    await waitFor(() => expect(press("Marked to merge next").disabled).toBe(true));
    expect(press(NAME, drawer()).disabled).toBe(false);
    fireEvent.click(press(NAME, drawer()));
    await waitFor(() => expect(press("Taken out", drawer()).disabled).toBe(true));
    expect(press("Marked to merge next").disabled).toBe(true);
  });
});

describe("Resolve conflicts on out and person cards", () => {
  const NAME = "Resolve conflicts";
  const RESOLVE = `/api/factory/runs/${RUN}/resolve-conflicts`;
  const REFUSAL = "this run is not waiting for merge";
  const conflicting = (queue: RunQueue) => queued(queue, { conflict: true });
  const scopes = () => [card(), drawer()];
  const actions = (scope: HTMLElement) => [...(scope.querySelector("[data-actions]") as HTMLElement).children].map((child) => child.textContent);
  const OFFERS = [
    ["out", out, [NAME, "Open PR"]],
    ["person", person, ["Add to queue", NAME, "Open PR"]],
  ] as [string, RunQueue, string[]][];

  it.each(OFFERS)("is on the card and in the peek of a conflicting pull request in %s", (_name, queue, buttons) => {
    board(conflicting(queue), true);
    for (const scope of scopes()) {
      expect(actions(scope)).toEqual(buttons);
      const resolve = press(NAME, scope);
      expect(resolve.className).toBe(`${look(true)} gap-1.5 disabled:opacity-60`);
      expect(resolve.disabled).toBe(false);
      expect(resolve.querySelector("svg[data-icon='git-pull-request-arrow']")).not.toBeNull();
    }
  });

  it.each([
    ["testing", testing],
    ["waiting", waiting],
    ["a state from a newer Foundry", unknown],
  ] as [string, RunQueue][])("is not on a conflicting pull request in %s", (_name, queue) => {
    board(conflicting(queue), true);
    for (const scope of scopes()) expect(missing(NAME, scope)).toBeNull();
  });

  it.each(OFFERS)("is not on a pull request in %s that does not conflict", (_name, queue, buttons) => {
    const { arrives } = board(queued(queue), true);
    for (const extra of [{}, { conflict: false }]) {
      arrives(queued(queue, extra));
      for (const scope of scopes()) expect(actions(scope)).toEqual(buttons.filter((name) => name !== NAME));
    }
  });

  it.each(OFFERS)("is not in %s when QueueActions is not told of a conflict", (_name, queue) => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <QueueActions run={RUN} queue={queue} url={PR} pr={7} title="Fix login" peek check={null} />
      </QueryClientProvider>,
    );
    expect(screen.getByRole("link", { name: "Open PR" })).toBeDefined();
    expect(screen.queryByRole("button", { name: NAME })).toBeNull();
  });

  it.each(OFFERS)("posts at once from a card in %s, and reads Resolving… then Session asked on the card and in the peek", async (_name, queue) => {
    const { reply, answer } = unanswered();
    const daemon = fakeDaemon({}, reply);
    board(conflicting(queue), true);
    fireEvent.click(press(NAME, drawer()));
    expect(screen.queryByRole("dialog")).toBeNull();
    for (const scope of scopes()) await waitFor(() => expect(press("Resolving…", scope).disabled).toBe(true));
    answer(json(200, { asked: true }));
    for (const scope of scopes()) await waitFor(() => expect(press("Session asked", scope).disabled).toBe(true));
    fireEvent.click(press("Session asked"));
    expect(daemon.calls.map((c) => [c.method, c.url])).toEqual([["POST", RESOLVE]]);
  });

  it.each(OFFERS)("shows a refusal on the card and in the peek of a card in %s, and clears it on a retry", async (_name, queue) => {
    const { reply, answer } = unanswered();
    const daemon = fakeDaemon({}, json(409, { error: REFUSAL }), reply);
    board(conflicting(queue), true);
    fireEvent.click(press(NAME));
    for (const scope of scopes()) {
      const alert = await within(scope).findByRole("alert");
      expect(alert.textContent).toBe(REFUSAL);
      expect(alert.className).toContain("text-(--flow-err)");
      expect(press(NAME, scope).disabled).toBe(false);
    }
    fireEvent.click(press(NAME, drawer()));
    for (const scope of scopes()) await waitFor(() => expect(press("Resolving…", scope).disabled).toBe(true));
    expect(screen.queryByRole("alert")).toBeNull();
    answer(json(200, { asked: true }));
    for (const scope of scopes()) await waitFor(() => expect(press("Session asked", scope).disabled).toBe(true));
    expect(daemon.calls.map((c) => c.url)).toEqual([RESOLVE, RESOLVE]);
  });

  it("keeps Session asked when the queue moves the card from out to person", async () => {
    fakeDaemon({}, json(200, { asked: true }));
    const { arrives } = board(conflicting(out), true);
    fireEvent.click(press(NAME));
    await waitFor(() => expect(press("Session asked").disabled).toBe(true));
    arrives(conflicting(person));
    for (const scope of scopes()) expect(press("Session asked", scope).disabled).toBe(true);
  });

  it.each([
    ["was asked for", () => json(200, { asked: true }), "Session asked", 0],
    ["was refused", () => json(409, { error: REFUSAL }), NAME, 1],
  ] as [string, () => Response, string, number][])("forgets a press that %s once the card stops offering it", async (_name, reply, reads, alerts) => {
    fakeDaemon({}, reply());
    const { arrives } = board(conflicting(out), true);
    fireEvent.click(press(NAME));
    await waitFor(() => expect(within(drawer()).queryAllByRole("alert")).toHaveLength(alerts));
    await waitFor(() => expect(press(reads)).toBeDefined());
    arrives(queued(out));
    for (const scope of scopes()) expect(actions(scope)).toEqual(["Open PR"]);
    expect(screen.queryByRole("alert")).toBeNull();
    arrives(conflicting(out));
    for (const scope of scopes()) expect(press(NAME, scope).disabled).toBe(false);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it.each([
    ["is asked for once the queue moves on", conflicting(waiting), () => json(200, { asked: true })],
    ["is asked for once the conflict clears", queued(out), () => json(200, { asked: true })],
    ["is refused once the queue moves on", conflicting(waiting), () => json(409, { error: REFUSAL })],
  ] as [string, Placed, () => Response][])("forgets a press that %s", async (_name, without, settles) => {
    const { reply, answer } = unanswered();
    fakeDaemon({}, reply);
    const { arrives } = board(conflicting(out), true);
    fireEvent.click(press(NAME));
    for (const scope of scopes()) await waitFor(() => expect(press("Resolving…", scope)).toBeDefined());
    arrives(without);
    for (const scope of scopes()) expect(missing("Resolving…", scope)).toBeNull();
    await act(async () => {
      answer(settles());
      await new Promise((r) => setTimeout(r, 20));
    });
    arrives(conflicting(out));
    for (const scope of scopes()) expect(press(NAME, scope).disabled).toBe(false);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps a press that is still unanswered when the card offers it again", async () => {
    const { reply, answer } = unanswered();
    fakeDaemon({}, reply);
    const { arrives } = board(conflicting(out), true);
    fireEvent.click(press(NAME));
    for (const scope of scopes()) await waitFor(() => expect(press("Resolving…", scope)).toBeDefined());
    arrives(conflicting(waiting));
    arrives(conflicting(out));
    for (const scope of scopes()) expect(press("Resolving…", scope).disabled).toBe(true);
    answer(json(200, { asked: true }));
    for (const scope of scopes()) await waitFor(() => expect(press("Session asked", scope).disabled).toBe(true));
  });

  it("keeps its refusal apart from Add to queue's on a person card", async () => {
    const QUEUE_REFUSAL = "The queue is paused.";
    const { reply, answer } = unanswered();
    fakeDaemon({}, json(409, { error: QUEUE_REFUSAL }), json(409, { error: REFUSAL }), reply);
    board(conflicting(person));
    const alerts = () => screen.queryAllByRole("alert").map((a) => a.textContent);
    fireEvent.click(press("Add to queue"));
    fireEvent.click(within(dialog()).getByRole("button", { name: "Add to queue" }));
    await waitFor(() => expect(alerts()).toEqual([QUEUE_REFUSAL]));
    expect(press(NAME).disabled).toBe(false);
    fireEvent.click(press(NAME));
    await waitFor(() => expect(alerts()).toEqual([QUEUE_REFUSAL, REFUSAL]));
    expect(press("Add to queue").disabled).toBe(false);
    fireEvent.click(press(NAME));
    await waitFor(() => expect(press("Resolving…").disabled).toBe(true));
    expect(alerts()).toEqual([QUEUE_REFUSAL]);
    expect(press("Add to queue").disabled).toBe(false);
    await act(async () => answer(json(200, { asked: true })));
  });
});
