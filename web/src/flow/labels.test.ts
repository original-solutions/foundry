import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type FactoryStatus, type FactoryWaiting, setIssueLabels } from "../api";
import { changeLabels, forgetLabels, labelled, settleLabels, useLabels } from "./labels";

vi.mock("../api", async (importOriginal) => ({ ...(await importOriginal<typeof import("../api")>()), setIssueLabels: vi.fn() }));

const issue = (number: number, extra: Partial<FactoryWaiting> = {}): FactoryWaiting => ({ issue: number, title: `issue ${number}`, reason: "ready", run: null, ...extra });

function statusOf(project: string, ready: FactoryWaiting[]): FactoryStatus {
  return { project, pass: 1, holds: true, generation: 1, not_holding: null, idle: null, owner_ignored: false, ready, feedback_waiting: [], runs: [], held_up: [], gate_infra: [], finished: [], foreign: [], credential: null };
}

const LOST = "Can't reach the daemon at localhost. Check your connection, then try again.";
const BUSY = "#3 still has an earlier change with no answer; try again once it lands";

const order = (status: FactoryStatus | undefined) => status?.ready.map((entry) => `${entry.issue}${entry.high_priority ? "!" : ""}${entry.postponed ? "~" : ""}`);

describe("labelled", () => {
  it("returns the statuses it was given when nothing is pending", () => {
    const statuses = { p1: statusOf("p1", [issue(1)]) };
    expect(labelled(statuses, [])).toBe(statuses);
    expect(labelled(undefined, [{ project: "p1", issue: 1, change: { priority: "high" } }])).toBeUndefined();
  });

  it("orders a project's entries as the pass does: high first, then by number", () => {
    const statuses = { p1: statusOf("p1", [issue(7, { high_priority: true }), issue(2), issue(4), issue(9)]) };
    const shown = labelled(statuses, [
      { project: "p1", issue: 9, change: { priority: "high" } },
      { project: "p1", issue: 7, change: { priority: "normal" } },
    ]);
    expect(order(shown?.p1)).toEqual(["9!", "2", "4", "7"]);
  });

  it("marks a postponed or released entry without moving it in its project's list", () => {
    const statuses = { p1: statusOf("p1", [issue(1), issue(2, { postponed: true })]) };
    const shown = labelled(statuses, [
      { project: "p1", issue: 1, change: { postponed: true } },
      { project: "p1", issue: 2, change: { postponed: false } },
    ]);
    expect(order(shown?.p1)).toEqual(["1~", "2"]);
  });

  it("leaves other projects and unknown issues alone", () => {
    const other = statusOf("p2", [issue(5), issue(3)]);
    const statuses = { p1: statusOf("p1", [issue(1)]), p2: other };
    const shown = labelled(statuses, [{ project: "p1", issue: 8, change: { priority: "high" } }]);
    expect(shown?.p2).toBe(other);
    expect(order(shown?.p1)).toEqual(["1"]);
  });

  it("applies the later of two asks for one issue", () => {
    const statuses = { p1: statusOf("p1", [issue(1), issue(2)]) };
    const shown = labelled(statuses, [
      { project: "p1", issue: 2, change: { priority: "high", postponed: true } },
      { project: "p1", issue: 2, change: { priority: "normal" } },
    ]);
    expect(order(shown?.p1)).toEqual(["1", "2~"]);
  });
});

describe("held asks", () => {
  afterEach(() => {
    act(() => forgetLabels());
    vi.mocked(setIssueLabels).mockReset();
  });

  it("drops the field a later ask for the same issue sets, so a settled later change is not undone by the earlier one", async () => {
    vi.mocked(setIssueLabels).mockResolvedValue();
    const { result } = renderHook(() => useLabels());
    await act(() => changeLabels([{ project: "p1", issue: 2, change: { priority: "high", postponed: true } }]));
    await act(() => changeLabels([{ project: "p1", issue: 2, change: { priority: "normal" } }]));
    expect(result.current.asks).toEqual([
      { project: "p1", issue: 2, change: { priority: "high", postponed: true } },
      { project: "p1", issue: 2, change: { priority: "normal" } },
    ]);
    act(() => settleLabels({ p1: statusOf("p1", [issue(2), issue(3)]) }));
    expect(result.current.asks).toEqual([{ project: "p1", issue: 2, change: { postponed: true } }]);
    expect(order(labelled({ p1: statusOf("p1", [issue(2), issue(3)]) }, result.current.asks)?.p1)).toEqual(["2~", "3"]);
  });

  it("settling one issue's change leaves other issues' held changes alone", async () => {
    vi.mocked(setIssueLabels).mockResolvedValue();
    const { result } = renderHook(() => useLabels());
    await act(() =>
      changeLabels([
        { project: "p1", issue: 4, change: { priority: "high" } },
        { project: "p2", issue: 3, change: { priority: "high" } },
        { project: "p1", issue: 3, change: { priority: "high" } },
      ]),
    );
    act(() => settleLabels({ p1: statusOf("p1", [issue(3, { high_priority: true }), issue(4)]), p2: statusOf("p2", [issue(3)]) }));
    expect(result.current.asks).toEqual([
      { project: "p1", issue: 4, change: { priority: "high" } },
      { project: "p2", issue: 3, change: { priority: "high" } },
    ]);
  });

  function answers() {
    const pending: { ok: () => void; no: (reason: string) => void; lost: () => void }[] = [];
    vi.mocked(setIssueLabels).mockImplementation(
      () => new Promise<void>((resolve, reject) => pending.push({ ok: resolve, no: (reason) => reject(new Error(reason)), lost: () => reject(new TypeError(LOST)) })),
    );
    return pending;
  }

  it("sends a later change for the same issue only once the earlier one is answered, and another issue's at once", async () => {
    const pending = answers();
    const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
    const second = changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
    const other = changeLabels([{ project: "p1", issue: 4, change: { postponed: true } }]);
    await act(async () => {});
    expect(vi.mocked(setIssueLabels).mock.calls.map((call) => call.slice(0, 3))).toEqual([
      ["p1", 3, { priority: "high" }],
      ["p1", 4, { postponed: true }],
    ]);
    await act(async () => pending[0].ok());
    expect(vi.mocked(setIssueLabels).mock.calls[2].slice(0, 3)).toEqual(["p1", 3, { priority: "normal" }]);
    await act(async () => {
      pending[1].ok();
      pending[2].ok();
      await Promise.all([first, second, other]);
    });
  });

  it("sends a later change after an earlier one for the same issue was refused", async () => {
    const pending = answers();
    const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
    const second = changeLabels([{ project: "p1", issue: 3, change: { postponed: true } }]);
    await act(async () => pending[0].no("refused"));
    expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(2);
    await act(async () => {
      pending[1].ok();
      await Promise.all([first, second]);
    });
  });

  it("keeps a change held until its own request is answered, though a status already shows it", async () => {
    const pending = answers();
    const { result } = renderHook(() => useLabels());
    const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
    const second = changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
    await act(async () => pending[0].ok());
    act(() => settleLabels({ p1: statusOf("p1", [issue(3)]) }));
    expect(result.current.asks).toEqual([
      { project: "p1", issue: 3, change: { priority: "high" } },
      { project: "p1", issue: 3, change: { priority: "normal" } },
    ]);
    expect(order(labelled({ p1: statusOf("p1", [issue(3)]) }, result.current.asks)?.p1)).toEqual(["3"]);
    await act(async () => {
      pending[1].ok();
      await Promise.all([first, second]);
    });
    act(() => settleLabels({ p1: statusOf("p1", [issue(3)]) }));
    expect(result.current.asks).toEqual([]);
  });

  it("shows the earlier answered change again when a later one for the same issue is refused", async () => {
    const pending = answers();
    const { result } = renderHook(() => useLabels());
    const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
    await act(async () => pending[0].ok());
    const second = changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
    await act(async () => {
      pending[1].no("only the lease holder may label issues");
      await Promise.all([first, second]);
    });
    expect(result.current.asks).toEqual([{ project: "p1", issue: 3, change: { priority: "high" } }]);
    expect(result.current.alert).toBe("only the lease holder may label issues");
    expect(order(labelled({ p1: statusOf("p1", [issue(1), issue(3)]) }, result.current.asks)?.p1)).toEqual(["3!", "1"]);
  });

  describe("a request with no answer", () => {
    afterEach(() => {
      vi.useRealTimers();
    });

    it("gives up after 20 s, then refuses changes for that issue at once until the stalled write answers, and lets other issues' changes through", async () => {
      vi.useFakeTimers();
      const pending = answers();
      const { result } = renderHook(() => useLabels());
      let ended = false;
      void changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]).then(() => (ended = true));
      await act(async () => vi.advanceTimersByTime(19_999));
      expect(ended).toBe(false);
      expect(result.current.asks).toHaveLength(1);
      await act(async () => vi.advanceTimersByTime(1));
      expect(ended).toBe(true);
      expect(result.current.asks).toEqual([]);
      expect(result.current.alert).toBe("No answer in 20 s; the label may still change");
      await act(() => changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]));
      expect(result.current.asks).toEqual([]);
      expect(result.current.alert).toBe("#3 still has an earlier change with no answer; try again once it lands");
      const other = changeLabels([{ project: "p1", issue: 4, change: { priority: "high" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels).mock.calls).toEqual([
        ["p1", 3, { priority: "high" }],
        ["p1", 4, { priority: "high" }],
      ]);
      await act(async () => {
        pending[1].ok();
        await other;
      });
      await act(async () => pending[0].ok());
      const again = changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels).mock.calls[2]).toEqual(["p1", 3, { priority: "normal" }]);
      await act(async () => {
        pending[2].ok();
        await again;
      });
      expect(result.current.alert).toBeUndefined();
    });

    it("sends a change queued behind a write that ran past 20 s once that write answers, if its own 20 s has not run out", async () => {
      vi.useFakeTimers();
      const pending = answers();
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => vi.advanceTimersByTime(15_000));
      const second = changeLabels([{ project: "p1", issue: 3, change: { postponed: true } }]);
      await act(async () => vi.advanceTimersByTime(10_000));
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
      await act(async () => pending[0].ok());
      expect(vi.mocked(setIssueLabels).mock.calls[1]).toEqual(["p1", 3, { postponed: true }]);
      await act(async () => {
        pending[1].ok();
        await Promise.all([first, second]);
      });
    });

    it("never sends a change whose 20 s ran out while it waited behind an earlier write", async () => {
      vi.useFakeTimers();
      let stalled = () => {};
      vi.mocked(setIssueLabels).mockImplementationOnce(() => new Promise<void>((resolve) => (stalled = resolve)));
      const { result } = renderHook(() => useLabels());
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => vi.advanceTimersByTime(10_000));
      const second = changeLabels([{ project: "p1", issue: 3, change: { postponed: true } }]);
      await act(async () => vi.advanceTimersByTime(20_000));
      await act(async () => {
        await Promise.all([first, second]);
      });
      expect(result.current.asks).toEqual([]);
      expect(result.current.alert).toBe("No answer in 20 s; the label may still change");
      await act(async () => stalled());
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
    });

    it("frees the issue once a write that ran past 20 s is refused by the daemon, and sends the next change for it", async () => {
      vi.useFakeTimers();
      const pending = answers();
      const { result } = renderHook(() => useLabels());
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => vi.advanceTimersByTime(25_000));
      await act(async () => {
        pending[0].no("gh got no answer");
        await first;
      });
      const next = changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels).mock.calls).toEqual([
        ["p1", 3, { priority: "high" }],
        ["p1", 3, { priority: "normal" }],
      ]);
      await act(async () => {
        pending[1].ok();
        await next;
      });
      expect(result.current.alert).toBeUndefined();
    });
  });

  describe("a request that lost the daemon", () => {
    afterEach(() => vi.useRealTimers());

    it("keeps the issue refusing changes after the connection drops, as the daemon may still be writing, and lets other issues' changes through", async () => {
      vi.useFakeTimers();
      const pending = answers();
      const { result } = renderHook(() => useLabels());
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => vi.advanceTimersByTime(22_000));
      await act(async () => {
        pending[0].lost();
        await first;
      });
      await act(async () => vi.advanceTimersByTime(2_000));
      await act(() => changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]));
      expect(result.current.alert).toBe(BUSY);
      expect(result.current.asks).toEqual([]);
      const other = changeLabels([{ project: "p1", issue: 4, change: { priority: "high" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels).mock.calls).toEqual([
        ["p1", 3, { priority: "high" }],
        ["p1", 4, { priority: "high" }],
      ]);
      await act(async () => {
        pending[1].ok();
        await other;
      });
    });

    it("locks the issue after a connection drop even before 20 s", async () => {
      const pending = answers();
      const { result } = renderHook(() => useLabels());
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => {
        pending[0].lost();
        await first;
      });
      expect(result.current.alert).toBe(LOST);
      await act(() => changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]));
      expect(result.current.alert).toBe(BUSY);
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
    });

    it("never sends a change that was queued behind a write whose connection dropped", async () => {
      const pending = answers();
      const { result } = renderHook(() => useLabels());
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      const second = changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
      await act(async () => {
        pending[0].lost();
        await Promise.all([first, second]);
      });
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
      expect(result.current.asks).toEqual([]);
      expect(result.current.alert).toBe(BUSY);
    });

    it("frees the issue once a status shows the dropped write's change", async () => {
      const pending = answers();
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => {
        pending[0].lost();
        await first;
      });
      act(() => settleLabels({ p1: statusOf("p1", [issue(3)]) }));
      await act(() => changeLabels([{ project: "p1", issue: 3, change: { postponed: true } }]));
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
      act(() => settleLabels({ p1: statusOf("p1", [issue(3, { high_priority: true })]) }));
      const next = changeLabels([{ project: "p1", issue: 3, change: { postponed: true } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels).mock.calls[1]).toEqual(["p1", 3, { postponed: true }]);
      await act(async () => {
        pending[1].ok();
        await next;
      });
    });

    it("keeps the issue locked while statuses show the dropped write's change before any has shown otherwise", async () => {
      const pending = answers();
      const { result } = renderHook(() => useLabels());
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => {
        pending[0].lost();
        await first;
      });
      act(() => settleLabels({ p1: statusOf("p1", [issue(3, { high_priority: true })]) }));
      act(() => settleLabels({ p1: statusOf("p1", [issue(3, { high_priority: true })]) }));
      void changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
      expect(result.current.alert).toBe(BUSY);
      act(() => settleLabels({ p1: statusOf("p1", [issue(3)]) }));
      void changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
      act(() => settleLabels({ p1: statusOf("p1", [issue(3, { high_priority: true })]) }));
      const next = changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels).mock.calls[1]).toEqual(["p1", 3, { priority: "normal" }]);
      await act(async () => {
        pending[1].ok();
        await next;
      });
    });

    it("does not count a status that leaves the issue out as showing it without the change", async () => {
      const pending = answers();
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => {
        pending[0].lost();
        await first;
      });
      act(() => settleLabels(undefined));
      act(() => settleLabels({ p1: statusOf("p1", []) }));
      act(() => settleLabels({ p1: statusOf("p1", [issue(3, { high_priority: true })]) }));
      void changeLabels([{ project: "p1", issue: 3, change: { priority: "normal" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
    });

    it("frees the issue 5 minutes after the change was made when no status shows it", async () => {
      vi.useFakeTimers();
      const pending = answers();
      const first = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => vi.advanceTimersByTime(100_000));
      await act(async () => {
        pending[0].lost();
        await first;
      });
      await act(async () => vi.advanceTimersByTime(199_999));
      await act(() => changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]));
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(1);
      await act(async () => vi.advanceTimersByTime(1));
      const next = changeLabels([{ project: "p1", issue: 3, change: { priority: "high" } }]);
      await act(async () => {});
      expect(vi.mocked(setIssueLabels)).toHaveBeenCalledTimes(2);
      await act(async () => {
        pending[1].ok();
        await next;
      });
    });
  });
});
