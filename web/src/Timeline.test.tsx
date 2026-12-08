import { focusManager, onlineManager, QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { trailQuery, type AnyRecord, type Mark, type SessionState } from "./api";
import { fleet, withFactory } from "./fleet";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { GONE_KEPT, RETRY_EVERY, useRereadTrailsOnChange } from "./poll";
import { STEPS_EVERY } from "./StepsPanel";
import { json } from "./test-utils";
import { Timeline } from "./Timeline";

const MIN = 60_000;
let now = 0;
const ago = (minutes: number) => now - minutes * MIN;
const m = (kind: Mark["kind"], text: string, minutes: number): Mark => ({ kind, text, at: ago(minutes) });
const tool = (name: string, text: string, minutes: number): Mark => ({ kind: "tool", tool: name, text, at: ago(minutes) });

const records: AnyRecord[] = [
  sample(ME, 1),
  workspace(ME, "w1", "fix login"),
  terminal(ME, "t1", "w1"),
  session(ME, "s1", "w1", "t1", "working"),
  terminal(ME, "t2", "w1"),
  session(ME, "s2", "w1", "t2", "idle", { model: "sonnet" }),
  workspace(ME, "w2", "tidy readme"),
  terminal(ME, "t3", "w2"),
  session(ME, "s3", "w2", "t3", "idle"),
  sample(OTHER, 1),
  workspace(OTHER, "w4", "elsewhere"),
  terminal(OTHER, "t4", "w4"),
  session(OTHER, "s4", "w4", "t4", "idle"),
];

let trails: Record<string, Mark[] | undefined> = {};
let reads: string[] = [];
let refuse: Record<string, number> = {};

beforeEach(() => {
  now = Date.now();
  reads = [];
  refuse = {};
  localStorage.clear();
  trails = {
    s1: [m("prompt", "add the login form", 40), tool("Bash", "$ npm test", 39), m("done", "", 35), m("prompt", "now check the session", 3), tool("Edit", "Edit src/login.ts", 2)],
    s2: [m("prompt", "tidy the docs", 150), m("ask", "Delete old.md?", 149), m("done", "", 140)],
    s3: [m("prompt", "hi", 300), m("done", "", 299), m("ask", "Claude is waiting for your input", 20)],
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      reads.push(url);
      const id = /\/api\/sessions\/(\w+)\/trail/.exec(url)?.[1] ?? "";
      const steps = trails[id];
      if (refuse[id]) return json(refuse[id], { error: "daemon hiccup" });
      return steps ? json(200, { steps }) : json(404, { error: "no session here" });
    }),
  );
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const listed = () => settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }, { id: OTHER, name: "laptop", address: "", key: "" }] });

function show(onSteps = vi.fn(), all = records) {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Timeline machines={fleet(all, listed())} onSteps={onSteps} />
    </QueryClientProvider>,
  );
  return onSteps;
}

const withS1 = (state: SessionState) => records.map((r) => (r.kind === "session" && r.body.id === "s1" ? { ...r, body: { ...r.body, state } } : r));

async function watch(state: SessionState) {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const client = new QueryClient();
  const at = (s: SessionState) => (
    <QueryClientProvider client={client}>
      <Timeline machines={fleet(withS1(s), listed())} onSteps={vi.fn()} />
    </QueryClientProvider>
  );
  const view = render(at(state));
  await waitFor(() => expect(readsOf("s1")).toBe(1));
  return { client, move: (s: SessionState) => view.rerender(at(s)) };
}

const readsOf = (id: string) => reads.filter((url) => url.includes(`/${id}/`)).length;
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

const lane = (name: RegExp) => screen.getByRole("group", { name });
const barsOf = (name: RegExp) => within(lane(name)).getAllByRole("button", { name: / ago\b|running for/ });

describe("Timeline", () => {
  it("draws each session with turns in the last hour as a lane of bars, busy ones first", async () => {
    show();
    await waitFor(() => expect(screen.getAllByRole("group")).toHaveLength(1));
    const bars = barsOf(/opus · fix login/);
    expect(bars.map((b) => b.getAttribute("aria-label"))).toEqual([
      "“add the login form”, 1 command, took 5m 0s, 40m ago",
      "“now check the session”, 1 edit, running for 3m 0s",
    ]);
    expect(screen.getByText("3 more sessions took no turns in the last hour")).toBeDefined();
  });

  it("says a held-up run's stage on its lane, with the whole reason on hover", async () => {
    const reason = "gate red: make check fails on main, see the gate log";
    const machines = withFactory(fleet(withS1("idle"), listed()), factoryStatus("p1", {}, { "o__r__1027__2": { kind: "stuck", workspaces: ["w1"], reason } }));
    render(
      <QueryClientProvider client={new QueryClient()}>
        <Timeline machines={machines} onSteps={vi.fn()} />
      </QueryClientProvider>,
    );
    const head = await waitFor(() => within(lane(/^opus .*fix login/)).getByRole("button", { name: /^opus/ }));
    expect(head.getAttribute("title")).toBe(`opus · fix login: Stuck · ${reason}`);
    expect(within(head).getByText("Stuck · gate red: make check…").getAttribute("title")).toBe(`Stuck · ${reason}`);
  });

  it("adds up the window: turns, agent time, tool calls and questions", async () => {
    show();
    await waitFor(() => expect(screen.getByText(/2 turns/)).toBeDefined());
    expect(screen.getByText("2 turns · 8m 0s of agent work · 2 tool calls")).toBeDefined();
  });

  it("widens the window to take in older turns", async () => {
    show();
    await waitFor(() => expect(screen.getAllByRole("group")).toHaveLength(1));
    fireEvent.click(screen.getByRole("radio", { name: "4h" }));
    expect(screen.getAllByRole("group", { name: /· fix login$/ })).toHaveLength(2);
    expect(barsOf(/sonnet · fix login/)[0].getAttribute("aria-label")).toBe("“tidy the docs”, 1 question, took 10m 0s, 2h ago, waited on you 9m 0s");
    expect(screen.getByText(/1 question$/)).toBeDefined();
  });

  it("splits a turn waiting on your answer from the agent's work, and heads the lanes with how long you kept them waiting", async () => {
    trails.s1 = [m("prompt", "migrate the theme", 30), tool("Bash", "$ npm run build", 29), m("ask", "Run the migration?", 20)];
    const onSteps = show(vi.fn(), withS1("waiting_for_you"));
    await waitFor(() => expect(screen.getByText(/1 turn/)).toBeDefined());
    expect(screen.getByText("1 turn · 10m 0s of agent work · 20m 0s waiting on you · 1 tool call · 1 question")).toBeDefined();
    expect(barsOf(/opus · fix login/)[0].getAttribute("aria-label")).toBe("“migrate the theme”, 1 command · 1 question, running for 30m 0s, waiting on you for 20m 0s");
    expect(lane(/opus · fix login/).textContent).toContain("Needs you for 20m");
    const wait = within(lane(/opus · fix login/)).getByText(/for 20m/).parentElement!;
    const workspace = within(lane(/opus · fix login/)).getByText("fix login", { selector: ".truncate" });
    expect(workspace.classList.contains("shrink-[100]")).toBe(true);
    expect(wait.classList.contains("shrink-[100]")).toBe(false);
    expect(wait.classList.contains("shrink-0")).toBe(true);
    expect(wait.classList.contains("max-w-[calc(100%-0.75rem)]")).toBe(true);

    const you = lane(/^Time waited$/);
    expect(you.textContent).toContain("20m 0s in the last hour · 1 now");
    fireEvent.click(within(you).getByRole("button", { name: "Time waited: open opus in fix login, waiting longest, 20m 0s" }));
    expect(onSteps).toHaveBeenCalledWith("t1");
  });

  it("counts an answered question as time the turn waited on you, not agent work", async () => {
    trails.s1 = [m("prompt", "migrate the theme", 40), m("ask", "Run the migration?", 38), tool("Bash", "$ npm run migrate", 30), m("done", "", 25)];
    show(vi.fn(), withS1("idle"));
    await waitFor(() => expect(screen.getByText(/1 turn/)).toBeDefined());
    expect(screen.getByText("1 turn · 7m 0s of agent work · 8m 0s waiting on you · 1 tool call · 1 question")).toBeDefined();
    expect(barsOf(/opus · fix login/)[0].getAttribute("aria-label")).toBe("“migrate the theme”, 1 question · 1 command, took 15m 0s, 40m ago, waited on you 8m 0s");
    const you = lane(/^Time waited$/);
    expect(you.textContent).toContain("8m 0s in the last hour");
    expect(within(you).queryByRole("button")).toBeNull();
  });

  it("has no waiting row while no turn waited on you in the window", async () => {
    show();
    await waitFor(() => expect(screen.getAllByRole("group")).toHaveLength(1));
    expect(screen.queryByRole("group", { name: /^Time waited$/ })).toBeNull();
  });

  it("opens a turn's terminal with its steps", async () => {
    const onSteps = show();
    await waitFor(() => expect(screen.getAllByRole("group")).toHaveLength(1));
    fireEvent.click(barsOf(/opus · fix login/)[0]);
    expect(onSteps).toHaveBeenCalledWith("t1");
  });

  it("says so when no session took a turn in the window", async () => {
    trails = { s1: [], s2: [], s3: [] };
    show();
    await waitFor(() => expect(screen.getByText(/No agent took a turn in the last hour/)).toBeDefined());
    expect(screen.getByText(/No agent took a turn/).textContent).toBe("No agent took a turn in the last hour. Each prompt shows here as a bar while it runs; turns are kept from when each machine's daemon started.");
    expect(screen.queryAllByRole("group")).toHaveLength(0);
  });

  it("reads a working session's trail every STEPS_EVERY, and one that waits only when its state changes, under the steps column's one entry", async () => {
    const { client, move } = await watch("working");
    await wait(5 * STEPS_EVERY + 100);
    expect(readsOf("s1")).toBe(6);
    move("waiting_for_you");
    await waitFor(() => expect(readsOf("s1")).toBe(7));
    await wait(60_000);
    expect(readsOf("s1")).toBe(7);
    move("idle");
    await waitFor(() => expect(readsOf("s1")).toBe(8));
    expect(client.getQueryCache().findAll({ queryKey: trailQuery("s1").queryKey })).toHaveLength(1);
  });

  it("reads an ended session's trail again only when the session moves, not when its factory run's step does", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const client = new QueryClient();
    const at = (step: string) => {
      const statuses = factoryStatus("p1", { o__r__162__1: ["w1"] });
      statuses.p1.runs[0].step = step;
      return (
        <QueryClientProvider client={client}>
          <Timeline machines={withFactory(fleet(withS1("finished"), listed()), statuses)} onSteps={vi.fn()} />
        </QueryClientProvider>
      );
    };
    const view = render(at("building"));
    await waitFor(() => expect(readsOf("s1")).toBe(1));
    expect(within(lane(/^opus .*fix login/)).getByText("Building")).toBeDefined();
    view.rerender(at("pr-open"));
    expect(within(lane(/^opus .*fix login/)).getByText("Waiting for merge")).toBeDefined();
    await wait(60_000);
    expect(readsOf("s1")).toBe(1);
  });

  it("keeps reading a working session after a failed read, at the back-off, and stops on a 404", async () => {
    refuse = { s1: 500 };
    await watch("working");
    await wait(STEPS_EVERY + 100);
    expect(readsOf("s1")).toBe(1);
    await wait(RETRY_EVERY - STEPS_EVERY);
    expect(readsOf("s1")).toBe(2);
    refuse = { s1: 404 };
    await wait(RETRY_EVERY);
    expect(readsOf("s1")).toBe(3);
    await wait(60_000);
    expect(readsOf("s1")).toBe(3);
  });
});

describe("Timeline of the whole fleet", () => {
  const theirs = (state: SessionState) => records.map((r) => (r.kind === "session" && r.body.id === "s4" ? { ...r, body: { ...r.body, state } } : r));

  it("reads the trail of a session another machine owns, through its owner, and draws its turn", async () => {
    trails = { s4: [m("prompt", "ship the fix", 20), tool("Bash", "$ cargo test", 19), m("done", "", 15)] };
    show(vi.fn(), theirs("idle"));
    await waitFor(() => expect(screen.getAllByRole("group")).toHaveLength(1));
    expect(barsOf(/opus · elsewhere/).map((b) => b.getAttribute("aria-label"))).toEqual(["“ship the fix”, 1 command, took 5m 0s, 20m ago"]);
    expect(screen.getByText("1 turn · 5m 0s of agent work · 1 tool call")).toBeDefined();
    expect(readsOf("s4")).toBe(1);
  });

  it.each([404, 400])("reads a session whose owner answers %i once, and still draws the others", async (status) => {
    refuse = { s4: status };
    vi.useFakeTimers({ shouldAdvanceTime: true });
    show(vi.fn(), theirs("working"));
    await waitFor(() => expect(readsOf("s4")).toBe(1));
    await wait(2 * RETRY_EVERY + STEPS_EVERY);
    expect(readsOf("s4")).toBe(1);
    expect(barsOf(/opus · fix login/)).toHaveLength(2);
  });

  it.each([
    [404, "never answered"],
    [400, "never answered"],
    [404, "answered before"],
  ])("reads a session whose owner answers %i (%s) again only when its state changes, not when the Timeline opens again, the window takes focus or the network comes back", async (status, before) => {
    if (before === "never answered") refuse = { s4: status };
    else trails = { s4: [m("prompt", "ship the fix", 20), m("done", "", 15)] };
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const client = new QueryClient();
    const at = (state: SessionState) => (
      <QueryClientProvider client={client}>
        <Timeline machines={fleet(theirs(state), listed())} onSteps={vi.fn()} />
      </QueryClientProvider>
    );
    const first = render(at("working"));
    await waitFor(() => expect(readsOf("s4")).toBe(1));
    if (before === "answered before") {
      refuse = { s4: status };
      await wait(STEPS_EVERY + 100);
      expect(readsOf("s4")).toBe(2);
    }
    const read = readsOf("s4");
    first.unmount();
    await wait(10 * MIN);
    const view = render(at("working"));
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
      onlineManager.setOnline(false);
      onlineManager.setOnline(true);
    });
    await wait(STEPS_EVERY + 100);
    expect(readsOf("s4")).toBe(read);
    view.rerender(at("idle"));
    await waitFor(() => expect(readsOf("s4")).toBe(read + 1));
    focusManager.setFocused(undefined);
  });

  it.each([404, 400])("reads a session whose owner answered %i again when the Timeline opens after its state changed while it was closed", async (status) => {
    refuse = { s4: status };
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const client = new QueryClient();
    const at = (state: SessionState) => (
      <QueryClientProvider client={client}>
        <Timeline machines={fleet(theirs(state), listed())} onSteps={vi.fn()} />
      </QueryClientProvider>
    );
    const first = render(at("working"));
    await waitFor(() => expect(readsOf("s4")).toBe(1));
    first.unmount();
    refuse = {};
    trails = { s4: [m("prompt", "ship the fix", 20), m("done", "", 15)] };
    render(at("idle"));
    await waitFor(() => expect(readsOf("s4")).toBe(2));
    await waitFor(() => expect(barsOf(/opus · elsewhere/)).toHaveLength(1));
    await wait(STEPS_EVERY + 100);
    expect(readsOf("s4")).toBe(2);
  });

  it("reads a session whose trail answered once, not twice, when the Timeline opens after its state changed while it was closed", async () => {
    trails = { s4: [m("prompt", "ship the fix", 20), m("done", "", 15)] };
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const client = new QueryClient();
    const at = (state: SessionState) => (
      <QueryClientProvider client={client}>
        <Timeline machines={fleet(theirs(state), listed())} onSteps={vi.fn()} />
      </QueryClientProvider>
    );
    const first = render(at("working"));
    await waitFor(() => expect(readsOf("s4")).toBe(1));
    first.unmount();
    render(at("idle"));
    await waitFor(() => expect(readsOf("s4")).toBe(2));
    await wait(STEPS_EVERY + 100);
    expect(readsOf("s4")).toBe(2);
  });

  it("does not let a view that cannot read a trail take its state change, so the Timeline still reads it when it opens", async () => {
    refuse = { s4: 404 };
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const client = new QueryClient();
    const at = (state: SessionState) => (
      <QueryClientProvider client={client}>
        <Timeline machines={fleet(theirs(state), listed())} onSteps={vi.fn()} />
      </QueryClientProvider>
    );
    function Unread({ state }: { state: string }) {
      useQuery({ ...trailQuery("s4"), enabled: false });
      useRereadTrailsOnChange(`s4=${state}`);
      return null;
    }
    const first = render(at("working"));
    await waitFor(() => expect(readsOf("s4")).toBe(1));
    first.unmount();
    const glance = render(
      <QueryClientProvider client={client}>
        <Unread state="ready" />
      </QueryClientProvider>,
    );
    glance.unmount();
    expect(readsOf("s4")).toBe(1);
    render(at("idle"));
    await waitFor(() => expect(readsOf("s4")).toBe(2));
  });

  it("forgets a trail whose owner answered 404 an hour after the Timeline closed, and reads it once when it opens", async () => {
    refuse = { s4: 404 };
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const client = new QueryClient();
    const at = () => (
      <QueryClientProvider client={client}>
        <Timeline machines={fleet(theirs("idle"), listed())} onSteps={vi.fn()} />
      </QueryClientProvider>
    );
    const first = render(at());
    await waitFor(() => expect(readsOf("s4")).toBe(1));
    first.unmount();
    await wait(GONE_KEPT - MIN);
    render(at()).unmount();
    expect(readsOf("s4")).toBe(1);
    await wait(GONE_KEPT + MIN);
    render(at());
    await waitFor(() => expect(readsOf("s4")).toBe(2));
  });

  it.each([
    [503, "fails for now"],
    [200, "answered"],
  ])("reads a quiet session whose owner answered %i (%s) again when the Timeline opens again, the window takes focus and the network comes back", async (status) => {
    if (status === 503) refuse = { s4: status };
    else trails = { s4: [m("prompt", "ship the fix", 20), m("done", "", 15)] };
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const client = new QueryClient();
    const at = () => (
      <QueryClientProvider client={client}>
        <Timeline machines={fleet(theirs("idle"), listed())} onSteps={vi.fn()} />
      </QueryClientProvider>
    );
    const first = render(at());
    await waitFor(() => expect(readsOf("s4")).toBe(1));
    first.unmount();
    render(at());
    await waitFor(() => expect(readsOf("s4")).toBe(2));
    act(() => {
      focusManager.setFocused(false);
      focusManager.setFocused(true);
    });
    await waitFor(() => expect(readsOf("s4")).toBe(3));
    act(() => {
      onlineManager.setOnline(false);
      onlineManager.setOnline(true);
    });
    await waitFor(() => expect(readsOf("s4")).toBe(4));
    focusManager.setFocused(undefined);
  });
});
