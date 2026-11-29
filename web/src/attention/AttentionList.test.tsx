import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { json, renderApp } from "../test-utils";
import type { AttentionItem } from "./attention";
import { ATTENTION_EVERY, AttentionList, FleetAlerts, useFleetAlerts } from "./AttentionList";

const waiting: AttentionItem = {
  id: "session_waiting:s1",
  kind: "session_waiting",
  machine: "m1",
  machine_name: "trilogy-mac",
  what: "A session in fix login on trilogy-mac is waiting for you",
  todo: "Open its terminal and answer it",
  terminal: "t1",
  issue_url: null,
  pr_url: null,
};

const offline: AttentionItem = {
  id: "machine_offline:m3",
  kind: "machine_offline",
  machine: "m3",
  machine_name: "build-box",
  what: "build-box has not been heard from for 15 seconds",
  todo: "Check that it is on, on the tailnet and running foundryd",
  terminal: null,
  issue_url: null,
  pr_url: null,
};

const overwritten: AttentionItem = {
  id: "setting_overwritten:project:p1",
  kind: "setting_overwritten",
  machine: "m2",
  machine_name: "this-mac",
  what: "Two sides of a split both edited the project foundry; the edit made on this-mac was replaced",
  todo: "Check it holds what you want, then dismiss this",
  terminal: null,
  issue_url: null,
  pr_url: null,
};

const setupFailed: AttentionItem = {
  id: "setup_failed:w1",
  kind: "setup_failed",
  machine: "m1",
  machine_name: "trilogy-mac",
  what: "The setup of /factory-build on trilogy-mac failed (exit code 101)",
  todo: "Read its setup terminal, fix the workspace by hand, then close that terminal",
  terminal: "t9",
  issue_url: null,
  pr_url: null,
};

type Request = { url: string; method: string };

let lists: AttentionItem[][];
let dismissAnswer: (url: string) => Response;
let closeAnswer: () => Response;
let retryAnswer: (url: string) => Response | Promise<Response>;
let requests: Request[];

beforeEach(() => {
  lists = [[]];
  requests = [];
  dismissAnswer = () => new Response(null, { status: 204 });
  closeAnswer = () => new Response(null, { status: 204 });
  retryAnswer = () => new Response(null, { status: 204 });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      requests.push({ url, method: init.method ?? "GET" });
      if (url === "/api/attention") return json(200, { items: lists.length > 1 ? lists.shift() : lists[0] });
      if (url.endsWith("/dismiss")) return dismissAnswer(url);
      if (url.endsWith("/close")) return closeAnswer();
      if (url.endsWith("/retry")) return retryAnswer(url);
      throw new Error(`unexpected request ${url}`);
    }),
  );
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const reads = () => requests.filter((r) => r.url === "/api/attention").length;

describe("AttentionList", () => {
  it("shows nothing while nothing needs attention", async () => {
    const { container } = await renderApp(<AttentionList />);
    await waitFor(() => expect(reads()).toBe(1));
    expect(container.querySelector("section")).toBeNull();
  });

  it("says it could not check, rather than showing nothing, when the list cannot be read", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(500, { error: "the store cannot be read" })));
    await renderApp(<AttentionList />);
    const list = await screen.findByRole("region", { name: "Needs attention" });
    expect(list.textContent).toBe("Could not check what needs attention: the store cannot be read. It tries again every 10 seconds.");
  });

  it("shows each item with what happened, what to do and its machine", async () => {
    lists = [[offline, overwritten]];
    await renderApp(<AttentionList />);
    const list = await screen.findByRole("region", { name: "Needs attention" });
    expect(within(list).getByRole("button", { name: /2 need attention/ })).toBeTruthy();
    for (const item of [offline, overwritten]) {
      expect(within(list).getByText(item.what)).toBeTruthy();
      expect(within(list).getByText(item.todo)).toBeTruthy();
      expect(within(list).getByText(item.machine_name)).toBeTruthy();
    }
    expect(within(list).getByText("Machine offline")).toBeTruthy();
    expect(within(list).getByText("Setting overwritten")).toBeTruthy();
  });

  it("draws a command the daemon quotes in backticks as code, without the backticks", async () => {
    const gateway = { ...offline, id: "gateway_unhealthy:m1", kind: "gateway_unhealthy", what: "The gateway cannot be checked", todo: "Run `foundryd secret set gateway-management` on it" };
    lists = [[gateway]];
    await renderApp(<AttentionList />);
    const list = await screen.findByRole("region", { name: "Needs attention" });
    const command = await within(list).findByText("foundryd secret set gateway-management");
    expect(command.tagName).toBe("CODE");
    expect(list.textContent).not.toContain("`");
  });

  it("shows a new item within 5 seconds of it being raised", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    lists = [[], [offline]];
    await renderApp(<AttentionList />);
    await waitFor(() => expect(reads()).toBe(1));
    expect(screen.queryByText(offline.what)).toBeNull();
    expect(ATTENTION_EVERY).toBeLessThan(5000);
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    expect(await screen.findByText(offline.what)).toBeTruthy();
  });

  it("links an item to its terminal", async () => {
    lists = [[setupFailed]];
    await renderApp(<AttentionList />);
    const link = await screen.findByRole("link", { name: "Open terminal" });
    expect(link.getAttribute("href")).toBe("/terminals/t9");
  });

  it("leaves a session's question, stall or failure to the strip that leads to it and the board's lane, listing only the rest", async () => {
    const stuck = { ...waiting, id: "session_stuck:s2", kind: "session_stuck", terminal: "t2" };
    const failed = { ...waiting, id: "session_failed:s3", kind: "session_failed", terminal: "t3" };
    lists = [[waiting, stuck, failed, offline]];
    await renderApp(<AttentionList />);
    const list = await screen.findByRole("region", { name: "Needs attention" });
    expect(within(list).getByRole("button", { name: /1 needs attention/ })).toBeTruthy();
    expect(within(list).getByText(offline.what)).toBeTruthy();
    expect(within(list).queryByText(waiting.what)).toBeNull();
    expect(within(list).queryByRole("link", { name: "Open terminal" })).toBeNull();
  });

  it("shows nothing while only sessions need you", async () => {
    lists = [[waiting]];
    const { container } = await renderApp(<AttentionList />);
    await waitFor(() => expect(reads()).toBe(1));
    expect(container.querySelector("section")).toBeNull();
  });

  it("offers dismiss only on a setting overwritten item, and reads the list again after it", async () => {
    lists = [[offline, overwritten], []];
    await renderApp(<AttentionList />);
    const dismiss = await screen.findByRole("button", { name: "Dismiss" });
    expect(screen.getAllByRole("button", { name: "Dismiss" })).toHaveLength(1);
    fireEvent.click(dismiss);
    await waitFor(() => expect(screen.queryByRole("region", { name: "Needs attention" })).toBeNull());
    expect(requests).toContainEqual({ url: "/api/attention/setting_overwritten%3Aproject%3Ap1/dismiss", method: "POST" });
  });

  it("does not say back on factory:ready after a dismissal or a closed setup terminal", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    lists = [[overwritten, setupFailed]];
    await renderApp(<AttentionList />);
    fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }));
    fireEvent.click(screen.getByRole("button", { name: "Close terminal" }));
    await waitFor(() => expect(requests.filter((r) => r.method === "POST")).toHaveLength(2));
    const before = reads();
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    await waitFor(() => expect(reads()).toBeGreaterThan(before));
    expect(screen.getByText(overwritten.what)).toBeTruthy();
    expect(screen.queryByText("Back on factory:ready. The factory claims it on its next pass.")).toBeNull();
    expect(screen.getByRole("button", { name: "Dismiss" })).toBeTruthy();
  });

  it("says why a dismissal failed", async () => {
    lists = [[overwritten]];
    dismissAnswer = () => json(503, { error: "no link to m3, the acting coordinator, is open, so the edit was not sent" });
    await renderApp(<AttentionList />);
    fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }));
    expect((await screen.findByRole("alert")).textContent).toContain("no link to m3");
    expect(screen.getByText(overwritten.what)).toBeTruthy();
  });

  const runStuck: AttentionItem = {
    id: "run_stuck:tc__people-hub__7__1",
    kind: "run_stuck",
    machine: "m1",
    machine_name: "trilogy-mac",
    what: "The factory's run of tc/people-hub#7 is stuck: make check fails on main",
    todo: "Fix the cause, then retry",
    terminal: null,
    issue_url: "https://github.com/tc/people-hub/issues/7",
    pr_url: null,
    retryable: true,
  };

  it("offers retry only on a run stuck item, and reads the list again after it", async () => {
    lists = [[offline, runStuck], [offline]];
    await renderApp(<AttentionList />);
    const retry = await screen.findByRole("button", { name: "Retry" });
    expect(screen.getAllByRole("button", { name: "Retry" })).toHaveLength(1);
    fireEvent.click(retry);
    await waitFor(() => expect(screen.queryByText(runStuck.what)).toBeNull());
    expect(requests).toContainEqual({ url: "/api/attention/run_stuck%3Atc__people-hub__7__1/retry", method: "POST" });
  });

  it("offers no retry on a run stuck item that stopped on its issue text, and keeps its issue link", async () => {
    const onText: AttentionItem = {
      ...runStuck,
      what: "The factory's run of tc/people-hub#7 is stuck: the issue text was changed during the build by someone who is not an instructor",
      retryable: false,
    };
    lists = [[onText]];
    await renderApp(<AttentionList />);
    expect(await screen.findByText(onText.what)).toBeTruthy();
    expect(screen.getByRole("link", { name: "Issue" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("disables retry while its request is pending and enables it again after", async () => {
    lists = [[runStuck]];
    let answer!: (response: Response) => void;
    retryAnswer = () => new Promise<Response>((resolve) => (answer = resolve));
    await renderApp(<AttentionList />);
    const retry = await screen.findByRole("button", { name: "Retry" });
    expect((retry as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(retry);
    await waitFor(() => expect((screen.getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(true));
    await act(async () => answer(json(409, { error: "no longer stuck" })));
    await waitFor(() => expect((screen.getByRole("button", { name: "Retry" }) as HTMLButtonElement).disabled).toBe(false));
  });

  it("says why a retry was refused under the item", async () => {
    lists = [[runStuck]];
    retryAnswer = () => json(409, { error: "issue #7 of tc/people-hub no longer carries factory:stuck, so nothing was changed" });
    await renderApp(<AttentionList />);
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect((await screen.findByRole("alert")).textContent).toContain("no longer carries factory:stuck");
    expect(screen.getByText(runStuck.what)).toBeTruthy();
  });

  const backOnReady = "Back on factory:ready. The factory claims it on its next pass.";

  it("says the run is back on factory:ready after a retry, and offers no retry again until the item leaves the list", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    lists = [[runStuck]];
    await renderApp(<AttentionList />);
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    const said = await screen.findByText(backOnReady);
    expect(said.closest("li")!.textContent).toContain(runStuck.what);
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(screen.getByRole("link", { name: "Issue" })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    const before = reads();
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    await waitFor(() => expect(reads()).toBeGreaterThan(before));
    expect(screen.getByText(backOnReady)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
  });

  it("offers retry again on an item that left the list after its retry and came back", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    lists = [[offline, runStuck], [offline, runStuck]];
    await renderApp(<AttentionList />);
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect(await screen.findByText(backOnReady)).toBeTruthy();
    lists = [[offline], [offline, runStuck]];
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    await waitFor(() => expect(screen.queryByText(runStuck.what)).toBeNull());
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    expect(await screen.findByRole("button", { name: "Retry" })).toBeTruthy();
    expect(screen.queryByText(backOnReady)).toBeNull();
  });

  it("says a grouped run is back on factory:ready under its own line only", async () => {
    const one = { ...runStuck, id: "run_stuck:tc__people-hub__1__1", what: "The factory's run of tc/people-hub#1 is stuck: make check fails on main" };
    lists = [[one, runStuck]];
    await renderApp(<AttentionList />);
    const card = await screen.findByRole("listitem", { name: "2 runs stuck" });
    const line = (what: string) => within(card).getByRole("button", { name: what }).closest("li")!;
    fireEvent.click(within(line(runStuck.what)).getByRole("button", { name: "Retry" }));
    const said = await within(card).findByText(backOnReady);
    expect(line(runStuck.what).contains(said)).toBe(true);
    expect(within(line(runStuck.what)).queryByRole("button", { name: "Retry" })).toBeNull();
    expect(within(line(one.what)).getByRole("button", { name: "Retry" })).toBeTruthy();
    expect(within(card).getAllByText(backOnReady)).toHaveLength(1);
  });

  it("does not say the run is back on factory:ready when its retry was refused", async () => {
    lists = [[runStuck]];
    retryAnswer = () => json(409, { error: "no longer stuck" });
    await renderApp(<AttentionList />);
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.queryByText(backOnReady)).toBeNull();
    expect(screen.getByRole("button", { name: "Retry" })).toBeTruthy();
  });

  it("offers close terminal only on a setup failed item, and reads the list again after it", async () => {
    lists = [[offline, setupFailed], [offline]];
    await renderApp(<AttentionList />);
    const close = await screen.findByRole("button", { name: "Close terminal" });
    expect(screen.getAllByRole("button", { name: "Close terminal" })).toHaveLength(1);
    fireEvent.click(close);
    await waitFor(() => expect(screen.queryByText(setupFailed.what)).toBeNull());
    expect(requests).toContainEqual({ url: "/api/terminals/t9/close", method: "POST" });
  });

  it("says why closing a setup terminal failed", async () => {
    lists = [[setupFailed]];
    closeAnswer = () => json(503, { error: "trilogy-mac is offline" });
    await renderApp(<AttentionList />);
    fireEvent.click(await screen.findByRole("button", { name: "Close terminal" }));
    expect((await screen.findByRole("alert")).textContent).toContain("trilogy-mac is offline");
    expect(screen.getByText(setupFailed.what)).toBeTruthy();
  });

  it("offers no close on a setup failed item without a terminal", async () => {
    lists = [[{ ...setupFailed, terminal: null }]];
    await renderApp(<AttentionList />);
    await screen.findByText(setupFailed.what);
    expect(screen.queryByRole("button", { name: "Close terminal" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Dismiss" })).toBeNull();
    expect(requests.filter((request) => request.method === "POST")).toEqual([]);
  });

  it("folds to its count and opens again", async () => {
    lists = [[offline]];
    await renderApp(<AttentionList />);
    const toggle = await screen.findByRole("button", { name: /1 needs attention/ });
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByText(offline.what)).toBeNull();
    fireEvent.click(toggle);
    expect(screen.getByText(offline.what)).toBeTruthy();
  });

  it("starts folded when told to, and opens to its items", async () => {
    lists = [[offline]];
    await renderApp(<AttentionList folded />);
    const toggle = await screen.findByRole("button", { name: /1 needs attention/ });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByText(offline.what)).toBeNull();
    fireEvent.click(toggle);
    expect(screen.getByText(offline.what)).toBeTruthy();
  });

  it("starts folded again when the list empties and then fills, as the waiting list does", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    lists = [[offline], [], [offline]];
    await renderApp(<AttentionList folded />);
    fireEvent.click(await screen.findByRole("button", { name: /1 needs attention/ }));
    expect(screen.getByText(offline.what)).toBeTruthy();
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Needs attention" })).toBeNull());
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    const toggle = await screen.findByRole("button", { name: /1 needs attention/ });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByText(offline.what)).toBeNull();
  });

  it("shows an item of a kind this build does not know by its kind", async () => {
    lists = [[{ ...offline, id: "lease_lost:p1", kind: "lease_lost", terminal: null }]];
    await renderApp(<AttentionList />);
    expect(await screen.findByText("lease_lost")).toBeTruthy();
  });

  const stuck = (issue: number): AttentionItem => ({
    id: `run_stuck:tc__people-hub__${issue}__1`,
    kind: "run_stuck",
    machine: "m1",
    machine_name: "trilogy-mac",
    what: `The factory's run of tc/people-hub#${issue} is stuck: make check fails on main\nReportingEdgeTest > totals ${issue}`,
    todo: "Read the factory's last comment on the issue, fix the cause, then move the issue out of factory:stuck",
    terminal: null,
    issue_url: null,
    pr_url: null,
  });

  const issue = (n: number) => `https://github.com/tc/people-hub/issues/${n}`;
  const pull = (n: number) => `https://github.com/tc/people-hub/pull/${n}`;

  it("links a run stuck item to its issue, its pull request and its terminal, in that order", async () => {
    lists = [[{ ...stuck(7), issue_url: issue(7), pr_url: pull(70), terminal: "t7" }]];
    await renderApp(<AttentionList />);
    const links = await screen.findAllByRole("link");
    expect(links.map((link) => link.textContent)).toEqual(["Issue", "Pull request", "Open terminal"]);
    expect(links[0].getAttribute("href")).toBe(issue(7));
    expect(links[1].getAttribute("href")).toBe(pull(70));
    expect(links[2].getAttribute("href")).toBe("/terminals/t7");
    for (const link of links.slice(0, 2)) {
      expect(link.getAttribute("target")).toBe("_blank");
      expect(link.getAttribute("rel")).toBe("noreferrer");
    }
  });

  it("shows only the Issue link when the item has no pull request or terminal", async () => {
    lists = [[{ ...stuck(7), issue_url: issue(7) }]];
    await renderApp(<AttentionList />);
    expect((await screen.findByRole("link", { name: "Issue" })).getAttribute("href")).toBe(issue(7));
    expect(screen.queryByRole("link", { name: "Pull request" })).toBeNull();
    expect(screen.queryByRole("link", { name: "Open terminal" })).toBeNull();
  });

  it("shows a grouped run's Pull request link when it is the only link the run has", async () => {
    lists = [[{ ...stuck(1), pr_url: pull(10) }, stuck(2)]];
    await renderApp(<AttentionList />);
    const card = await screen.findByRole("listitem", { name: "2 runs stuck" });
    expect(within(card).getAllByRole("link").map((link) => link.getAttribute("href"))).toEqual([pull(10)]);
    expect(within(card).getByRole("link", { name: "Pull request" })).toBeTruthy();
  });

  it("shows each grouped run's own links", async () => {
    lists = [
      [
        { ...stuck(1), issue_url: issue(1), pr_url: pull(10) },
        { ...stuck(2), issue_url: issue(2) },
      ],
    ];
    await renderApp(<AttentionList />);
    const card = await screen.findByRole("listitem", { name: "2 runs stuck" });
    expect(within(card).getAllByRole("link", { name: "Issue" }).map((link) => link.getAttribute("href"))).toEqual([issue(1), issue(2)]);
    expect(within(card).getAllByRole("link", { name: "Pull request" }).map((link) => link.getAttribute("href"))).toEqual([pull(10)]);
  });

  it("collapses items of one kind and todo into one card that counts them and says their todo once", async () => {
    const items = [stuck(1), stuck(2), stuck(3)];
    lists = [[offline, ...items]];
    await renderApp(<AttentionList />);
    const list = await screen.findByRole("region", { name: "Needs attention" });
    expect(within(list).getByRole("button", { name: /4 need attention/ })).toBeTruthy();
    const card = within(list).getByRole("listitem", { name: "3 runs stuck" });
    expect(within(card).getAllByText(items[0].todo)).toHaveLength(1);
    expect(within(card).getAllByText("trilogy-mac")).toHaveLength(1);
    for (const item of items) {
      expect(within(card).getByRole("button", { name: item.what.split("\n")[0] })).toBeTruthy();
      expect(within(card).queryByText(/ReportingEdgeTest/)).toBeNull();
    }
    expect(within(list).getByText(offline.what)).toBeTruthy();
    expect(within(list).getByText("Machine offline")).toBeTruthy();
  });

  it("shows a grouped item's full what when its line is opened", async () => {
    lists = [[stuck(1), stuck(2)]];
    await renderApp(<AttentionList />);
    const line = await screen.findByRole("button", { name: stuck(2).what.split("\n")[0] });
    expect(line.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(line);
    expect(line.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText(/ReportingEdgeTest > totals 2/)).toBeTruthy();
    expect(screen.queryByText(/ReportingEdgeTest > totals 1/)).toBeNull();
  });

  it("collapses a grouped item whose what has a second paragraph to the reason in it, and opens to all of it", async () => {
    const said = (issue: number): AttentionItem => ({
      ...stuck(issue),
      what: `The factory's run of tc/people-hub#${issue} is stuck: the session stopped and said it was stuck\n\nI built issue #${issue}, but make check fails on this machine.\nMore.`,
    });
    lists = [[said(1), said(2)]];
    await renderApp(<AttentionList />);
    const card = await screen.findByRole("listitem", { name: "2 runs stuck" });
    const line = within(card).getByRole("button", { name: "The factory's run of tc/people-hub#2 is stuck: I built issue #2, but make check fails on this machine." });
    expect(within(card).getByRole("button", { name: "The factory's run of tc/people-hub#1 is stuck: I built issue #1, but make check fails on this machine." })).toBeTruthy();
    expect(within(card).queryByText(/said it was stuck/)).toBeNull();
    fireEvent.click(line);
    expect(within(card).getByText(/said it was stuck\s+I built issue #2, but make check fails on this machine\.\s+More\./)).toBeTruthy();
    expect(within(card).getAllByText(said(2).todo)).toHaveLength(1);
  });

  it("says each grouped item's own machine when they differ, and their shared todo once", async () => {
    const one = { ...stuck(1), id: "foreign_claim:p__1", kind: "foreign_claim", what: "Issue #1 is claimed", todo: "Move it out of factory:ready" };
    const two = { ...one, id: "foreign_claim:p__2", what: "Issue #2 is claimed", machine: "m3", machine_name: "build-box" };
    lists = [[one, two]];
    await renderApp(<AttentionList />);
    const card = await screen.findByRole("listitem", { name: "2 foreign claims" });
    expect(within(card).getByText("trilogy-mac")).toBeTruthy();
    expect(within(card).getByText("build-box")).toBeTruthy();
    expect(within(card).getAllByText(one.todo)).toHaveLength(1);
    fireEvent.click(within(card).getByRole("button", { name: two.what }));
    expect(within(card).getAllByText(one.todo)).toHaveLength(1);
  });

  const timeLimitTodo = "Check how far the run's branch got. To continue from it, move the issue to factory:ready without editing the issue text";

  const atTimeLimit = (issue: number): AttentionItem => ({
    ...stuck(issue),
    what: `The factory's run of tc/people-hub#${issue} is stuck: the run passed its time limit (180 min worked; last session activity 2 min before the stop)`,
    todo: timeLimitTodo,
  });

  it("puts stuck runs on a card per reason they stopped for, each saying its todo once", async () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const other = stuck(2);
    lists = [[atTimeLimit(1), other, atTimeLimit(3)]];
    await renderApp(<AttentionList />);
    const list = await screen.findByRole("region", { name: "Needs attention" });
    expect(within(list).getByRole("button", { name: /3 need attention/ })).toBeTruthy();
    const cards = within(list).getAllByRole("listitem").filter((li) => li.parentElement?.parentElement === list);
    expect(cards).toHaveLength(2);
    const timed = within(list).getByRole("listitem", { name: "2 runs stuck" });
    expect(cards[0]).toBe(timed);
    expect(within(timed).getAllByText(timeLimitTodo)).toHaveLength(1);
    expect(within(timed).queryByText(other.todo)).toBeNull();
    for (const issue of [1, 3]) expect(within(timed).getByRole("button", { name: atTimeLimit(issue).what })).toBeTruthy();
    expect(within(cards[1]).getByText("Run stuck")).toBeTruthy();
    expect(within(cards[1]).getByText(/tc\/people-hub#2 is stuck: make check fails on main/)).toBeTruthy();
    expect(within(cards[1]).queryByText(timeLimitTodo)).toBeNull();
    expect(within(list).getAllByText(timeLimitTodo)).toHaveLength(1);
    expect(within(list).getAllByText(other.todo)).toHaveLength(1);
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });

  it("keeps each grouped item's terminal and close button", async () => {
    const other = { ...setupFailed, id: "setup_failed:w2", what: "The setup of /fix-login on trilogy-mac failed", terminal: "t8" };
    lists = [[setupFailed, other], [other]];
    await renderApp(<AttentionList />);
    const card = await screen.findByRole("listitem", { name: "2 setups failed" });
    expect(within(card).getAllByRole("link", { name: "Open terminal" }).map((link) => link.getAttribute("href"))).toEqual([
      "/terminals/t9",
      "/terminals/t8",
    ]);
    fireEvent.click(within(card).getAllByRole("button", { name: "Close terminal" })[0]);
    await waitFor(() => expect(requests).toContainEqual({ url: "/api/terminals/t9/close", method: "POST" }));
  });

  it("says why a grouped item's dismissal failed on that item's line, and keeps both lines", async () => {
    const other = { ...overwritten, id: "setting_overwritten:project:p2", what: "Two sides of a split both edited the project docs; the edit made on this-mac was replaced" };
    lists = [[overwritten, other]];
    dismissAnswer = (url) =>
      url.includes("p2") ? json(503, { error: "no link to m3, the acting coordinator, is open, so the edit was not sent" }) : new Response(null, { status: 204 });
    await renderApp(<AttentionList />);
    const card = await screen.findByRole("listitem", { name: "2 settings overwritten" });
    const line = (what: string) => within(card).getByRole("button", { name: what }).closest("li")!;
    fireEvent.click(within(line(other.what)).getByRole("button", { name: "Dismiss" }));
    const alert = await within(card).findByRole("alert");
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    expect(alert.textContent).toContain("no link to m3");
    expect(line(other.what).contains(alert)).toBe(true);
    expect(line(overwritten.what).contains(alert)).toBe(false);
  });

  it("keeps a what's line breaks, alone or opened in a group", async () => {
    const claim = (issue: number): AttentionItem => ({
      ...stuck(issue),
      id: `foreign_claim:p__${issue}`,
      kind: "foreign_claim",
      what: `Issue #${issue} is claimed\nby another-factory`,
    });
    lists = [[stuck(1), claim(1), claim(2)]];
    await renderApp(<AttentionList />);
    const alone = await screen.findByText(/ReportingEdgeTest > totals 1/);
    expect(alone.className).toContain("whitespace-pre-line");
    fireEvent.click(screen.getByRole("button", { name: "Issue #2 is claimed" }));
    expect(screen.getByText(/Issue #2 is claimed\s+by another-factory/).className).toContain("whitespace-pre-line");
  });

  it("names a run stuck item", async () => {
    const one = { ...stuck(1), what: "The factory's run of tc/people-hub#1 is stuck: make check fails on main" };
    lists = [[one]];
    await renderApp(<AttentionList />);
    expect(await screen.findByText("Run stuck")).toBeTruthy();
    expect(screen.getByText(one.what)).toBeTruthy();
    expect(screen.getByText(one.todo)).toBeTruthy();
  });

  it("names a placement waiting item", async () => {
    lists = [[{ ...offline, id: "placement_waiting:r1", kind: "placement_waiting", terminal: null }]];
    await renderApp(<AttentionList />);
    expect(await screen.findByText("Placement waiting")).toBeTruthy();
  });
});

/** The hook and the group, wired as the board wires them. */
function Alerts() {
  const alerts = useFleetAlerts();
  return <FleetAlerts {...alerts} />;
}

describe("Fleet alerts", () => {
  const as = (kind: string, patch: Partial<AttentionItem> = {}): AttentionItem => ({ ...offline, id: `${kind}:m3`, kind, what: `${kind} happened on build-box`, todo: `fix ${kind}`, ...patch });

  it("leaves out the run, factory and placement kinds, which the Factory view and the waiting list hold", async () => {
    lists = [[as("run_stuck"), as("run_needs_info"), as("factory_idle"), as("placement_waiting"), offline]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByText(offline.what)).toBeTruthy();
    expect(within(group).queryByText(/run_stuck|run_needs_info|factory_idle|placement_waiting/)).toBeNull();
  });

  it("shows nothing while only those kinds are listed", async () => {
    lists = [[as("run_stuck"), as("factory_idle")]];
    const { container } = await renderApp(<Alerts />);
    await waitFor(() => expect(reads()).toBe(1));
    expect(container.querySelector("section")).toBeNull();
  });

  it("is headed Fleet alerts with its own count, not folded", async () => {
    lists = [[offline, as("disk_low"), overwritten]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByText("3")).toBeTruthy();
    expect(within(group).queryByRole("button", { name: /need attention/ })).toBeNull();
    expect(group.textContent).not.toContain("need attention");
  });

  it("gives a machine offline, disk low and gateway unhealthy item one line with its machine and a Machines link", async () => {
    const items = [offline, as("disk_low"), as("gateway_unhealthy")];
    lists = [items];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    for (const item of items) {
      const line = within(group).getByText(item.what).closest("li")!;
      expect(within(line).getByText("build-box")).toBeTruthy();
      expect(within(line).getByRole("link", { name: "Machines" }).getAttribute("href")).toBe("/machines");
      expect(within(line).queryByText(item.todo)).toBeNull();
    }
  });

  it("cuts a line's what to its first line and keeps the whole in its title", async () => {
    const what = "Gateway on build-box cannot be checked: no token\nSecond line of detail";
    lists = [[as("gateway_unhealthy", { what })]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const line = within(group).getByText("Gateway on build-box cannot be checked: no token");
    expect(line.closest("[title]")!.getAttribute("title")).toBe(what);
    expect(within(group).queryByText(/Second line of detail/)).toBeNull();
  });

  it("links an update refused item to Settings, Machines", async () => {
    lists = [[as("update_refused")]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByRole("link", { name: "Settings" }).getAttribute("href")).toBe("/settings/machines");
    expect(within(group).queryByRole("link", { name: "Machines" })).toBeNull();
  });

  it("keeps Dismiss on a setting overwritten line and Close terminal on a setup failed line", async () => {
    lists = [[overwritten, setupFailed]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const dismiss = within(within(group).getByText(overwritten.what).closest("li")!).getByRole("button", { name: "Dismiss" });
    const close = within(within(group).getByText(setupFailed.what).closest("li")!).getByRole("button", { name: "Close terminal" });
    expect(within(group).getAllByRole("button", { name: "Dismiss" })).toHaveLength(1);
    fireEvent.click(dismiss);
    await waitFor(() => expect(requests.some((r) => r.url.endsWith("/dismiss") && r.method === "POST")).toBe(true));
    fireEvent.click(close);
    await waitFor(() => expect(requests.some((r) => r.url.endsWith("/close") && r.method === "POST")).toBe(true));
  });

  it("says why a dismissal failed under its line", async () => {
    dismissAnswer = () => json(500, { error: "the store is read-only" });
    lists = [[overwritten]];
    await renderApp(<Alerts />);
    fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }));
    expect((await screen.findByRole("alert")).textContent).toBe("the store is read-only");
  });

  it("renders a gate could not run, a foreign claim and an unknown kind as the card does, with their todo and actions", async () => {
    const gate = as("gate_infra", { what: "The gate could not run", todo: "Fix the gate host", issue_url: "https://github.com/tc/x/issues/1" });
    const foreign = as("foreign_claim", { what: "Someone else claimed tc/x#2", todo: "Ask who", machine_name: "other-box" });
    const odd = as("lease_lost", { what: "Lease lost", todo: "Look at it" });
    lists = [[gate, foreign, odd]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByText("Gate could not run")).toBeTruthy();
    expect(within(group).getByText("Fix the gate host")).toBeTruthy();
    expect(within(group).getByRole("link", { name: "Issue" }).getAttribute("href")).toBe("https://github.com/tc/x/issues/1");
    expect(within(group).getByText("Foreign claim")).toBeTruthy();
    expect(within(group).getByText("Ask who")).toBeTruthy();
    expect(within(group).getByText("lease_lost")).toBeTruthy();
    expect(within(group).getByText("Look at it")).toBeTruthy();
    expect(within(group).queryByRole("link", { name: "Machines" })).toBeNull();
    expect(within(group).getByText("3")).toBeTruthy();
  });

  it("says it could not check, with its retry interval, inside the group when the first read fails", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(500, { error: "the store cannot be read" })));
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(group.textContent).toContain("Could not check what needs attention: the store cannot be read. It tries again every 10 seconds.");
  });
});
