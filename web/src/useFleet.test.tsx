import { act, render, screen } from "@testing-library/react";
import { useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, HostSession, MachineSample, ManualWorkspace, UiMessage } from "./api";
import type { FleetState } from "./fleet";
import { sample, settings, workspace, ME } from "./test-fixtures";
import { FakeSocket } from "./test-utils";
import { useFleet } from "./useFleet";
import { EVENTS_SILENT_SECONDS } from "./generated/limits";
import { reloadIfStale } from "./fresh";

vi.mock("./fresh", () => ({ reloadIfStale: vi.fn(async () => {}) }));

function Probe() {
  const { state, connected } = useFleet();
  return (
    <p>
      {connected ? "connected" : "down"} {state.records.length} records
    </p>
  );
}

const stateMessage = (records = [workspace(ME, "w1", "a")]): string =>
  JSON.stringify({ type: "state", protocol: 1, records, settings: settings() } satisfies UiMessage);

beforeEach(() => {
  FakeSocket.install();
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function SamplesProbe() {
  const { telemetry } = useFleet();
  const { samples, latest } = useSyncExternalStore(telemetry.subscribe, telemetry.getSnapshot);
  const trace = samples[ME];
  const last = latest[ME];
  return (
    <>
      <p>{trace ? `${trace.points.length} points, ${trace.heard === undefined ? "not heard" : "heard"}` : "no samples"}</p>
      <p>{last ? `latest v${last.version} load ${last.body.load_per_core}` : "no latest"}</p>
    </>
  );
}

function LinkProbe() {
  const { link } = useFleet();
  return (
    <>
      <p>{link.lostAt === undefined ? `live, ${link.tries} tries${link.back ? `, back after ${link.back.after}` : ""}` : `lost at ${link.lostAt}, next at ${link.retryAt ?? "none"}, ${link.tries} tries`}</p>
      <button type="button" onClick={link.retry}>
        retry
      </button>
    </>
  );
}

describe("useFleet", () => {
  it("keeps each machine's samples as they arrive, and a newer one than the first means it was heard", () => {
    render(<SamplesProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([sample(ME, 3)])));
    expect(screen.getByText("1 points, not heard")).toBeDefined();
    act(() => socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 4) } satisfies UiMessage)));
    expect(screen.getByText("2 points, heard")).toBeDefined();
  });

  it("opens /api/events and shows the state it is sent", () => {
    render(<Probe />);
    const socket = FakeSocket.last();
    expect(socket.url).toMatch(/\/api\/events$/);

    act(() => socket.open());
    act(() => socket.deliver(stateMessage()));

    expect(screen.getByText("connected 1 records")).toBeDefined();
  });

  it("says it is down after a close, opens again after a short wait, and takes the new state", () => {
    render(<Probe />);
    const first = FakeSocket.last();
    act(() => first.open());
    act(() => first.deliver(stateMessage()));

    act(() => first.end(1006));
    expect(screen.getByText(/^down/)).toBeDefined();
    act(() => vi.advanceTimersByTime(500));
    const second = FakeSocket.last();
    expect(second).not.toBe(first);

    act(() => second.open());
    act(() => second.deliver(stateMessage([])));
    expect(screen.getByText("connected 0 records")).toBeDefined();
  });

  it("checks for a newer bundle each time the socket opens again, never on the first open", () => {
    vi.mocked(reloadIfStale).mockClear();
    render(<Probe />);
    act(() => FakeSocket.last().open());
    expect(reloadIfStale).not.toHaveBeenCalled();

    act(() => FakeSocket.last().end(1006));
    act(() => vi.advanceTimersByTime(500));
    act(() => FakeSocket.last().open());
    expect(reloadIfStale).toHaveBeenCalledOnce();
  });

  it("backs off while sockets open and close before sending anything", () => {
    render(<Probe />);
    for (const wait of [500, 1000, 2000]) {
      const socket = FakeSocket.last();
      act(() => socket.open());
      act(() => socket.end(1011));
      const count = FakeSocket.all.length;
      act(() => vi.advanceTimersByTime(wait - 1));
      expect(FakeSocket.all).toHaveLength(count);
      act(() => vi.advanceTimersByTime(1));
      expect(FakeSocket.all).toHaveLength(count + 1);
    }
  });

  it("keeps when the link was lost across failed tries, when it tries next, and clears both once the daemon sends something", () => {
    render(<LinkProbe />);
    const first = FakeSocket.last();
    act(() => first.open());
    act(() => first.deliver(stateMessage()));
    expect(screen.getByText("live, 0 tries")).toBeDefined();

    const lost = Date.now();
    act(() => first.end(1006));
    expect(screen.getByText(`lost at ${lost}, next at ${lost + 500}, 1 tries`)).toBeDefined();

    act(() => vi.advanceTimersByTime(500));
    act(() => FakeSocket.last().open());
    act(() => FakeSocket.last().end(1011));
    expect(screen.getByText(`lost at ${lost}, next at ${Date.now() + 1000}, 2 tries`)).toBeDefined();

    act(() => vi.advanceTimersByTime(1000));
    act(() => FakeSocket.last().open());
    act(() => FakeSocket.last().deliver(stateMessage()));
    expect(screen.getByText("live, 0 tries, back after 1500")).toBeDefined();
  });

  it("tries again at once when asked, instead of waiting out the backoff", () => {
    render(<LinkProbe />);
    act(() => FakeSocket.last().end(1006));
    act(() => vi.advanceTimersByTime(500));
    act(() => FakeSocket.last().end(1006));
    const count = FakeSocket.all.length;

    act(() => screen.getByRole("button", { name: "retry" }).click());
    expect(FakeSocket.all).toHaveLength(count + 1);
    expect(screen.getByText(/next at none/)).toBeDefined();
    act(() => vi.advanceTimersByTime(1000));
    expect(FakeSocket.all).toHaveLength(count + 1);
    act(() => screen.getByRole("button", { name: "retry" }).click());
    expect(FakeSocket.all).toHaveLength(count + 1);
  });

  it("waits 500 ms again after a socket that sent something closes", () => {
    render(<Probe />);
    for (let i = 0; i < 3; i++) {
      act(() => FakeSocket.last().end(1006));
      act(() => vi.advanceTimersByTime(5_000));
    }
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage()));

    act(() => socket.end(1006));
    act(() => vi.advanceTimersByTime(500));

    expect(FakeSocket.last()).not.toBe(socket);
  });

  it("puts a sample into state when it changes update_ready, version or update_refused, and keeps a load-only sample out", () => {
    const seen: AnyRecord[][] = [];
    function RecordsProbe() {
      const { state } = useFleet();
      seen.push(state.records);
      return <p>{state.records.length} records</p>;
    }
    const withFacts = (version: number, facts: Partial<MachineSample>, extra: { load?: number } = {}): AnyRecord => {
      const base = sample(ME, version, extra);
      return { ...base, body: { ...(base.body as MachineSample), ...facts } } as AnyRecord;
    };
    const send = (record: AnyRecord) => JSON.stringify({ type: "record", protocol: 1, record } satisfies UiMessage);
    const held = () => seen.at(-1)!.find((r) => r.kind === "machine_sample");
    render(<RecordsProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([sample(ME, 1, { load: 0.2 })])));
    const afterState = seen.at(-1);

    act(() => {
      socket.deliver(send(sample(ME, 2, { load: 0.9 })));
      vi.advanceTimersByTime(10);
    });
    expect(seen.at(-1)).toBe(afterState);

    const ready = withFacts(3, { update_ready: "v0.9.1" });
    act(() => {
      socket.deliver(send(ready));
      vi.advanceTimersByTime(10);
    });
    expect(held()).toEqual(ready);

    const running = withFacts(4, { update_ready: "v0.9.1", version: "0.9.1" });
    act(() => {
      socket.deliver(send(running));
      vi.advanceTimersByTime(10);
    });
    expect(held()).toEqual(running);

    const refused = withFacts(5, { update_ready: "v0.9.1", version: "0.9.1", update_refused: "v0.9.2" });
    act(() => {
      socket.deliver(send(refused));
      vi.advanceTimersByTime(10);
    });
    expect(held()).toEqual(refused);

    const afterRefused = seen.at(-1);
    act(() => {
      socket.deliver(send(withFacts(6, { update_ready: "v0.9.1", version: "0.9.1", update_refused: "v0.9.2" }, { load: 0.7 })));
      vi.advanceTimersByTime(10);
    });
    expect(seen.at(-1)).toBe(afterRefused);
  });

  it("hands every sample held for the end of a burst to the telemetry store", () => {
    render(<SamplesProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([sample(ME, 1, { load: 0.1 })])));
    act(() => {
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 2, { load: 0.3 }) } satisfies UiMessage));
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 3, { load: 0.6 }) } satisfies UiMessage));
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 4, { load: 0.9 }) } satisfies UiMessage));
    });
    expect(screen.getByText("latest v2 load 0.3")).toBeDefined();
    act(() => vi.advanceTimersByTime(10));
    expect(screen.getByText("4 points, heard")).toBeDefined();
    expect(screen.getByText("latest v4 load 0.9")).toBeDefined();
  });

  it("drops a sample older than or the same as one already seen", () => {
    render(<SamplesProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([sample(ME, 1, { load: 0.1 })])));
    act(() => {
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 3, { load: 0.6 }) } satisfies UiMessage));
      vi.advanceTimersByTime(10);
    });
    expect(screen.getByText("2 points, heard")).toBeDefined();
    act(() => {
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 2, { load: 0.3 }) } satisfies UiMessage));
      vi.advanceTimersByTime(10);
    });
    act(() => {
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: sample(ME, 3, { load: 0.9 }) } satisfies UiMessage));
      vi.advanceTimersByTime(10);
    });
    expect(screen.getByText("2 points, heard")).toBeDefined();
    expect(screen.getByText("latest v3 load 0.6")).toBeDefined();
  });

  it("starts the newest-sample memory again from a new full state, so a lower version after a daemon restart gets through", () => {
    const records: AnyRecord[][] = [];
    function Both() {
      const { state, telemetry } = useFleet();
      const { latest } = useSyncExternalStore(telemetry.subscribe, telemetry.getSnapshot);
      records.push(state.records);
      const last = latest[ME];
      return <p>{last ? `latest v${last.version} load ${last.body.load_per_core}` : "no latest"}</p>;
    }
    const send = (record: AnyRecord) => JSON.stringify({ type: "record", protocol: 1, record } satisfies UiMessage);
    render(<Both />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([sample(ME, 1)])));
    act(() => {
      socket.deliver(send(sample(ME, 9, { load: 0.9 })));
      vi.advanceTimersByTime(10);
    });
    expect(screen.getByText("latest v9 load 0.9")).toBeDefined();
    act(() => socket.deliver(stateMessage([sample(ME, 3, { load: 0.1 })])));
    expect(screen.getByText("latest v3 load 0.1")).toBeDefined();
    const base = sample(ME, 4, { load: 0.5 });
    const ready = { ...base, body: { ...(base.body as MachineSample), update_ready: "v0.9.1" } } as AnyRecord;
    act(() => {
      socket.deliver(send(ready));
      vi.advanceTimersByTime(10);
    });
    expect(screen.getByText("latest v4 load 0.5")).toBeDefined();
    expect(records.at(-1)!.find((r) => r.kind === "machine_sample")).toEqual(ready);
  });

  it("drops records still waiting in a burst when a full state arrives inside the window", () => {
    const records: AnyRecord[][] = [];
    function StateProbe() {
      const { state } = useFleet();
      records.push(state.records);
      return <p>{state.records.length} records</p>;
    }
    render(<StateProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([workspace(ME, "w1", "a")])));
    const fresh = [workspace(ME, "w1", "a", { version: 2 })];
    act(() => {
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: workspace(ME, "w5", "five") } satisfies UiMessage));
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: workspace(ME, "w6", "six") } satisfies UiMessage));
      socket.deliver(stateMessage(fresh));
      vi.advanceTimersByTime(10);
    });
    expect(records.at(-1)).toEqual(fresh);
    const after = workspace(ME, "w7", "seven");
    act(() => {
      socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: after } satisfies UiMessage));
      vi.advanceTimersByTime(10);
    });
    expect(records.at(-1)).toEqual([...fresh, after]);
  });

  describe("relay records waiting in a burst when a full state arrives inside the window", () => {
    const relay = (session: string): HostSession => ({
      session,
      generation: 1,
      owner: ME,
      workspace: "m1",
      project: "p1",
      task: { kind: "manual" },
      state: "working",
      offset: 0,
      prompts: 1,
      steps: { launch: 1, capture: 0, kill: 0, wake: 0 },
      keyboard: { holder: "person" },
      power: "asleep",
    });
    const manual: ManualWorkspace = { workspace: "m1", owner: ME, name: "scratch", project: "p1", branch: "scratch", source: "tpl", power: "asleep" };
    const relayRecords = (sessions: HostSession[], workspaces: ManualWorkspace[]): string => JSON.stringify({ type: "host_records", protocol: 1, sessions, workspaces } satisfies UiMessage);
    const withheld = (records: AnyRecord[]): string => JSON.stringify({ type: "state", protocol: 1, records, settings: settings(), hosts_withheld: true } satisfies UiMessage);

    const heldAfter = (last: string) => {
      const seen: FleetState[] = [];
      function RelayProbe() {
        seen.push(useFleet().state);
        return null;
      }
      render(<RelayProbe />);
      const socket = FakeSocket.last();
      act(() => socket.open());
      act(() => socket.deliver(stateMessage([])));
      act(() => {
        socket.deliver(relayRecords([relay("s1")], []));
        vi.advanceTimersByTime(10);
      });
      act(() => {
        socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: workspace(ME, "w5", "five") } satisfies UiMessage));
        socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: workspace(ME, "w6", "six") } satisfies UiMessage));
        socket.deliver(relayRecords([relay("s1"), relay("s2")], [manual]));
        socket.deliver(last);
        vi.advanceTimersByTime(10);
      });
      return seen.at(-1)!;
    };

    it("are kept when the state withholds relay records, and the other waiting messages are dropped", () => {
      const fresh = [workspace(ME, "w1", "a")];
      const state = heldAfter(withheld(fresh));
      expect(state.hostSessions).toEqual([relay("s1"), relay("s2")]);
      expect(state.hostWorkspaces).toEqual([manual]);
      expect(state.hostsWithheld).toBe(true);
      expect(state.records).toEqual(fresh);
    });

    it("are dropped when the state withholds nothing, as the daemon sends them again after it", () => {
      const state = heldAfter(stateMessage([]));
      expect(state.hostSessions).toBeUndefined();
      expect(state.hostWorkspaces).toBeUndefined();
    });
  });

  it("keeps the link object stable across record updates and coalesces rapid record bursts", () => {
    const links: unknown[] = [];
    function BurstProbe() {
      const { state, link } = useFleet();
      links.push(link);
      return <p>count {state.records.length}</p>;
    }
    render(<BurstProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([workspace(ME, "w0", "zero", { version: 1 })])));
    const linkAfterState = links.at(-1);
    const rendersBeforeBurst = links.length;

    act(() => {
      for (let i = 1; i <= 20; i += 1) {
        socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: workspace(ME, `w${i}`, `ws-${i}`, { version: i + 1 }) } satisfies UiMessage));
      }
      vi.advanceTimersByTime(10);
    });

    expect(screen.getByText("count 21")).toBeDefined();
    expect(links.at(-1)).toBe(linkAfterState);
    expect(links.length - rendersBeforeBurst).toBeLessThanOrEqual(3);
  });

  it("flushes coalesced bursts within a 2ms window instead of waiting 4ms", () => {
    render(<Probe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage([workspace(ME, "w0", "zero", { version: 1 })])));

    act(() => {
      for (let i = 1; i <= 5; i += 1) {
        socket.deliver(JSON.stringify({ type: "record", protocol: 1, record: workspace(ME, `w${i}`, `ws-${i}`, { version: i + 1 }) } satisfies UiMessage));
      }
      vi.advanceTimersByTime(2);
    });

    expect(screen.getByText("connected 6 records")).toBeDefined();
  });
});

describe("a silent events socket", () => {
  const SILENT_MS = EVENTS_SILENT_SECONDS * 1000;

  function SilenceProbe() {
    const { state, connected, link } = useFleet();
    return (
      <p>
        {connected ? "connected" : "down"} {state.records.length} records, {link.lostAt === undefined ? "live" : `lost at ${link.lostAt}`}, {link.tries} tries
      </p>
    );
  }

  it("is dropped once it has sent nothing for the window, and retried after the first backoff wait", () => {
    render(<SilenceProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage()));

    act(() => vi.advanceTimersByTime(SILENT_MS - 1));
    expect(FakeSocket.all).toHaveLength(1);
    expect(FakeSocket.last()).toBe(socket);
    expect(screen.getByText("connected 1 records, live, 0 tries")).toBeDefined();

    act(() => vi.advanceTimersByTime(1));
    const lost = Date.now();
    expect(screen.getByText(`down 1 records, lost at ${lost}, 1 tries`)).toBeDefined();
    expect(socket.live).toBe(false);

    act(() => vi.advanceTimersByTime(499));
    expect(FakeSocket.all).toHaveLength(1);
    act(() => vi.advanceTimersByTime(1));
    expect(FakeSocket.all).toHaveLength(2);
    expect(screen.getByText(`down 1 records, lost at ${lost}, 1 tries`)).toBeDefined();
  });

  it("is dropped and retried even when its close never fires, and a late event from it changes nothing", () => {
    render(<SilenceProbe />);
    const socket = FakeSocket.last();
    socket.close = () => {};
    act(() => socket.open());
    act(() => socket.deliver(stateMessage()));

    act(() => vi.advanceTimersByTime(SILENT_MS));
    const lost = Date.now();
    expect(screen.getByText(`down 1 records, lost at ${lost}, 1 tries`)).toBeDefined();
    act(() => vi.advanceTimersByTime(500));
    expect(FakeSocket.all).toHaveLength(2);

    act(() => socket.end(1006));
    act(() => socket.deliver(stateMessage([])));
    act(() => socket.open());
    expect(screen.getByText(`down 1 records, lost at ${lost}, 1 tries`)).toBeDefined();
    act(() => vi.advanceTimersByTime(5_000));
    expect(FakeSocket.all).toHaveLength(2);
    expect(screen.getByText(`down 1 records, lost at ${lost}, 1 tries`)).toBeDefined();
  });

  it("starts the window again on every message", () => {
    render(<SilenceProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage()));

    for (let elapsed = 0; elapsed < 120_000; elapsed += 19_000) {
      act(() => vi.advanceTimersByTime(19_000));
      act(() => socket.deliver(stateMessage()));
    }

    expect(FakeSocket.all).toHaveLength(1);
    expect(screen.getByText("connected 1 records, live, 0 tries")).toBeDefined();
  });

  it("starts the window when the socket is created, so one that never opens is dropped and retried", () => {
    render(<SilenceProbe />);
    const socket = FakeSocket.last();

    act(() => vi.advanceTimersByTime(SILENT_MS - 1));
    expect(FakeSocket.all).toHaveLength(1);
    expect(screen.getByText("down 0 records, live, 0 tries")).toBeDefined();

    act(() => vi.advanceTimersByTime(1));
    const lost = Date.now();
    expect(screen.getByText(`down 0 records, lost at ${lost}, 1 tries`)).toBeDefined();
    expect(socket.live).toBe(false);
    act(() => vi.advanceTimersByTime(499));
    expect(FakeSocket.all).toHaveLength(1);
    act(() => vi.advanceTimersByTime(1));
    expect(FakeSocket.all).toHaveLength(2);
  });

  it("stops watching when the hook unmounts", () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    const renders: number[] = [];
    function CountingProbe() {
      renders.push(renders.length);
      return <SilenceProbe />;
    }
    const { unmount } = render(<CountingProbe />);
    const socket = FakeSocket.last();
    act(() => socket.open());
    act(() => socket.deliver(stateMessage()));
    const close = vi.fn();
    socket.close = close;
    unmount();
    const rendered = renders.length;
    const closes = close.mock.calls.length;

    act(() => vi.advanceTimersByTime(60_000));

    expect(FakeSocket.all).toHaveLength(1);
    expect(renders).toHaveLength(rendered);
    expect(close).toHaveBeenCalledTimes(closes);
    expect(errors).not.toHaveBeenCalled();
  });
});
