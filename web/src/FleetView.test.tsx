import { act, cleanup, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery } from "./api";
import { FleetViewProvider, useFleetView } from "./FleetView";
import { emptyState } from "./fleet";
import { keep, KEEP_AFTER, recall } from "./memory";
import { ME, sample, workspace } from "./test-fixtures";
import { FakeSocket, json, mockFetch, renderApp, withFleet } from "./test-utils";
import type { MachineView } from "./fleet";

function Reader() {
  const { machines, stale, state } = useFleetView();
  return (
    <p>
      {machines.map((m) => m.name).join(",")}|{String(stale)}|{state.records.length}|{state.records.map((r) => r.kind).join(",")}
    </p>
  );
}

beforeEach(() => {
  localStorage.clear();
  FakeSocket.install();
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("useFleetView", () => {
  it("throws outside a provider", () => {
    const quiet = vi.spyOn(console, "error").mockImplementation(() => {});
    expect(() => renderHook(() => useFleetView())).toThrow("useFleetView needs a FleetViewProvider");
    quiet.mockRestore();
  });

  it("hands a component the machines and stale it was given under withFleet", async () => {
    await renderApp(withFleet(<Reader />, { machines: [{ name: "alpha" } as MachineView], stale: true }));
    expect(screen.getByText(/^alpha\|true\|/)).toBeDefined();
  });

  it("holds a remembered fleet as stale until the daemon's state arrives", async () => {
    mockFetch(json(200, { id: ME }));
    const records = [sample(ME, 1), workspace(ME, "w1", "fix login")];
    keep({ ...emptyState, records, synced: true }, Date.now() - 180_000);
    const { client } = await renderApp(
      <FleetViewProvider>
        <Reader />
      </FleetViewProvider>,
    );
    client.setQueryData(machineQuery.queryKey, ME);
    expect(screen.getByText(/\|true\|2\|/)).toBeDefined();
    expect(screen.getByText(/workspace/)).toBeDefined();

    const events = FakeSocket.last();
    act(() => events.open());
    act(() => events.deliver(JSON.stringify({ type: "state", protocol: 1, records: [sample(ME, 1)], settings: emptyState.settings, held: {}, capabilities: {} })));
    expect(screen.getByText(/\|false\|1\|/)).toBeDefined();
  });

  it("never remembers the fleet when the link is lost before it is kept", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      mockFetch(json(200, { id: ME }));
      await renderApp(
        <FleetViewProvider>
          <Reader />
        </FleetViewProvider>,
      );
      const events = FakeSocket.last();
      act(() => events.open());
      act(() => events.deliver(JSON.stringify({ type: "state", protocol: 1, records: [workspace(ME, "w1", "fix login")], settings: emptyState.settings, held: {}, capabilities: {} })));
      expect(screen.getByText(/\|false\|1\|workspace/)).toBeDefined();
      act(() => events.end(1006));
      await act(() => vi.advanceTimersByTimeAsync(KEEP_AFTER));
      expect(recall()).toBeUndefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("remembers the newest telemetry-only sample, so an offline reload shows the last numbers seen", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      mockFetch(json(200, { id: ME }));
      await renderApp(
        <FleetViewProvider>
          <Reader />
        </FleetViewProvider>,
      );
      const events = FakeSocket.last();
      act(() => events.open());
      act(() => events.deliver(JSON.stringify({ type: "state", protocol: 1, records: [sample(ME, 1, { load: 0.2 }), workspace(ME, "w1", "fix login")], settings: emptyState.settings, held: {}, capabilities: {} })));
      await act(() => vi.advanceTimersByTimeAsync(KEEP_AFTER));
      act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 2, { load: 0.9, sessions: 7 }) })));
      await act(() => vi.advanceTimersByTimeAsync(KEEP_AFTER));
      const kept = recall()?.records.find((r) => r.kind === "machine_sample");
      expect(kept?.version).toBe(2);
      expect(kept?.kind === "machine_sample" && kept.body.load_per_core).toBe(0.9);
      expect(kept?.kind === "machine_sample" && kept.body.sessions).toBe(7);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not re-render structural fleet readers on telemetry-only machine_sample updates", async () => {
    mockFetch(json(200, { id: ME }));
    const seen: unknown[] = [];
    function CountingReader() {
      const { machines } = useFleetView();
      seen.push(machines);
      return <p>machines {machines.length}</p>;
    }
    await renderApp(
      <FleetViewProvider>
        <CountingReader />
      </FleetViewProvider>,
    );
    const events = FakeSocket.last();
    act(() => events.open());
    act(() =>
      events.deliver(
        JSON.stringify({
          type: "state",
          protocol: 1,
          records: [sample(ME, 1, { load: 0.2 }), workspace(ME, "w1", "fix login")],
          settings: emptyState.settings,
          held: {},
          capabilities: {},
        }),
      ),
    );
    const rendersAfterState = seen.length;
    const machinesAfterState = seen.at(-1);

    act(() => {
      for (let v = 2; v <= 10; v += 1) {
        events.deliver(
          JSON.stringify({
            type: "record",
            protocol: 1,
            record: sample(ME, v, { load: 0.2 + v * 0.05 }),
          }),
        );
      }
    });

    expect(seen.length).toBe(rendersAfterState);
    expect(seen.at(-1)).toBe(machinesAfterState);
  });
});
