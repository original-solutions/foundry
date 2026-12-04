import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Power } from "./generated/wire";
import { gateTail, HostRunCard } from "./HostRunCard";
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
  vi.unstubAllGlobals();
});

const item = (lane: Lane, host: Partial<HostRunItem["host"]> = {}, extra: Partial<HostRunItem> = {}): HostRunItem => ({
  run: RUN,
  lane,
  issue: 162,
  url: "https://github.com/o/r/issues/162",
  title: "feat: the clock",
  project: "demo",
  machine: "machine-1",
  minutes: 7,
  step: lane === "review" ? "pr-open" : lane === "triage" ? "claimed" : "building",
  gating: lane === "gate",
  gateTries: 0,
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
const events = (...list: unknown[]) => () => json(200, { run: RUN, events: list });

describe("A Vims run's card", () => {
  const lanes: Lane[] = ["triage", "building", "gate", "review"];
  const powers: Power[] = ["running", "paused", "asleep", "stopped", "unknown"];

  describe.each(lanes)("in %s", (lane) => {
    it.each(powers)("shows the workspace's name, its power %s and its vims shell command", async (power) => {
      show(item(lane, { power }));
      const run = card();
      expect(within(run).getByText("fac-162-build")).toBeDefined();
      expect(within(run).getByText(power)).toBeDefined();
      expect(within(run).getByText("vims shell fac-162-build").closest("code")).not.toBeNull();
      expect(within(run).getByRole("link", { name: "factory #162" }).getAttribute("href")).toBe("https://github.com/o/r/issues/162");
      expect(within(run).getByText("demo")).toBeDefined();
      await waitFor(() => expect(reads.every((url) => url === EVENTS)).toBe(true));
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

  it("puts its vims shell command on the clipboard with Copy", async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    show(item("building", { power: "running" }));
    fireEvent.click(within(card()).getByRole("button", { name: "Copy" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("vims shell fac-162-build"));
    expect(within(card()).getByRole("button", { name: "Copied" })).toBeDefined();
  });

  it("selects the command when the clipboard is refused", async () => {
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText: vi.fn(async () => Promise.reject(new Error("no"))) } });
    show(item("building", { power: "running" }));
    fireEvent.click(within(card()).getByRole("button", { name: "Copy" }));
    expect(await within(card()).findByText("Selected: press Ctrl+C or ⌘C to copy it.")).toBeDefined();
    expect(window.getSelection()?.toString()).toBe("vims shell fac-162-build");
  });

  it("names a run with no title by its issue", () => {
    show(item("building", {}, { title: "" }));
    expect(screen.getByRole("article", { name: "Issue 162" })).toBeDefined();
  });

  it("links its pull request when the run names one", () => {
    show(item("review", {}, { pr: { number: 12, url: "https://github.com/o/r/pull/12" } }));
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
  it("shows the newest gate's output tail from the run's events while the run is in its gate", async () => {
    answer = events(output(1, "fac/162-1-g1", "old\nfailed once"), step(2, "gate-ended 1 2"), output(3, "fac/162-1-g2", "cargo test\nall passed"), step(4, "gate-ended 2 0"));
    show(item("gate", { power: "asleep" }));
    const tail = await within(card()).findByRole("region", { name: "Gate output" });
    expect(tail.textContent).toContain("all passed");
    expect(tail.textContent).not.toContain("failed once");
    expect(reads).toEqual([EVENTS]);
  });

  it("shows the failed gate's output and its exit code once the run is back in building", async () => {
    answer = events(output(1, "fac/162-1-g1", "$ cargo test\ntest a ... FAILED"), step(2, "gate-ended 1 101"));
    show(item("building", { power: "running" }));
    const tail = await within(card()).findByRole("region", { name: "Gate output" });
    expect(tail.textContent).toContain("test a ... FAILED");
    expect(within(tail).getByText("Exit code 101")).toBeDefined();
  });

  it("shows no gate output in building before any gate ran, or after a gate that passed", async () => {
    answer = events(step(1, "branch-pushed abc"));
    show(item("building", { power: "running" }));
    await waitFor(() => expect(reads).toEqual([EVENTS]));
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    cleanup();
    reads = [];
    answer = events(output(1, "fac/162-1-g1", "all passed"), step(2, "gate-ended 1 0"));
    show(item("building", { power: "running" }));
    await waitFor(() => expect(reads).toEqual([EVENTS]));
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
    await waitFor(() => expect(reads).toEqual([EVENTS]));
    expect(within(card()).queryByRole("region", { name: "Gate output" })).toBeNull();
    expect(within(card()).getByText("vims shell fac-162-build")).toBeDefined();
  });
});

describe("gateTail", () => {
  it("is the newest output of a gate of this run, with its exit code once it ended", () => {
    const list = [output(1, "fac/162-1-g1", "one"), step(2, "gate-ended 1 2"), output(3, "fac/162-1-g2", "two")];
    expect(gateTail(RUN, list)).toEqual({ gate: 2, text: "two" });
    expect(gateTail(RUN, [...list, step(4, "gate-ended 2 0")])).toEqual({ gate: 2, text: "two", code: 0 });
  });

  it("reads only the outputs named for this run's gates, never a cleanup of another checkout", () => {
    expect(gateTail(RUN, [output(1, "/tmp/checkout", "rm failed"), output(2, "fac/162-2-g1", "another attempt"), output(3, "fac/170-1-g1", "another issue")])).toBeUndefined();
  });

  it("reads any gate's name when the run's id names no issue", () => {
    expect(gateTail("opaque", [output(1, "fac/9-1-g3", "tail")])).toEqual({ gate: 3, text: "tail" });
  });
});
