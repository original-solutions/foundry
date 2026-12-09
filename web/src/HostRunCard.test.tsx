import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostSession } from "./api";
import type { Keyboard, Power } from "./generated/wire";
import { GATE_EVERY, gateTail, HostRunCard, Keyboards, TAIL_LINES } from "./HostRunCard";
import type { HostRunItem, Lane } from "./lanes";
import { json } from "./test-utils";

const RUN = "o__r__162__1";
const EVENTS = `/api/factory/runs/${RUN}`;

let reads: string[] = [];
let answer: () => Response = () => json(404, { error: "no run" });

beforeEach(() => {
  reads = [];
  answer = () => json(404, { error: "no run" });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      reads.push(url);
      return answer();
    }),
  );
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const item = (lane: Lane, host: Partial<HostRunItem["host"]> = {}, extra: Partial<HostRunItem> = {}, mark: Partial<HostRunItem["mark"]> = {}): HostRunItem => ({
  run: RUN,
  lane,
  mark: {
    run: RUN,
    issue: 162,
    url: "https://github.com/o/r/issues/162",
    step: lane === "review" ? "pr-open" : lane === "triage" ? "claimed" : "building",
    ...(lane === "gate" && { gating: true }),
    ...mark,
  },
  title: "feat: the clock",
  project: "demo",
  machine: "machine-1",
  minutes: 7,
  host: { kind: "vims", workspace: "fac-162-build", unreachable: false, ...host },
  ...extra,
});

function show(run: HostRunItem, list = false) {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <HostRunCard run={run} list={list} />
    </QueryClientProvider>,
  );
}

const card = () => screen.getByRole("article", { name: "feat: the clock" });

const step = (n: number, text: string) => ({ run: RUN, generation: 1, ts: "", ms: n, event: "step_changed", data: { step: text } });
const output = (n: number, dir: string, error: string) => ({ run: RUN, generation: 1, ts: "", ms: n, event: "gate_cleanup_failed", data: { dir, error } });
const settle = async () => {
  await waitFor(() => expect(reads).toEqual([EVENTS]));
  await act(() => new Promise((done) => setTimeout(done, 20)));
};
const plain = (n: number, event: string, data: Record<string, unknown> = {}) => ({ run: RUN, generation: 1, ts: "", ms: n, event, data });
const sentBack = (n: number, attempt: number) => plain(n, "gate_sent_back", { attempt, run_ordinal: 1 });
const events = (...list: unknown[]) => () => json(200, { run: RUN, events: list });

describe("A Vims run's card", () => {
  const lanes: Lane[] = ["triage", "building", "gate", "review"];
  const powers: Power[] = ["running", "paused", "asleep", "stopped", "unknown"];

  describe.each(lanes)("in %s", (lane) => {
    it.each(powers)("shows the workspace's name, its power %s and its vims shell command, and reads only the run's events in its gate", async (power) => {
      show(item(lane, { power }));
      const run = card();
      expect(within(run).getByText("fac-162-build")).toBeDefined();
      expect(within(run).getByText(power)).toBeDefined();
      expect(within(run).getByText("vims shell fac-162-build").closest("code")).not.toBeNull();
      expect(within(run).getByRole("link", { name: "factory #162" }).getAttribute("href")).toBe("https://github.com/o/r/issues/162");
      expect(within(run).getByText("demo")).toBeDefined();
      if (lane === "gate") await waitFor(() => expect(reads).toEqual([EVENTS]));
      else await act(() => new Promise((done) => setTimeout(done, 20)));
      expect(reads).toEqual(lane === "gate" ? [EVENTS] : []);
    });
  });

  it("shows the power of a run from an older peer, which sends none, as unknown", () => {
    show(item("building"));
    expect(within(card()).getByText("unknown")).toBeDefined();
  });

  it("says what the run waits on, and that Vims is not answering when it is unreachable", () => {
    show(item("building", { power: "asleep", waits_on: "the quota" }));
    expect(within(card()).getByText("Waits on the quota")).toBeDefined();
    cleanup();
    show(item("building", { unreachable: true }));
    expect(within(card()).getByText("Waits on Vims, which is not answering")).toBeDefined();
    cleanup();
    show(item("building", { power: "running" }));
    expect(within(card()).queryByText(/^Waits on/)).toBeNull();
  });

  it("says the command works only while the workspace runs, unless it runs", () => {
    show(item("building", { power: "asleep" }));
    expect(within(card()).getByText("It works only while the workspace runs.")).toBeDefined();
    cleanup();
    show(item("building", { power: "running" }));
    expect(within(card()).queryByText("It works only while the workspace runs.")).toBeNull();
  });

  it("names its gate attempt on its factory mark", () => {
    show(item("gate", { power: "running" }, {}, { gateTries: 1 }));
    expect(within(card()).getByRole("link", { name: "factory #162" }).getAttribute("title")).toMatch(/attempt 2/);
  });

  it("puts its vims shell command on the clipboard with Copy", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    show(item("building", { power: "running" }));
    fireEvent.click(within(card()).getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("vims shell fac-162-build"));
    expect(await within(card()).findByRole("button", { name: "Copied" })).toBeDefined();
  });

  it("selects the command when the clipboard is refused", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => Promise.reject(new Error("no"))) } });
    show(item("building", { power: "running" }));
    fireEvent.click(within(card()).getByRole("button", { name: "Copy" }));
    expect(await within(card()).findByText("Selected: press Ctrl+C or ⌘C to copy it.")).toBeDefined();
    expect(window.getSelection()?.toString()).toBe("vims shell fac-162-build");
  });

  it("names a host this build does not know by its kind, and offers no command for it", () => {
    show(item("building", { kind: "elsewhere" as never, power: "running" }));
    expect(within(card()).getByText("elsewhere")).toBeDefined();
    expect(within(card()).queryByRole("button", { name: "Copy" })).toBeNull();
    expect(within(card()).queryByText(/shell/)).toBeNull();
  });

  it("names a run with no title by its issue", () => {
    show(item("building", {}, { title: "" }));
    expect(screen.getByRole("article", { name: "Issue 162" })).toBeDefined();
  });

  it("links its pull request when the run names one", () => {
    show(item("review", {}, {}, { prUrl: "https://github.com/o/r/pull/12" }));
    expect(within(card()).getByRole("link", { name: "PR #12" }).getAttribute("href")).toBe("https://github.com/o/r/pull/12");
  });

  it("draws as a line in the list, with the same facts", () => {
    show(item("gate", { power: "paused" }), true);
    const run = card();
    expect(within(run).getByText("fac-162-build")).toBeDefined();
    expect(within(run).getByText("paused")).toBeDefined();
    expect(within(run).getByText("vims shell fac-162-build")).toBeDefined();
  });
});

describe("A Vims run's gate output", () => {
  const requested = (n: number, attempt: number, k: number) => step(n, `gate-requested ${attempt} ${k} abc def machine-1`);

  it("shows the output tail of the gate the run is in from the run's events", async () => {
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "old\nfailed once"), step(2, "gate-ended 1 2"), requested(3, 2, 2), output(4, "fac/162-1-g2", "cargo test\nall passed"), step(5, "gate-ended 2 0"));
    show(item("gate", { power: "asleep" }, {}, { gateTries: 1 }));
    const tail = await within(card()).findByRole("region", { name: "Gate output" });
    expect(tail.textContent).toContain("all passed");
    expect(tail.textContent).toContain("gate 2");
    expect(tail.textContent).not.toContain("failed once");
    expect(reads).toEqual([EVENTS]);
  });

  it("shows no earlier gate's output while the gate the run is in has none yet", async () => {
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "failed once"), step(2, "gate-ended 1 2"), requested(3, 2, 2));
    show(item("gate", { power: "running" }, {}, { gateTries: 1 }));
    await settle();
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
  });

  it("reads the run's events again while it is in its gate, and shows the gate's output once it is written", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    answer = events(requested(0, 1, 1));
    show(item("gate", { power: "running" }));
    await settle();
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "test login ... FAILED"), step(2, "gate-ended 1 101"));
    await act(() => vi.advanceTimersByTimeAsync(GATE_EVERY));
    const tail = await within(card()).findByRole("region", { name: "Gate output" });
    expect(tail.textContent).toContain("test login ... FAILED");
    expect(within(tail).getByText("Exit code 101")).toBeDefined();
    expect(reads).toEqual([EVENTS, EVENTS]);
  });

  it.each(["gate_sent_back", "feedback_relaunching", "feedback_forwarding", "regate_relaunching"])(
    "shows no output of a gate whose verdict was acted on (%s) while the next gate waits to be placed",
    async (acted) => {
      answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "test login ... FAILED"), step(2, "gate-ended 1 101"), plain(3, acted));
      show(item("gate", { power: "running" }, {}, { gateTries: 1 }));
      await settle();
      expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    },
  );

  it("shows the output of a gate placed after an earlier verdict was acted on", async () => {
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "old"), step(2, "gate-ended 1 101"), plain(3, "gate_sent_back"), requested(4, 2, 2), output(5, "fac/162-1-g2", "new output"));
    show(item("gate", { power: "running" }, {}, { gateTries: 1 }));
    expect((await within(card()).findByRole("region", { name: "Gate output" })).textContent).toContain("new output");
  });

  it("shows a gate's output in the gate lane when the events name no gate requested", async () => {
    answer = events(output(1, "fac/162-1-g1", "from an older log"));
    show(item("gate", { power: "running" }));
    expect((await within(card()).findByRole("region", { name: "Gate output" })).textContent).toContain("from an older log");
  });

  it("reads the run's events once in building, never on a timer", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "failed"), step(2, "gate-ended 1 1"));
    show(item("building", { power: "running" }, {}, { gateTries: 1 }));
    await settle();
    await act(() => vi.advanceTimersByTimeAsync(GATE_EVERY * 3));
    expect(reads).toEqual([EVENTS]);
  });

  it("shows the end of a long output, not its start", async () => {
    const long = Array.from({ length: TAIL_LINES + 10 }, (_, i) => `line ${i + 1}`).join("\n");
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", long));
    show(item("gate", { power: "running" }));
    const tail = await within(card()).findByRole("region", { name: "Gate output" });
    expect(tail.textContent).toContain(`line ${TAIL_LINES + 10}`);
    expect(tail.textContent).toContain("line 11\n");
    expect(tail.textContent).not.toContain("line 10\n");
    expect(tail.textContent).not.toMatch(/line 1\n/);
  });

  describe("box", () => {
    beforeEach(() => {
      Object.defineProperty(HTMLElement.prototype, "scrollHeight", { configurable: true, get: () => 480 });
    });
    afterEach(() => {
      delete (HTMLElement.prototype as { scrollHeight?: number }).scrollHeight;
    });

    it("opens scrolled to its newest line", async () => {
      const long = Array.from({ length: TAIL_LINES + 10 }, (_, i) => `line ${i + 1}`).join("\n");
      answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", long));
      show(item("gate", { power: "running" }));
      const tail = await within(card()).findByRole("region", { name: "Gate output" });
      expect(tail.querySelector("pre")?.scrollTop).toBe(480);
    });

    it("scrolls to the newest line again when a read brings new output", async () => {
      vi.useFakeTimers({ shouldAdvanceTime: true });
      answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "cargo build"));
      show(item("gate", { power: "running" }));
      const tail = await within(card()).findByRole("region", { name: "Gate output" });
      const box = tail.querySelector("pre")!;
      box.scrollTop = 0;
      answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "cargo build\ncargo test\ntest login ... FAILED"));
      await act(() => vi.advanceTimersByTimeAsync(GATE_EVERY));
      await waitFor(() => expect(box.textContent).toContain("test login ... FAILED"));
      expect(box.scrollTop).toBe(480);
    });
  });

  it("shows the failed gate's output and its exit code once the run is sent back to building", async () => {
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "$ cargo test\ntest a ... FAILED"), step(2, "gate-ended 1 101"), sentBack(3, 1));
    show(item("building", { power: "running" }, {}, { gateTries: 1 }));
    const tail = await within(card()).findByRole("region", { name: "Gate output" });
    expect(tail.textContent).toContain("test a ... FAILED");
    expect(within(tail).getByText("Exit code 101")).toBeDefined();
  });

  it.each([
    ["a merge conflict", [plain(4, "gate_command", { attempt: 2, command: "merge", exit_code: 1, duration_ms: 0 }), step(5, "gate-failing 2 conflict"), sentBack(6, 2)]],
    ["its checks in CI", [step(4, "ci-waiting 2 abc 1 0 main"), sentBack(5, 2)]],
  ])("shows no earlier attempt's gate output in building once a later attempt failed on %s with no gate of its own", async (_, later) => {
    answer = events(requested(0, 1, 1), output(1, "fac/162-1-g1", "attempt one's failure"), step(2, "gate-ended 1 101"), sentBack(3, 1), ...later);
    show(item("building", { power: "running" }, {}, { gateTries: 2 }));
    await settle();
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
  });

  it("reads nothing in building before any gate ran, and shows no gate output there after a gate that passed", async () => {
    answer = events(output(1, "fac/162-1-g1", "stray"), step(2, "gate-ended 1 1"));
    show(item("building", { power: "running" }));
    await act(() => new Promise((done) => setTimeout(done, 20)));
    expect(reads).toEqual([]);
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    cleanup();
    answer = events(output(1, "fac/162-1-g1", "all passed"), step(2, "gate-ended 1 0"));
    show(item("building", { power: "running" }, {}, { gateTries: 1 }));
    await settle();
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
  });

  it("shows no gate output and sends no request in triage or review", async () => {
    show(item("triage", { power: "running" }));
    cleanup();
    show(item("review", { power: "running" }));
    await new Promise((done) => setTimeout(done, 20));
    expect(reads).toEqual([]);
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
  });

  it("shows no gate output when the run's events cannot be read", async () => {
    answer = () => json(404, { error: "no run" });
    show(item("gate", { power: "running" }));
    await settle();
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    expect(within(card()).getByText("vims shell fac-162-build")).toBeDefined();
  });
});

describe("gateTail", () => {
  it("is the newest output of a gate of this run, with its exit code once it ended, and the newest gate requested", () => {
    const list = [step(0, "gate-requested 1 1 a b m"), output(1, "fac/162-1-g1", "one"), step(2, "gate-ended 1 2"), step(3, "gate-requested 2 2 a b m"), output(4, "fac/162-1-g2", "two")];
    expect(gateTail(RUN, list)).toEqual({ tail: { gate: 2, attempt: 2, text: "two" }, requested: 2, latest: 2 });
    expect(gateTail(RUN, [...list, step(5, "gate-ended 2 0")])).toEqual({ tail: { gate: 2, attempt: 2, text: "two", code: 0 }, requested: 2, latest: 2 });
    expect(gateTail(RUN, [...list, step(5, "gate-requested 2 3 a b m")])).toEqual({ tail: { gate: 2, attempt: 2, text: "two" }, requested: 3, latest: 2 });
  });

  it("names the newest attempt any gate step of the run names", () => {
    const list = [step(0, "gate-requested 1 1 a b m"), output(1, "fac/162-1-g1", "one"), sentBack(2, 1)];
    expect(gateTail(RUN, list).latest).toBe(1);
    expect(gateTail(RUN, [...list, plain(3, "gate_command", { attempt: 2 })]).latest).toBe(2);
    expect(gateTail(RUN, [...list, step(3, "gate-failing 3 conflict")]).latest).toBe(3);
    expect(gateTail(RUN, [...list, step(3, "ci-waiting 4 abc 1 0 main")]).latest).toBe(4);
    expect(gateTail(RUN, [...list, sentBack(3, 5)]).latest).toBe(5);
  });

  it("reads only the outputs named for this run's gates, never a cleanup of another checkout", () => {
    expect(gateTail(RUN, [output(1, "/tmp/checkout", "rm failed"), output(2, "fac/162-2-g1", "another attempt"), output(3, "fac/170-1-g1", "another issue")])).toEqual({});
  });

  it("reads any gate's name when the run's id names no issue", () => {
    expect(gateTail("opaque", [output(1, "fac/9-1-g3", "tail")])).toEqual({ tail: { gate: 3, text: "tail" } });
  });

  describe("a gate session's receipt", () => {
    const placed = (n: number, attempt: number, k: number) => step(n, `gate-session-requested ${attempt} ${k} abc def 00000000-0000-0000-0000-000000000002`);
    const blocks = "## Gate\n- cargo test: exit 101";
    const rejected = [placed(0, 1, 1), output(1, "fac/162-1-g1", blocks), step(2, "gate-receipt-failed 1"), sentBack(3, 1)];
    const passed = [placed(0, 1, 1), output(1, "fac/162-1-g1", "all checks passed"), step(2, "gate-receipt-passed 1")];

    it("maps a gate session's gate to its attempt and names it requested, as a gate-requested step does", () => {
      expect(gateTail(RUN, [placed(0, 1, 1), output(1, "fac/162-1-g1", blocks)])).toEqual({ tail: { gate: 1, attempt: 1, text: blocks }, requested: 1, latest: 1 });
      expect(gateTail(RUN, [placed(0, 3, 2)]).latest).toBe(3);
    });

    it("reads a rejected receipt's blocks as the failed tail of its gate", () => {
      expect(gateTail(RUN, rejected)).toEqual({ tail: { gate: 1, attempt: 1, text: blocks, rejected: true }, requested: 1, latest: 1, spent: true });
    });

    it("clears spent when a gate session is placed after a verdict was acted on", () => {
      expect(gateTail(RUN, [...rejected, placed(4, 2, 2)])).toEqual({ tail: { gate: 1, attempt: 1, text: blocks, rejected: true }, requested: 2, latest: 2 });
    });

    it("shows a rejected receipt's blocks in the building lane", async () => {
      answer = events(...rejected);
      show(item("building", { power: "running" }, {}, { gateTries: 1 }));
      const tail = await within(card()).findByRole("region", { name: "Gate output" });
      expect(tail.textContent).toContain("cargo test: exit 101");
      expect(tail.textContent).toContain("gate 1");
      expect(tail.textContent).not.toContain("Exit code");
    });

    it("shows a rejected receipt's blocks in the building lane for a sent-back run whose gate retries are unspent", async () => {
      answer = events(...rejected);
      show(item("building", { power: "running" }, {}, { prUrl: "https://github.com/o/r/pull/12" }));
      const tail = await within(card()).findByRole("region", { name: "Gate output" });
      expect(tail.textContent).toContain("cargo test: exit 101");
      expect(tail.textContent).toContain("gate 1");
    });

    it("marks only the gate whose receipt was rejected", async () => {
      const later = [...rejected, placed(4, 2, 2), output(5, "fac/162-1-g2", "all checks passed"), step(6, "gate-receipt-passed 2")];
      expect(gateTail(RUN, later)).toEqual({ tail: { gate: 2, attempt: 2, text: "all checks passed" }, requested: 2, latest: 2 });
      answer = events(...later, sentBack(7, 2));
      show(item("building", { power: "running" }, {}, { gateTries: 1, prUrl: "https://github.com/o/r/pull/12" }));
      await settle();
      expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    });

    it("shows no tail in the building lane for a receipt that passed", async () => {
      answer = events(...passed);
      show(item("building", { power: "running" }, {}, { gateTries: 1 }));
      await settle();
      expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    });
  });
});

describe("Take over and Hand back", () => {
  let posts: string[] = [];
  let refuse: string | undefined;

  beforeEach(() => {
    posts = [];
    refuse = undefined;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        if (init?.method === "POST") {
          posts.push(url);
          return refuse ? json(409, { error: refuse }) : new Response(null, { status: 204 });
        }
        return json(404, { error: "no run" });
      }),
    );
  });

  const held = (keyboard: Keyboard, over: Partial<HostSession> = {}): HostSession => ({
    session: "s1",
    generation: 1,
    owner: "machine-1",
    workspace: "w1",
    project: "p1",
    task: { kind: "factory", run: RUN },
    state: "working",
    offset: 0,
    prompts: 1,
    steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
    keyboard,
    power: "running",
    ...over,
  });

  function offer(run: HostRunItem, sessions: HostSession[]) {
    return render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { mutations: { retry: false } } })}>
        <Keyboards.Provider value={{ sessions }}>
          <HostRunCard run={run} />
        </Keyboards.Provider>
      </QueryClientProvider>,
    );
  }

  const take = () => within(card()).queryByRole("button", { name: "Take over" });
  const hand = () => within(card()).queryByRole("button", { name: "Hand back" });

  it("offers Take over while the run is building and its build is not at rest for its gate", () => {
    offer(item("building"), [held({ holder: "factory" })]);
    expect(take()).not.toBeNull();
    expect(hand()).toBeNull();
  });

  it("does not offer Take over while the build is at rest for its gate, or the run is not building", () => {
    offer(item("gate"), [held({ holder: "factory" })]);
    expect(take()).toBeNull();
    cleanup();
    offer(item("review"), [held({ holder: "factory" })]);
    expect(take()).toBeNull();
    cleanup();
    offer(item("triage"), [held({ holder: "factory" })]);
    expect(take()).toBeNull();
  });

  it("offers nothing on a finished or failed session, or one that is not the run's", () => {
    for (const state of ["finished", "failed"] as const) {
      offer(item("building"), [held({ holder: "factory" }, { state })]);
      expect(take()).toBeNull();
      cleanup();
      offer(item("building"), [held({ holder: "person" }, { state })]);
      expect(hand()).toBeNull();
      cleanup();
    }
    offer(item("building"), [held({ holder: "factory" }, { task: { kind: "manual" } })]);
    expect(take()).toBeNull();
  });

  it("offers no keyboard button on a factory session of another run", () => {
    offer(item("building"), [held({ holder: "factory" }, { task: { kind: "factory", run: "o__r__999__1" } })]);
    expect(take()).toBeNull();
    expect(hand()).toBeNull();
  });

  it("offers Hand back while the person holds the keyboard, even when the build is at rest for its gate", () => {
    offer(item("gate"), [held({ holder: "person" })]);
    expect(hand()).not.toBeNull();
    expect(take()).toBeNull();
  });

  it("offers neither while the keyboard is being handed back", () => {
    offer(item("building"), [held({ holder: "handing_back", target: 3 })]);
    expect(take()).toBeNull();
    expect(hand()).toBeNull();
  });

  it("posts Take over and Hand back to the session", async () => {
    offer(item("building"), [held({ holder: "factory" })]);
    fireEvent.click(take()!);
    await waitFor(() => expect(posts).toEqual(["/api/sessions/s1/take-over"]));
    cleanup();
    offer(item("building"), [held({ holder: "person" })]);
    fireEvent.click(hand()!);
    await waitFor(() => expect(posts).toEqual(["/api/sessions/s1/take-over", "/api/sessions/s1/hand-back"]));
  });

  it("offers Take over on the live session of the run when an ended one is listed before it", async () => {
    offer(item("building"), [held({ holder: "factory" }, { session: "ended", state: "finished" }), held({ holder: "factory" }, { session: "live" })]);
    fireEvent.click(take()!);
    await waitFor(() => expect(posts).toEqual(["/api/sessions/live/take-over"]));
  });

  it("shows the refusal when the server answers 409", async () => {
    refuse = "a send is unsettled";
    offer(item("building"), [held({ holder: "factory" })]);
    fireEvent.click(take()!);
    expect((await within(card()).findByRole("alert")).textContent).toBe("Could not take over: a send is unsettled.");
    cleanup();
    refuse = "not yours";
    offer(item("building"), [held({ holder: "person" })]);
    fireEvent.click(hand()!);
    expect((await within(card()).findByRole("alert")).textContent).toBe("Could not hand back: not yours.");
  });
});
