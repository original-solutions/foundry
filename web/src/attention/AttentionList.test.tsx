import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { json, renderApp } from "../test-utils";
import type { AttentionItem } from "./attention";
import { ATTENTION_EVERY, FleetAlerts, useFleetAlerts } from "./AttentionList";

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

describe("Fleet alerts rows", () => {
  it("shows nothing while nothing needs attention", async () => {
    const { container } = await renderApp(<Alerts />);
    await waitFor(() => expect(reads()).toBe(1));
    expect(container.querySelector("section")).toBeNull();
  });

  it("shows a new item within 5 seconds of it being raised", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    lists = [[], [offline]];
    await renderApp(<Alerts />);
    await waitFor(() => expect(reads()).toBe(1));
    expect(screen.queryByText(offline.what)).toBeNull();
    expect(ATTENTION_EVERY).toBeLessThan(5000);
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    expect(await screen.findByText(offline.what)).toBeTruthy();
  });

  it("links an item to its terminal", async () => {
    lists = [[setupFailed]];
    await renderApp(<Alerts />);
    const link = await screen.findByRole("link", { name: "Open terminal" });
    expect(link.getAttribute("href")).toBe("/terminals/t9");
  });

  it("leaves a session's question, stall or failure to the strip that leads to it and the board's lane, listing only the rest", async () => {
    const stuck = { ...waiting, id: "session_stuck:s2", kind: "session_stuck", terminal: "t2" };
    const failed = { ...waiting, id: "session_failed:s3", kind: "session_failed", terminal: "t3" };
    lists = [[waiting, stuck, failed, offline]];
    await renderApp(<Alerts />);
    const list = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(list).getByText(offline.what)).toBeTruthy();
    expect(within(list).queryByText(waiting.what)).toBeNull();
    expect(within(list).queryByRole("link", { name: "Open terminal" })).toBeNull();
  });

  it("lists the keyboard a person holds of a factory session", async () => {
    const held: AttentionItem = {
      ...waiting,
      id: "keyboard_held:s1",
      kind: "keyboard_held",
      what: "You hold the keyboard of #31",
      todo: "Hand it back from its card or its terminal once you are done",
      terminal: null,
    };
    lists = [[held]];
    await renderApp(<Alerts />);
    const list = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(list).getByText("You hold the keyboard of #31")).toBeTruthy();
  });

  it("shows nothing while only sessions need you", async () => {
    lists = [[waiting]];
    const { container } = await renderApp(<Alerts />);
    await waitFor(() => expect(reads()).toBe(1));
    expect(container.querySelector("section")).toBeNull();
  });

  it("offers dismiss only on a setting overwritten item, and reads the list again after it", async () => {
    lists = [[offline, overwritten], []];
    await renderApp(<Alerts />);
    const dismiss = await screen.findByRole("button", { name: "Dismiss" });
    expect(screen.getAllByRole("button", { name: "Dismiss" })).toHaveLength(1);
    fireEvent.click(dismiss);
    await waitFor(() => expect(screen.queryByRole("region", { name: "Fleet alerts" })).toBeNull());
    expect(requests).toContainEqual({ url: "/api/attention/setting_overwritten%3Aproject%3Ap1/dismiss", method: "POST" });
  });

  it("says why a dismissal failed", async () => {
    lists = [[overwritten]];
    dismissAnswer = () => json(503, { error: "no link to m3, the acting coordinator, is open, so the edit was not sent" });
    await renderApp(<Alerts />);
    fireEvent.click(await screen.findByRole("button", { name: "Dismiss" }));
    expect((await screen.findByRole("alert")).textContent).toContain("no link to m3");
    expect(screen.getByText(overwritten.what)).toBeTruthy();
  });

  it("offers close terminal only on a setup failed item, and reads the list again after it", async () => {
    lists = [[offline, setupFailed], [offline]];
    await renderApp(<Alerts />);
    const close = await screen.findByRole("button", { name: "Close terminal" });
    expect(screen.getAllByRole("button", { name: "Close terminal" })).toHaveLength(1);
    fireEvent.click(close);
    await waitFor(() => expect(screen.queryByText(setupFailed.what)).toBeNull());
    expect(requests).toContainEqual({ url: "/api/terminals/t9/close", method: "POST" });
  });

  it("says why closing a setup terminal failed", async () => {
    lists = [[setupFailed]];
    closeAnswer = () => json(503, { error: "trilogy-mac is offline" });
    await renderApp(<Alerts />);
    fireEvent.click(await screen.findByRole("button", { name: "Close terminal" }));
    expect((await screen.findByRole("alert")).textContent).toContain("trilogy-mac is offline");
    expect(screen.getByText(setupFailed.what)).toBeTruthy();
  });

  it("says why closing a setup terminal whose machine is not in the machine list failed, and keeps the item", async () => {
    lists = [[setupFailed]];
    closeAnswer = () => json(503, { error: "machine m2 is not in the machine list" });
    await renderApp(<Alerts />);
    fireEvent.click(await screen.findByRole("button", { name: "Close terminal" }));
    expect((await screen.findByRole("alert")).textContent).toContain("machine m2 is not in the machine list");
    expect(screen.getByText(setupFailed.what)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Close terminal" })).toBeTruthy();
  });

  it("offers no close on a setup failed item without a terminal", async () => {
    lists = [[{ ...setupFailed, terminal: null }]];
    await renderApp(<Alerts />);
    await screen.findByText(setupFailed.what);
    expect(screen.queryByRole("button", { name: "Close terminal" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Dismiss" })).toBeNull();
    expect(requests.filter((request) => request.method === "POST")).toEqual([]);
  });

  it("shows an item of a kind this build does not know by its kind", async () => {
    lists = [[{ ...offline, id: "lease_lost:p1", kind: "lease_lost", terminal: null }]];
    await renderApp(<Alerts />);
    expect(await screen.findByText("lease_lost")).toBeTruthy();
  });

  const gate = (issue: number): AttentionItem => ({
    id: `gate_infra:tc__people-hub__${issue}__1`,
    kind: "gate_infra",
    machine: "m1",
    machine_name: "trilogy-mac",
    what: `A gate of the factory's run of tc/people-hub#${issue} could not run: fetch failed on main\nReportingEdgeTest > totals ${issue}`,
    todo: "Check that a machine that holds the project's GitHub login is online with free disk and can fetch the repo",
    terminal: null,
    issue_url: null,
    pr_url: null,
  });

  const issue = (n: number) => `https://github.com/tc/people-hub/issues/${n}`;
  const pull = (n: number) => `https://github.com/tc/people-hub/pull/${n}`;

  it("links a gate could not run item to its issue, its pull request and its terminal, in that order", async () => {
    lists = [[{ ...gate(7), issue_url: issue(7), pr_url: pull(70), terminal: "t7" }]];
    await renderApp(<Alerts />);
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
    lists = [[{ ...gate(7), issue_url: issue(7) }]];
    await renderApp(<Alerts />);
    expect((await screen.findByRole("link", { name: "Issue" })).getAttribute("href")).toBe(issue(7));
    expect(screen.queryByRole("link", { name: "Pull request" })).toBeNull();
    expect(screen.queryByRole("link", { name: "Open terminal" })).toBeNull();
  });

  it("shows a grouped item's Pull request link when it is the only link the run has", async () => {
    lists = [[{ ...gate(1), pr_url: pull(10) }, gate(2)]];
    await renderApp(<Alerts />);
    const card = await screen.findByRole("listitem", { name: "2 gates could not run" });
    expect(within(card).getAllByRole("link").map((link) => link.getAttribute("href"))).toEqual([pull(10)]);
    expect(within(card).getByRole("link", { name: "Pull request" })).toBeTruthy();
  });

  it("shows each grouped item's own links", async () => {
    lists = [
      [
        { ...gate(1), issue_url: issue(1), pr_url: pull(10) },
        { ...gate(2), issue_url: issue(2) },
      ],
    ];
    await renderApp(<Alerts />);
    const card = await screen.findByRole("listitem", { name: "2 gates could not run" });
    expect(within(card).getAllByRole("link", { name: "Issue" }).map((link) => link.getAttribute("href"))).toEqual([issue(1), issue(2)]);
    expect(within(card).getAllByRole("link", { name: "Pull request" }).map((link) => link.getAttribute("href"))).toEqual([pull(10)]);
  });

  it("collapses items of one kind and todo into one card that counts them and says their todo once", async () => {
    const items = [gate(1), gate(2), gate(3)];
    lists = [[offline, ...items]];
    await renderApp(<Alerts />);
    const list = await screen.findByRole("region", { name: "Fleet alerts" });
    const card = within(list).getByRole("listitem", { name: "3 gates could not run" });
    expect(within(card).getAllByText(items[0].todo)).toHaveLength(1);
    expect(within(card).getAllByText("trilogy-mac")).toHaveLength(1);
    for (const item of items) {
      expect(within(card).getByRole("button", { name: item.what.split("\n")[0] })).toBeTruthy();
      expect(within(card).queryByText(/ReportingEdgeTest/)).toBeNull();
    }
    expect(within(list).getByText(offline.what)).toBeTruthy();
  });

  it("shows a grouped item's full what when its line is opened", async () => {
    lists = [[gate(1), gate(2)]];
    await renderApp(<Alerts />);
    const line = await screen.findByRole("button", { name: gate(2).what.split("\n")[0] });
    expect(line.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(line);
    expect(line.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByText(/ReportingEdgeTest > totals 2/)).toBeTruthy();
    expect(screen.queryByText(/ReportingEdgeTest > totals 1/)).toBeNull();
  });

  it("collapses a grouped item whose what has a second paragraph to the reason in it, and opens to all of it", async () => {
    const said = (issue: number): AttentionItem => ({
      ...gate(issue),
      what: `A gate of the factory's run of tc/people-hub#${issue} could not run: the gate host said why\n\nfetch of #${issue} failed on this machine.\nMore.`,
    });
    lists = [[said(1), said(2)]];
    await renderApp(<Alerts />);
    const card = await screen.findByRole("listitem", { name: "2 gates could not run" });
    const line = within(card).getByRole("button", { name: "A gate of the factory's run of tc/people-hub#2 could not run: fetch of #2 failed on this machine." });
    expect(within(card).getByRole("button", { name: "A gate of the factory's run of tc/people-hub#1 could not run: fetch of #1 failed on this machine." })).toBeTruthy();
    expect(within(card).queryByText(/the gate host said why/)).toBeNull();
    fireEvent.click(line);
    expect(within(card).getByText(/the gate host said why\s+fetch of #2 failed on this machine\.\s+More\./)).toBeTruthy();
    expect(within(card).getAllByText(said(2).todo)).toHaveLength(1);
  });

  it("says each grouped item's own machine when they differ, and their shared todo once", async () => {
    const one = { ...gate(1), id: "foreign_claim:p__1", kind: "foreign_claim", what: "Issue #1 is claimed", todo: "Move it out of factory:ready" };
    const two = { ...one, id: "foreign_claim:p__2", what: "Issue #2 is claimed", machine: "m3", machine_name: "build-box" };
    lists = [[one, two]];
    await renderApp(<Alerts />);
    const card = await screen.findByRole("listitem", { name: "2 foreign claims" });
    expect(within(card).getByText("trilogy-mac")).toBeTruthy();
    expect(within(card).getByText("build-box")).toBeTruthy();
    expect(within(card).getAllByText(one.todo)).toHaveLength(1);
    fireEvent.click(within(card).getByRole("button", { name: two.what }));
    expect(within(card).getAllByText(one.todo)).toHaveLength(1);
  });

  const diskTodo = "Free disk space on the gate machine, then wait for the next try";

  const onFullDisk = (issue: number): AttentionItem => ({
    ...gate(issue),
    what: `A gate of the factory's run of tc/people-hub#${issue} could not run at all: the gate machine is out of disk`,
    todo: diskTodo,
  });

  it("puts items of one kind on a card per todo they say, each saying it once", async () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const other = gate(2);
    lists = [[onFullDisk(1), other, onFullDisk(3)]];
    await renderApp(<Alerts />);
    const list = await screen.findByRole("region", { name: "Fleet alerts" });
    const cards = within(list).getAllByRole("listitem").filter((li) => li.parentElement?.parentElement === list);
    expect(cards).toHaveLength(2);
    const disk = within(list).getByRole("listitem", { name: "2 gates could not run" });
    expect(cards[0]).toBe(disk);
    expect(within(disk).getAllByText(diskTodo)).toHaveLength(1);
    expect(within(disk).queryByText(other.todo)).toBeNull();
    for (const issue of [1, 3]) expect(within(disk).getByRole("button", { name: onFullDisk(issue).what })).toBeTruthy();
    expect(within(cards[1]).getByText("Gate could not run")).toBeTruthy();
    expect(within(cards[1]).getByText(/tc\/people-hub#2 could not run: fetch failed on main/)).toBeTruthy();
    expect(within(cards[1]).queryByText(diskTodo)).toBeNull();
    expect(within(list).getAllByText(diskTodo)).toHaveLength(1);
    expect(within(list).getAllByText(other.todo)).toHaveLength(1);
    expect(errors).not.toHaveBeenCalled();
    errors.mockRestore();
  });

  it("keeps a what's line breaks, alone or opened in a group", async () => {
    const claim = (issue: number): AttentionItem => ({
      ...gate(issue),
      id: `foreign_claim:p__${issue}`,
      kind: "foreign_claim",
      what: `Issue #${issue} is claimed\nby another-factory`,
    });
    lists = [[gate(1), claim(1), claim(2)]];
    await renderApp(<Alerts />);
    const alone = await screen.findByText(/ReportingEdgeTest > totals 1/);
    expect(alone.className).toContain("whitespace-pre-line");
    fireEvent.click(screen.getByRole("button", { name: "Issue #2 is claimed" }));
    expect(screen.getByText(/Issue #2 is claimed\s+by another-factory/).className).toContain("whitespace-pre-line");
  });

  it("names a gate could not run item", async () => {
    const one = { ...gate(1), what: "A gate of the factory's run of tc/people-hub#1 could not run: fetch failed on main" };
    lists = [[one]];
    await renderApp(<Alerts />);
    expect(await screen.findByText("Gate could not run")).toBeTruthy();
    expect(screen.getByText(one.what)).toBeTruthy();
    expect(screen.getByText(one.todo)).toBeTruthy();
  });

});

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
    const gates = [as("gate_infra", { id: "gate_infra:a", what: "gate a" }), as("gate_infra", { id: "gate_infra:b", what: "gate b" })];
    lists = [[offline, ...gates]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByText("3")).toBeTruthy();
    expect(within(group).queryByRole("button", { name: /need attention/ })).toBeNull();
    expect(group.textContent).not.toContain("need attention");
  });

  it("gives a machine offline and disk low item one line with its machine and a Machines link", async () => {
    const items = [offline, as("disk_low")];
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

  it("links a gateway unhealthy item to its machine's settings, where the gateway keys are set", async () => {
    const item = as("gateway_unhealthy");
    lists = [[item]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const line = within(group).getByText(item.what).closest("li")!;
    expect(within(line).getByText("build-box")).toBeTruthy();
    expect(within(line).getByRole("link", { name: "Settings" }).getAttribute("href")).toBe(`/settings/machines/${item.machine}`);
    expect(within(line).queryByRole("link", { name: "Machines" })).toBeNull();
  });

  it("opens a one-line alert of one line to its whole text and what to do, without saying what happened twice", async () => {
    const what = "The gateway cannot be checked: the secret gateway-management is not set";
    lists = [[as("gateway_unhealthy", { what, todo: "Set it on the machine's page" })]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const line = within(group).getByRole("button", { name: what });
    fireEvent.click(line);
    expect(within(group).getAllByText(what)).toHaveLength(1);
    expect(within(line).getByText(what).classList.contains("truncate")).toBe(false);
    expect(within(group).getByText("Set it on the machine's page")).toBeTruthy();
  });

  it("cuts a line's what to its first line and keeps the whole, and what to do, in its title", async () => {
    const what = "Gateway on build-box cannot be checked: no token\nSecond line of detail";
    const todo = "Run `foundryd secret set gateway-management` on it";
    lists = [[as("gateway_unhealthy", { what, todo })]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const line = within(group).getByText("Gateway on build-box cannot be checked: no token");
    expect(line.closest("[title]")!.getAttribute("title")).toBe(`${what}\n\n${todo}`);
    expect(within(group).queryByText(/Second line of detail/)).toBeNull();
    expect(within(group).queryByText(/foundryd secret set/)).toBeNull();
  });

  it("opens a one-line alert, by click or keyboard, to all of what happened and what to do, its command as code", async () => {
    const what = "Gateway on build-box cannot be checked: no token\nSecond line of detail";
    const todo = "Run `foundryd secret set gateway-management` on it";
    lists = [[as("gateway_unhealthy", { what, todo }), setupFailed]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const line = within(group).getByRole("button", { name: "Gateway on build-box cannot be checked: no token" });
    expect(line.getAttribute("aria-expanded")).toBe("false");
    expect(within(group).queryByText("foundryd secret set gateway-management")).toBeNull();
    fireEvent.click(line);
    expect(line.getAttribute("aria-expanded")).toBe("true");
    expect(within(group).getByText(/Second line of detail/)).toBeTruthy();
    expect(within(group).getByText("foundryd secret set gateway-management").tagName).toBe("CODE");
    fireEvent.click(line);
    expect(within(group).queryByText("foundryd secret set gateway-management")).toBeNull();
    const setup = within(group).getByRole("button", { name: setupFailed.what });
    setup.focus();
    expect(document.activeElement).toBe(setup);
    fireEvent.click(setup);
    expect(within(setup.closest("li")!).getByText(setupFailed.todo)).toBeTruthy();
    expect(within(setup.closest("li")!).getByRole("button", { name: "Close terminal" })).toBeTruthy();
  });

  it("keeps each one-line kind's todo in its line's title", async () => {
    const items = [offline, as("disk_low"), as("gateway_unhealthy"), as("update_refused"), overwritten, setupFailed];
    lists = [items];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    for (const item of items) expect(within(group).getByText(item.what).closest("[title]")!.getAttribute("title")).toBe(`${item.what}\n\n${item.todo}`);
  });

  it("gives a Claude Code logged out item one line with its machine, its todo in the title, and no action", async () => {
    const what = "sessions cannot start: Claude Code is not logged in on this machine (run `claude auth login` as the user foundryd runs as)";
    const todo = "Log Claude Code in on this machine";
    lists = [[as("claude_logged_out", { what, todo }), setupFailed]];
    await renderApp(<Alerts />);
    const group = await screen.findByRole("region", { name: "Fleet alerts" });
    const line = within(group).getByRole("button", { name: /Claude Code is not logged in on this machine/ });
    const row = line.closest("li")!;
    expect(line.getAttribute("title")).toBe(`${what}\n\n${todo}`);
    expect(within(row).getByText("build-box")).toBeTruthy();
    expect(within(row).queryByRole("link")).toBeNull();
    expect(within(row).getAllByRole("button")).toHaveLength(1);
    expect(within(group).queryByText("Claude Code logged out")).toBeNull();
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
    expect(within(within(group).getByText("The gate could not run").closest("li")!).getByText("build-box")).toBeTruthy();
    expect(within(within(group).getByText("Someone else claimed tc/x#2").closest("li")!).getByText("other-box")).toBeTruthy();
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

function Present() {
  return <p>{String(useFleetAlerts().present)}</p>;
}

describe("useFleetAlerts present", () => {
  it("is false while only the kinds left out are listed, once the read has landed, and true when an item comes", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    lists = [[{ ...offline, id: "run_stuck:r", kind: "run_stuck" }], [offline]];
    await renderApp(<Present />);
    await waitFor(() => expect(reads()).toBe(1));
    await act(() => vi.advanceTimersByTimeAsync(50));
    expect(screen.getByText("false")).toBeTruthy();
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    expect(await screen.findByText("true")).toBeTruthy();
  });

  it("is true for a failed first read", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => json(500, { error: "the store cannot be read" })));
    await renderApp(<Present />);
    expect(await screen.findByText("true")).toBeTruthy();
  });

  async function thenFailing(first: AttentionItem[]) {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let polls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        polls += 1;
        return polls === 1 ? json(200, { items: first }) : json(500, { error: "the store cannot be read" });
      }),
    );
    await renderApp(
      <>
        <Present />
        <Alerts />
      </>,
    );
    await waitFor(() => expect(polls).toBe(1));
    await act(() => vi.advanceTimersByTimeAsync(50));
    await act(() => vi.advanceTimersByTimeAsync(ATTENTION_EVERY + 100));
    await waitFor(() => expect(polls).toBeGreaterThan(1));
    await act(() => vi.advanceTimersByTimeAsync(100));
  }

  it("stays false when a poll fails after a read that listed nothing, because the last good list stands", async () => {
    await thenFailing([]);
    expect(screen.getByText("false")).toBeTruthy();
    expect(screen.queryByRole("region", { name: "Fleet alerts" })).toBeNull();
  });

  it("stays true with the same list, and no could-not-check line, when a poll fails after a read that listed an item", async () => {
    await thenFailing([offline]);
    expect(screen.getByText("true")).toBeTruthy();
    const group = screen.getByRole("region", { name: "Fleet alerts" });
    expect(within(group).getByText(offline.what)).toBeTruthy();
    expect(within(group).getByText("1")).toBeTruthy();
    expect(group.textContent).not.toContain("Could not check");
  });
});
