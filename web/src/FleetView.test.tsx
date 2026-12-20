import { act, cleanup, renderHook, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { machineQuery } from "./api";
import { FleetViewProvider, useFleetView } from "./FleetView";
import { emptyState, SETTLED_FOR } from "./fleet";
import { keep, KEEP_AFTER, KEEP_EVERY, recall } from "./memory";
import { ME, sample, session, terminal, workspace } from "./test-fixtures";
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

  it("remembers the newest telemetry-only sample when the fleet next changes, so an offline reload shows the last numbers seen", async () => {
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
      await act(() => vi.advanceTimersByTimeAsync(KEEP_EVERY));
      expect(recall()?.records.find((r) => r.kind === "machine_sample")?.version).toBe(1);
      act(() => events.deliver(JSON.stringify({ type: "record", protocol: 1, record: workspace(ME, "w2", "add search") })));
      await act(() => vi.advanceTimersByTimeAsync(KEEP_EVERY));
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

describe("FleetViewProvider and the settled clock", () => {
  function Settled() {
    const { machines, now } = useFleetView();
    return <p>{`settled:${machines.flatMap((m) => (m.settled ?? []).map((s) => s.id)).join(",")}|${now > 0}`}</p>;
  }

  it("drops a settled session from the machines once its 7 days run out, with no record arriving, and hands out that one clock", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      mockFetch(json(200, { id: ME }));
      const { client } = await renderApp(
        <FleetViewProvider>
          <Settled />
        </FleetViewProvider>,
      );
      client.setQueryData(machineQuery.queryKey, ME);
      const talked = session(ME, "s1", "w1", "t1", "finished", { version: 3, since: Date.now() - SETTLED_FOR + 5_000 });
      const records = [sample(ME, 1), workspace(ME, "w1", "fix login"), terminal(ME, "t1", "w1", "exited", { deleted: true, version: 2 }), { ...talked, body: { ...talked.body, conversation: "c1" } }];
      const events = FakeSocket.last();
      act(() => events.open());
      act(() => events.deliver(JSON.stringify({ type: "state", protocol: 1, records, settings: emptyState.settings, held: {}, capabilities: {} })));
      expect(screen.getByText("settled:s1|true")).toBeDefined();

      await act(() => vi.advanceTimersByTimeAsync(6_000));
      expect(screen.getByText("settled:|true")).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });
});
