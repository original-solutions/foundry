import { useNavigate, useParams, useRouterState } from "@tanstack/react-router";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { useEffect, useMemo, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord, FactoryStatus, HostSession } from "./generated/wire";
import { fleet, locate, type MachineView } from "./fleet";
import { useSettledNow } from "./FleetView";
import { ABSENT_AFTER, focusHolders, holdTerminalFocus, refocusTerminal, releaseTerminalFocus, usePanes } from "./panes";
import { ATTACHED_MAX } from "./tabs";
import { factoryStatus, heldUp, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { renderApp } from "./test-utils";

const IDS = ["t1", "t2", "t3", "t4", "t5", "t6", "t7", "t8"];

function terminalRecord(id: string): AnyRecord {
  return { kind: "terminal", owner: "me", version: 2, deleted: true, body: { id, workspace: "w1", state: "exited", exit_code: null } };
}

function Probe() {
  const { terminalId } = useParams({ strict: false });
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const navigate = useNavigate();
  const [live, setLive] = useState(IDS);
  const [records, setRecords] = useState<AnyRecord[]>([]);
  const [started, setStarted] = useState(false);
  const [exited, setExited] = useState<string[]>([]);
  const [paths, setPaths] = useState<string[]>([]);
  if (paths[paths.length - 1] !== pathname) setPaths([...paths, pathname]);
  const machines = useMemo<MachineView[]>(
    () => [
      {
        id: "me",
        name: "me",
        listed: true,
        status: "online",
        sample: null,
        workspaces: [
          {
            id: "w1",
            name: "w1",
            branch: null,
            base: "main",
            project: "p",
            projectId: "p",
            sessions: started ? [{ id: "s9", model: "sonnet", name: "new", state: "idle", terminal: "t9" }] : [],
            shells: live.map((id) => ({ id, name: id, state: exited.includes(id) ? "exited" : "running", exitCode: null })),
          },
        ],
      },
    ],
    [live, started, exited],
  );
  const located = terminalId ? locate(machines, terminalId) : undefined;
  const now = useSettledNow(records);
  const panes = usePanes({ terminalId, machines, records, located, now });
  const go = (id: string) => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } });
  return (
    <div>
      {IDS.map((id) => (
        <span key={id}>
          <button onClick={() => go(id)}>go {id}</button>
          <button onClick={() => panes.openBeside(id)}>beside {id}</button>
          <button
            onClick={() => {
              setLive((ids) => ids.filter((t) => t !== id));
              setRecords((all) => [...all, terminalRecord(id)]);
            }}
          >
            delete {id}
          </button>
          <button onClick={() => panes.closePane(id)}>close {id}</button>
          <button onClick={() => setExited((ids) => [...ids, id])}>exit {id}</button>
        </span>
      ))}
      <button
        onClick={() => {
          setLive([]);
          setRecords((all) => [...all, ...IDS.map(terminalRecord)]);
        }}
      >
        delete all
      </button>
      <button
        onClick={() => {
          setLive((ids) => ids.filter((t) => t !== "t3" && t !== "t4"));
          setRecords((all) => [...all, terminalRecord("t3"), terminalRecord("t4")]);
        }}
      >
        delete t3 t4
      </button>
      <button onClick={() => panes.land("s9")}>land</button>
      <button onClick={() => setStarted(true)}>appear</button>
      <button onClick={() => panes.closeSplit()}>unsplit</button>
      <output aria-label="panes">{JSON.stringify({ attached: panes.attached, split: panes.split ?? null, pair: panes.pair ?? null, changed: [...panes.changed], pathname })}</output>
      <output aria-label="paths">{JSON.stringify(paths)}</output>
    </div>
  );
}

const read = () => JSON.parse(screen.getByLabelText("panes").textContent!) as { attached: string[]; split: { left: string; right: string } | null; pair: { left: string; right: string } | null; changed: string[]; pathname: string };
const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

describe("usePanes", () => {
  it("keeps at most ATTACHED_MAX terminals attached, and attaches one you go back to again", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    for (const id of ["t2", "t3", "t4", "t5", "t6", "t7"]) {
      click(`go ${id}`);
      await waitFor(() => expect(read().attached[0]).toBe(id));
    }
    expect(ATTACHED_MAX).toBe(6);
    expect(read().attached).toEqual(["t7", "t6", "t5", "t4", "t3", "t2"]);
    click("go t1");
    await waitFor(() => expect(read().attached[0]).toBe("t1"));
    expect(read().attached).toEqual(["t1", "t7", "t6", "t5", "t4", "t3"]);
  });

  it("keeps a split when its focused side moves to another terminal", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    expect(read().split).toEqual({ left: "t1", right: "t2" });
    expect(read().pair).toEqual({ left: "t1", right: "t2" });
    click("go t3");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t3"));
    expect(read().split).toEqual({ left: "t1", right: "t3" });
    expect(read().pair).toEqual({ left: "t1", right: "t3" });
  });

  it("never detaches the other side of a split, however many terminals pass through the focused side", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    for (const id of ["t3", "t4", "t5", "t6", "t7", "t8"]) {
      click(`go ${id}`);
      await waitFor(() => expect(read().attached[0]).toBe(id));
      expect(read().attached).toContain("t1");
    }
    expect(read().attached).toHaveLength(ATTACHED_MAX);
    expect(read().split).toEqual({ left: "t1", right: "t8" });
  });

  it("moves from a terminal that is gone to its neighbour tab, and to / with none left", async () => {
    await renderApp(<Probe />, "/terminals/t3");
    await waitFor(() => expect(read().attached).toEqual(["t3"]));
    click("delete t3");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t4"));
    click("go t8");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t8"));
    click("delete t8");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t7"));
    for (const id of ["t7", "t4", "t5", "t6", "t1", "t2"]) {
      click(`go ${id}`);
      await waitFor(() => expect(read().pathname).toBe(`/terminals/${id}`));
      click(`delete ${id}`);
      await waitFor(() => expect(read().pathname).not.toBe(`/terminals/${id}`));
    }
    await waitFor(() => expect(read().pathname).toBe("/"));
  });

  it("clears a split when either side is gone", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    expect(read().split).not.toBeNull();
    click("delete t1");
    await waitFor(() => expect(read().split).toBeNull());
    expect(read().pathname).toBe("/terminals/t2");

    click("beside t3");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t3"));
    expect(read().split).toEqual({ left: "t2", right: "t3" });
    click("delete t3");
    await waitFor(() => expect(read().split).toBeNull());
    await waitFor(() => expect(read().pathname).toBe("/terminals/t4"));
    expect(read().pair).toBeNull();
  });

  it("lands in a started session once, when its terminal appears in machines", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    click("land");
    expect(read().pathname).toBe("/terminals/t1");
    click("appear");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t9"));
    click("go t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    expect(JSON.parse(screen.getByLabelText("paths").textContent!)).toEqual(["/terminals/t1", "/terminals/t9", "/terminals/t2"]);
  });

  it("closing the focused side of a split moves to the other side, and closing the other side stays", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    expect(read().split).toEqual({ left: "t1", right: "t2" });
    click("close t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t1"));
    expect(read().split).toBeNull();

    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    expect(read().split).not.toBeNull();
    click("close t1");
    await waitFor(() => expect(read().split).toBeNull());
    expect(read().pathname).toBe("/terminals/t2");
  });

  it("unsplit clears the split", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().split).not.toBeNull());
    click("unsplit");
    await waitFor(() => expect(read().split).toBeNull());
  });

  it("leaves to / when every terminal goes at once, never visiting another gone terminal", async () => {
    await renderApp(<Probe />, "/terminals/t3");
    await waitFor(() => expect(read().attached).toEqual(["t3"]));
    click("delete all");
    await waitFor(() => expect(read().pathname).toBe("/"));
    const paths = JSON.parse(screen.getByLabelText("paths").textContent!) as string[];
    expect(paths.slice(paths.indexOf("/terminals/t3") + 1)).toEqual(["/"]);
  });

  it("leaves to the first surviving neighbour when several terminals go at once", async () => {
    await renderApp(<Probe />, "/terminals/t3");
    await waitFor(() => expect(read().attached).toEqual(["t3"]));
    click("delete t3 t4");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t5"));
    expect(JSON.parse(screen.getByLabelText("paths").textContent!)).toEqual(["/terminals/t3", "/terminals/t5"]);
  });

  it("marks a terminal whose label changed since it was open, and not the open one", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t1"));
    click("go t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    expect(read().changed).toEqual([]);
    click("exit t1");
    await waitFor(() => expect(read().changed).toEqual(["t1"]));
    click("exit t2");
    await waitFor(() => expect(read().changed).toEqual(["t1"]));
  });

  it("drops a gone terminal from the attached panes when it is not the open one", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    click("go t2");
    await waitFor(() => expect(read().attached).toEqual(["t2", "t1"]));
    click("delete t1");
    await waitFor(() => expect(read().attached).toEqual(["t2"]));
    expect(read().pathname).toBe("/terminals/t2");
  });

  it("does not open the open terminal beside itself", async () => {
    await renderApp(<Probe />, "/terminals/t1");
    await waitFor(() => expect(read().attached).toEqual(["t1"]));
    click("beside t1");
    expect(read().split).toBeNull();
    expect(read().pair).toBeNull();
    expect(read().pathname).toBe("/terminals/t1");
  });
});

describe("usePanes and a settled session", () => {
  const DAY = 24 * 60 * 60 * 1000;
  const talk = (id: string, terminal: string, state: "idle" | "failed" | "finished", since: number, extra: { version?: number; deleted?: boolean; conversation?: string; run?: string } = {}): AnyRecord => ({
    kind: "session",
    owner: "me",
    version: extra.version ?? 1,
    deleted: extra.deleted ?? false,
    body: { id, workspace: "w1", terminal, model: "opus", state, name: null, since, conversation: extra.conversation ?? `c-${id}`, ...(extra.run ? { run: extra.run } : {}) },
  });

  function SettledProbe({ initial, at, factory }: { initial: AnyRecord[]; at?: number; factory?: Record<string, FactoryStatus> }) {
    const { terminalId } = useParams({ strict: false });
    const pathname = useRouterState({ select: (s) => s.location.pathname });
    const navigate = useNavigate();
    const [records, setRecords] = useState(initial);
    const [paths, setPaths] = useState<string[]>([]);
    if (paths[paths.length - 1] !== pathname) setPaths([...paths, pathname]);
    const machines = useMemo<MachineView[]>(
      () => [
        {
          id: "me",
          name: "me",
          listed: true,
          status: "online",
          sample: null,
          workspaces: [{ id: "w1", name: "w1", branch: null, base: "main", project: "p", projectId: "p", sessions: [], shells: ["t1", "t2", "t3"].map((id) => ({ id, name: id, state: "running", exitCode: null })) }],
        },
      ],
      [],
    );
    const located = terminalId ? locate(machines, terminalId) : undefined;
    const clock = useSettledNow(records);
    const panes = usePanes({ terminalId, machines, records, located, now: at ?? clock, factory });
    const keyOf = (r: AnyRecord) => (r.kind === "machine_sample" ? r.owner : `${r.kind}:${r.body.id}`);
    const put = (next: AnyRecord) => setRecords((all) => [...all.filter((r) => keyOf(r) !== keyOf(next)), next]);
    return (
      <div>
        {["t1", "t2", "t3"].map((id) => (
          <span key={id}>
            <button onClick={() => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } })}>go {id}</button>
            <button onClick={() => panes.openBeside(id)}>beside {id}</button>
            <button onClick={() => put(terminalRecord(id))}>close {id}</button>
          </span>
        ))}
        {["s1", "s2"].map((id) => (
          <span key={id}>
            <button onClick={() => put(talk(id, id === "s1" ? "t1" : "t2", "failed", Date.now(), { version: 3 }))}>end {id}</button>
            <button onClick={() => put(talk(id, id === "s1" ? "t1" : "t2", "failed", Date.now(), { version: 4, deleted: true }))}>forget {id}</button>
          </span>
        ))}
        <button
          onClick={() => {
            void navigate({ to: "/terminals/$terminalId", params: { terminalId: "t3" } });
            put(talk("s1", "t1", "failed", Date.now(), { version: 4, deleted: true }));
          }}
        >
          resume s1 into t3
        </button>
        <output aria-label="panes">{JSON.stringify({ attached: panes.attached, split: panes.split ?? null, pair: panes.pair ?? null, changed: [...panes.changed], pathname })}</output>
        <output aria-label="paths">{JSON.stringify(paths)}</output>
      </div>
    );
  }

  const paths = () => JSON.parse(screen.getByLabelText("paths").textContent!) as string[];
  const settle = () => new Promise((resolve) => setTimeout(resolve, 50));

  it("keeps the URL and both panes of a split through End's real order for a session idle more than 7 days", async () => {
    const idle = Date.now() - 8 * DAY;
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "idle", idle), talk("s2", "t2", "idle", idle)]} />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    click("close t2");
    click("close t1");
    await settle();
    expect(read().pathname).toBe("/terminals/t2");
    expect(read().split).toEqual({ left: "t1", right: "t2" });
    expect(read().attached).toEqual(["t2", "t1"]);
    click("end s2");
    click("end s1");
    await settle();
    expect(read().pathname).toBe("/terminals/t2");
    expect(read().split).toEqual({ left: "t1", right: "t2" });
    expect(read().attached).toEqual(["t2", "t1"]);
    expect(paths()).toEqual(["/terminals/t1", "/terminals/t2"]);
  });

  it("stays on a reload of a settled session's terminal", async () => {
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "failed", Date.now() - DAY), terminalRecord("t1")]} />, "/terminals/t1");
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    expect(read().attached).toEqual(["t1"]);
  });

  it("leaves a session that ended 7 days ago or more as it leaves a closed terminal", async () => {
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "failed", Date.now() - 7 * DAY), terminalRecord("t1")]} />, "/terminals/t1");
    await waitFor(() => expect(read().pathname).not.toBe("/terminals/t1"));
  });

  it("leaves a settled session's terminal when its 7 days run out while it is open", async () => {
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "failed", Date.now() - 7 * DAY + 300), terminalRecord("t1")]} />, "/terminals/t1");
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    await waitFor(() => expect(read().pathname).not.toBe("/terminals/t1"));
  });

  it("reads the clock it is handed to decide whether a settled session's 7 days have run out", async () => {
    const since = Date.now() - 8 * DAY;
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "failed", since), terminalRecord("t1")]} at={since + DAY} />, "/terminals/t1");
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    expect(read().attached).toEqual(["t1"]);
  });

  it("leaves a settled session's terminal once its record is deleted", async () => {
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "failed", Date.now() - DAY), terminalRecord("t1")]} />, "/terminals/t1");
    await settle();
    click("forget s1");
    await waitFor(() => expect(read().pathname).not.toBe("/terminals/t1"));
  });

  it("stays on the terminal a resume opened when the old session's record goes before the router has left its page", async () => {
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "failed", Date.now() - DAY), terminalRecord("t1")]} />, "/terminals/t1");
    await settle();
    click("resume s1 into t3");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t3"));
    await settle();
    expect(read().pathname).toBe("/terminals/t3");
    expect(paths()).toEqual(["/terminals/t1", "/terminals/t3"]);
  });

  it("attaches the terminal a resume opened when the old session's record goes in the same step", async () => {
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "failed", Date.now() - DAY), terminalRecord("t1")]} />, "/terminals/t1");
    await settle();
    click("resume s1 into t3");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t3"));
    await settle();
    expect(read().attached).toEqual(["t3"]);
  });

  describe("a factory build session", () => {
    const RUN = "o__r__12__1";
    const built = () => [workspace("me", "w1", "fac/12-1", { project: "p1" }), talk("s1", "t1", "failed", Date.now() - DAY, { run: RUN }), terminalRecord("t1")];

    it("stays on the terminal of a build session whose run is stuck", async () => {
      await renderApp(<SettledProbe initial={built()} factory={factoryStatus("p1", {}, { [RUN]: { kind: "stuck" } })} />, "/terminals/t1");
      await settle();
      expect(read().pathname).toBe("/terminals/t1");
      expect(read().attached).toEqual(["t1"]);
    });

    it.each([
      ["a building run", factoryStatus("p1", { [RUN]: ["w1"] })],
      ["a needs-info run", factoryStatus("p1", {}, { [RUN]: { kind: "needs_info" } })],
      ["a run its project's status no longer names", factoryStatus("p1", {})],
      ["a run another project's status holds stuck", { ...factoryStatus("p1", {}), ...factoryStatus("p2", {}, { [RUN]: { kind: "stuck" } }) }],
    ])("leaves the terminal of a build session of %s as it leaves a closed terminal", async (_, factory) => {
      const stuckElsewhere = "p2" in factory;
      await renderApp(<SettledProbe initial={built()} factory={factory} />, "/terminals/t1");
      if (stuckElsewhere) {
        await settle();
        expect(read().pathname).toBe("/terminals/t1");
        return;
      }
      await waitFor(() => expect(read().pathname).not.toBe("/terminals/t1"));
    });

    it("keeps the terminal while its project's factory status is unknown, as after a full state", async () => {
      await renderApp(<SettledProbe initial={built()} factory={factoryStatus("p2", {})} />, "/terminals/t1");
      await settle();
      expect(read().pathname).toBe("/terminals/t1");
    });

    it("keeps the terminal when no factory status has arrived at all", async () => {
      await renderApp(<SettledProbe initial={built()} />, "/terminals/t1");
      await settle();
      expect(read().pathname).toBe("/terminals/t1");
    });

    it("leaves the build session's page, and clears its split, once its run is no longer stuck", async () => {
      const initial = [...built(), talk("s2", "t2", "idle", Date.now())];
      function Unstuck() {
        const [factory, setFactory] = useState(factoryStatus("p1", {}, { [RUN]: { kind: "stuck" } }));
        return (
          <div>
            <button onClick={() => setFactory(factoryStatus("p1", {}))}>ready</button>
            <SettledProbe initial={initial} factory={factory} />
          </div>
        );
      }
      await renderApp(<Unstuck />, "/terminals/t2");
      click("beside t1");
      await waitFor(() => expect(read().pathname).toBe("/terminals/t1"));
      await settle();
      expect(read().split).toEqual({ left: "t2", right: "t1" });
      click("ready");
      await waitFor(() => expect(read().pathname).not.toBe("/terminals/t1"));
      expect(read().split).toBeNull();
    });
  });

  it("leaves a closed terminal whose session has no conversation, and clears its split", async () => {
    await renderApp(<SettledProbe initial={[talk("s1", "t1", "idle", Date.now(), { conversation: "" }), talk("s2", "t2", "idle", Date.now())]} />, "/terminals/t2");
    click("beside t1");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t1"));
    click("close t1");
    await waitFor(() => expect(read().pathname).not.toBe("/terminals/t1"));
    expect(read().split).toBeNull();
  });
});

describe("usePanes and the last screen of a session that ends while it is open", () => {
  interface Sent {
    records: AnyRecord[];
    archiving?: string[];
    factory?: Record<string, FactoryStatus>;
    current?: boolean;
  }
  let send: (next: Sent) => void;
  let watched: ReturnType<typeof usePanes>["watched"];

  function WatchedProbe({ initial }: { initial: Sent }) {
    const { terminalId } = useParams({ strict: false });
    const pathname = useRouterState({ select: (s) => s.location.pathname });
    const navigate = useNavigate();
    const [{ records, archiving, factory, current }, setSent] = useState(initial);
    useEffect(() => {
      send = (next) => act(() => setSent(next));
    }, []);
    const now = useSettledNow(records);
    const machines = useMemo(() => fleet(records, settings(), {}, [ME], ME, { now }), [records, now]);
    const located = terminalId ? locate(machines, terminalId, undefined, undefined, records) : undefined;
    const panes = usePanes({ terminalId, machines, records, located, now, factory, archiving, current });
    useEffect(() => {
      watched = panes.watched;
    });
    return (
      <div>
        {IDS.map((id) => (
          <span key={id}>
            <button onClick={() => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } })}>go {id}</button>
            <button onClick={() => panes.openBeside(id)}>beside {id}</button>
          </span>
        ))}
        <output aria-label="panes">{JSON.stringify({ attached: panes.attached, split: panes.split ?? null, pair: panes.pair ?? null, changed: [...panes.changed], pathname })}</output>
      </div>
    );
  }

  const GATE = "fac/9-1-g1";
  const space = (name = "fix login", extra: Parameters<typeof workspace>[3] = {}) => workspace(ME, "w1", name, extra);
  const talk = (id: string, at: string, state: "idle" | "finished", conversation?: string, run?: string): AnyRecord => {
    const record = session(ME, id, "w1", at, state, { since: Date.now() - 1000, version: state === "idle" ? 1 : 2 });
    return { ...record, body: { ...record.body, ...(conversation && { conversation }), ...(run && { run }) } } as AnyRecord;
  };
  const shut = (id: string) => terminal(ME, id, "w1", "exited", { deleted: true, version: 2 });
  const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 50)));
  const here = (...rest: AnyRecord[]) => [sample(ME, 1), ...rest];

  it("keeps the page of a session with a conversation, as settled", async () => {
    await renderApp(<WatchedProbe initial={{ records: here(space(), terminal(ME, "t1", "w1"), talk("s1", "t1", "idle", "c1")) }} />, "/terminals/t1");
    expect(watched.t1).toMatchObject({ name: "opus", workspace: "fix login" });
    expect(watched.t1.ended).toBeUndefined();
    send({ records: here(space(), shut("t1"), talk("s1", "t1", "finished", "c1")) });
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    expect(watched.t1).toMatchObject({ name: "opus", workspace: "fix login", ended: "settled" });
  });

  it("keeps the page of a session with no conversation when its terminal and its workspace both go, past other tabs", async () => {
    await renderApp(<WatchedProbe initial={{ records: here(space(), terminal(ME, "t1", "w1"), terminal(ME, "t2", "w1"), talk("s1", "t1", "idle")) }} />, "/terminals/t1");
    send({ records: here(space("fix login", { deleted: true, version: 2 }), shut("t1"), shut("t2"), talk("s1", "t1", "finished")) });
    await settle();
    expect(read()).toMatchObject({ pathname: "/terminals/t1", attached: ["t1"] });
    expect(watched.t1).toMatchObject({ name: "opus", workspace: "fix login", ended: "gone" });
  });

  it("keeps the page of a session with no conversation whose records all went while the page was out of contact", async () => {
    await renderApp(<WatchedProbe initial={{ records: here(space(), terminal(ME, "t1", "w1"), talk("s1", "t1", "idle")), current: true }} />, "/terminals/t1");
    vi.useFakeTimers();
    try {
      send({ records: here(), current: true });
      expect(watched.t1.ended).toBeUndefined();
      await act(() => vi.advanceTimersByTimeAsync(ABSENT_AFTER * 2));
      expect(read().pathname).toBe("/terminals/t1");
      expect(watched.t1).toMatchObject({ name: "opus", workspace: "fix login", ended: "gone" });
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps either side of a split", async () => {
    await renderApp(<WatchedProbe initial={{ records: here(space(), terminal(ME, "t1", "w1"), terminal(ME, "t2", "w1"), talk("s1", "t1", "idle"), talk("s2", "t2", "idle", "c2")) }} />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    send({ records: here(space(), shut("t1"), terminal(ME, "t2", "w1"), talk("s1", "t1", "finished"), talk("s2", "t2", "idle", "c2")) });
    await settle();
    expect(read()).toMatchObject({ pathname: "/terminals/t2", pair: { left: "t1", right: "t2" } });
    expect(watched.t1.ended).toBe("gone");
    send({ records: here(space(), shut("t1"), shut("t2"), talk("s1", "t1", "finished"), talk("s2", "t2", "finished", "c2")) });
    await settle();
    expect(read()).toMatchObject({ pathname: "/terminals/t2", pair: { left: "t1", right: "t2" } });
    expect(watched).toMatchObject({ t1: { ended: "gone" }, t2: { ended: "settled" } });
  });

  it("leaves a person's own shell as before, in a plain workspace and as a plain workspace's setup", async () => {
    await renderApp(<WatchedProbe initial={{ records: here(space("fix login", { setup: "t1" }), terminal(ME, "t1", "w1"), terminal(ME, "t2", "w1")) }} />, "/terminals/t1");
    send({ records: here(space("fix login", { setup: "t1" }), shut("t1"), terminal(ME, "t2", "w1")) });
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    send({ records: here(space("fix login", { deleted: true, version: 2 }), shut("t1"), shut("t2")) });
    await waitFor(() => expect(read().pathname).toBe("/"));
  });

  it("keeps a factory workspace's setup terminal, and no other shell in it", async () => {
    const open = [terminal(ME, "t1", "w1"), terminal(ME, "t2", "w1")];
    await renderApp(<WatchedProbe initial={{ records: here(space(GATE, { setup: "t1" }), ...open) }} />, "/terminals/t1");
    send({ records: here(space(GATE, { setup: "t1" }), shut("t1"), terminal(ME, "t2", "w1")) });
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    expect(watched.t1.ended).toBe("gone");
    click("go t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    send({ records: here(space(GATE, { deleted: true, version: 2 }), shut("t1"), shut("t2")) });
    await waitFor(() => expect(read().pathname).toBe("/"));
  });

  it("leaves a session with no conversation whose workspace is archived from this page, and keeps one with a conversation", async () => {
    const gone = space("fix login", { deleted: true, version: 2 });
    const live = (conversation?: string) => here(space(), terminal(ME, "t1", "w1"), talk("s1", "t1", "idle", conversation));
    const { unmount } = await renderApp(<WatchedProbe initial={{ records: live(), archiving: ["w1"] }} />, "/terminals/t1");
    send({ records: here(gone, shut("t1"), talk("s1", "t1", "finished")), archiving: ["w1"] });
    await waitFor(() => expect(read().pathname).toBe("/"));
    unmount();
    await renderApp(<WatchedProbe initial={{ records: live("c1"), archiving: ["w1"] }} />, "/terminals/t1");
    send({ records: here(gone, shut("t1"), talk("s1", "t1", "finished", "c1")), archiving: ["w1"] });
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    expect(watched.t1.ended).toBe("settled");
  });

  it("does not keep the screen of a stuck run's build session, which keeps its own page", async () => {
    const run = "o__r__9__1";
    const held = heldUp({ run, kind: "stuck", reason: "gate red", sessions: ["s1"] });
    const factory = { p1: { ...factoryStatus("p1", {}).p1, held_up: [held] } };
    await renderApp(<WatchedProbe initial={{ records: here(space(), terminal(ME, "t1", "w1"), talk("s1", "t1", "idle", "c1", run)) }} />, "/terminals/t1");
    send({ records: here(space(), shut("t1"), talk("s1", "t1", "finished", "c1", run)), factory });
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    expect(watched.t1).toBeUndefined();
  });

  it("frees the last screen when its page is left, and opening it again keeps nothing", async () => {
    const records = (over: boolean) => here(space(), over ? shut("t1") : terminal(ME, "t1", "w1"), terminal(ME, "t2", "w1"), talk("s1", "t1", over ? "finished" : "idle", "c1"));
    await renderApp(<WatchedProbe initial={{ records: records(false) }} />, "/terminals/t1");
    send({ records: records(true) });
    await settle();
    expect(read().attached).toEqual(["t1"]);
    click("go t2");
    await waitFor(() => expect(read().attached).toEqual(["t2"]));
    click("go t1");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t1"));
    await settle();
    expect(read().pathname).toBe("/terminals/t1");
    expect(watched.t1).toBeUndefined();
  });

  it("leaves a settled session's last screen once the session is forgotten", async () => {
    await renderApp(<WatchedProbe initial={{ records: here(space(), terminal(ME, "t1", "w1"), talk("s1", "t1", "idle", "c1")) }} />, "/terminals/t1");
    send({ records: here(space(), shut("t1"), talk("s1", "t1", "finished", "c1")) });
    await settle();
    send({ records: here(space(), shut("t1"), { ...talk("s1", "t1", "finished", "c1"), version: 3, deleted: true }) });
    await waitFor(() => expect(read().pathname).toBe("/"));
  });
});

describe("usePanes and a terminal the state has no record of", () => {
  interface Sent {
    records: AnyRecord[];
    current?: boolean;
    hostSessions?: HostSession[];
  }
  let send: (next: Sent) => void;

  function AbsentProbe({ initial }: { initial: Sent }) {
    const { terminalId } = useParams({ strict: false });
    const pathname = useRouterState({ select: (s) => s.location.pathname });
    const navigate = useNavigate();
    const [{ records, current, hostSessions }, setSent] = useState(initial);
    useEffect(() => {
      send = (next) => act(() => setSent(next));
    }, []);
    const [paths, setPaths] = useState<string[]>([]);
    if (paths[paths.length - 1] !== pathname) setPaths([...paths, pathname]);
    const now = useSettledNow(records);
    const machines = useMemo(() => fleet(records, settings(), {}, [ME], ME, { now }), [records, now]);
    const located = terminalId ? locate(machines, terminalId, hostSessions, undefined, records) : undefined;
    const panes = usePanes({ terminalId, machines, records, located, now, current, hostSessions });
    return (
      <div>
        {IDS.map((id) => (
          <span key={id}>
            <button onClick={() => void navigate({ to: "/terminals/$terminalId", params: { terminalId: id } })}>go {id}</button>
            <button onClick={() => panes.openBeside(id)}>beside {id}</button>
          </span>
        ))}
        <output aria-label="panes">{JSON.stringify({ attached: panes.attached, split: panes.split ?? null, pair: panes.pair ?? null, changed: [...panes.changed], pathname })}</output>
        <output aria-label="paths">{JSON.stringify(paths)}</output>
      </div>
    );
  }

  const paths = () => JSON.parse(screen.getByLabelText("paths").textContent!) as string[];
  const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
  const w1 = [sample(ME, 1), workspace(ME, "w1", "fix login")];
  const holding = (...ids: string[]) => [...w1, ...ids.map((id) => terminal(ME, id, "w1"))];
  const relay = (id: string): HostSession => ({
    session: id,
    generation: 1,
    owner: ME,
    workspace: "w9",
    project: "p1",
    task: { kind: "manual" },
    state: "idle",
    offset: 0,
    prompts: 0,
    steps: { launch: 0, capture: 0, kill: 0, wake: 0 },
    keyboard: { holder: "person" },
    power: "running",
  });

  beforeEach(() => void vi.useFakeTimers({ shouldAdvanceTime: true }));
  afterEach(() => void vi.useRealTimers());

  it("leaves a terminal the state stopped holding, for the tab beside it", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t1", "t2"), current: true }} />, "/terminals/t1");
    send({ records: holding("t2"), current: true });
    await wait(ABSENT_AFTER);
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    expect(read().attached).toEqual(["t2"]);
  });

  it("leaves for the board, past no other terminal, when its workspace's tabs all went with it", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t1", "t2", "t3"), current: true }} />, "/terminals/t2");
    send({ records: [sample(ME, 1)], current: true });
    await wait(ABSENT_AFTER);
    await waitFor(() => expect(read().pathname).toBe("/"));
    expect(paths()).toEqual(["/terminals/t2", "/"]);
    expect(read().attached).toEqual([]);
  });

  it("leaves on a load of the URL of a terminal the state does not hold", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t2"), current: true }} />, "/terminals/t1");
    await wait(ABSENT_AFTER);
    await waitFor(() => expect(read().pathname).toBe("/"));
  });

  it("closes a split and detaches its other side once the state stops holding it", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t1", "t2"), current: true }} />, "/terminals/t1");
    click("beside t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    send({ records: holding("t2"), current: true });
    await wait(ABSENT_AFTER);
    await waitFor(() => expect(read().split).toBeNull());
    expect(read().attached).toEqual(["t2"]);
    expect(read().pathname).toBe("/terminals/t2");
  });

  it("leaves a settled session's terminal the state stopped holding with it", async () => {
    const settled = session(ME, "s1", "w1", "t1", "finished", { since: Date.now() - 1000 });
    if (settled.kind !== "session") throw new Error("not a session");
    const talked: AnyRecord = { ...settled, body: { ...settled.body, conversation: "c1" } };
    const archived = [sample(ME, 1), workspace(ME, "w1", "fix login", { deleted: true }), terminal(ME, "t1", "w1", "exited", { deleted: true }), talked];
    await renderApp(<AbsentProbe initial={{ records: archived, current: true }} />, "/terminals/t1");
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t1");
    send({ records: [sample(ME, 1)], current: true });
    await wait(ABSENT_AFTER);
    await waitFor(() => expect(read().pathname).toBe("/"));
  });

  it("never leaves for a tab the state has no record of either", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t1", "t2", "t3"), current: true }} />, "/terminals/t2");
    const rest = [...w1, terminal(ME, "t2", "w1", "exited", { deleted: true, version: 2 })];
    send({ records: rest, current: true });
    await waitFor(() => expect(read().pathname).toBe("/"));
    expect(paths()).toEqual(["/terminals/t2", "/"]);
  });

  it("detaches a terminal in the background once the state stops holding it", async () => {
    const other = [workspace(ME, "w2", "add search"), terminal(ME, "t2", "w2")];
    await renderApp(<AbsentProbe initial={{ records: [...holding("t1"), ...other], current: true }} />, "/terminals/t1");
    click("go t2");
    await waitFor(() => expect(read().attached).toEqual(["t2", "t1"]));
    send({ records: [...w1, ...other], current: true });
    await wait(ABSENT_AFTER);
    await waitFor(() => expect(read().attached).toEqual(["t2"]));
    expect(read().pathname).toBe("/terminals/t2");
  });

  it("stays on the terminal of a live or ended session whose terminal record is missing", async () => {
    const plain = session(ME, "s1", "w1", "t1", "idle");
    await renderApp(<AbsentProbe initial={{ records: [...w1, plain], current: true }} />, "/terminals/t1");
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t1");
    const settled = session(ME, "s1", "w1", "t1", "finished", { since: Date.now(), version: 2 });
    if (settled.kind !== "session") throw new Error("not a session");
    send({ records: [...w1, { ...settled, body: { ...settled.body, conversation: "c1" } }], current: true });
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t1");
  });

  it("starts the wait again when the state stops being current part way through it", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t2"), current: true }} />, "/terminals/t1");
    await wait(ABSENT_AFTER / 2);
    send({ records: holding("t2"), current: false });
    await wait(ABSENT_AFTER);
    send({ records: holding("t2"), current: true });
    await wait(ABSENT_AFTER / 2);
    expect(read().pathname).toBe("/terminals/t1");
    await wait(ABSENT_AFTER / 2);
    await waitFor(() => expect(read().pathname).toBe("/"));
  });

  it("waits for the record of a terminal just created", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t1"), current: true }} />, "/terminals/t1");
    click("go t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    await wait(ABSENT_AFTER / 2);
    expect(read().pathname).toBe("/terminals/t2");
    send({ records: holding("t1", "t2"), current: true });
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t2");
    expect(read().attached).toEqual(["t2", "t1"]);
  });

  it("gives a terminal just created its whole wait while another one's is under way", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t3"), current: true }} />, "/terminals/t1");
    await wait(ABSENT_AFTER - 1000);
    click("go t2");
    await waitFor(() => expect(read().pathname).toBe("/terminals/t2"));
    await wait(ABSENT_AFTER - 1000);
    expect(read().pathname).toBe("/terminals/t2");
    await wait(1000);
    await waitFor(() => expect(read().pathname).not.toBe("/terminals/t2"));
  });

  it("leaves nothing on a state that is not current", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t2"), current: false }} />, "/terminals/t1");
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t1");
    expect(read().attached).toEqual(["t1"]);
  });

  it("stays on a relay session's terminal, also while a state sent again has yet to bring its record back", async () => {
    await renderApp(<AbsentProbe initial={{ records: holding("t2"), current: true, hostSessions: [relay("t1")] }} />, "/terminals/t1");
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t1");
    send({ records: holding("t2"), current: true });
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t1");
    expect(read().attached).toEqual(["t1"]);
  });

  it("stays on a director session's terminal, which has no terminal record", async () => {
    const plain = session(ME, "s1", "w8", "t1", "idle");
    if (plain.kind !== "session") throw new Error("not a session");
    const director: AnyRecord = { ...plain, body: { ...plain.body, director_thread: true } };
    await renderApp(<AbsentProbe initial={{ records: [...holding("t2"), director], current: true }} />, "/terminals/t1");
    await wait(ABSENT_AFTER * 2);
    expect(read().pathname).toBe("/terminals/t1");
  });
});

describe("refocusTerminal", () => {
  it("gives the keyboard back to the open terminal once focus has fallen to the page, and leaves focus that landed on a control", () => {
    vi.useFakeTimers();
    const focus = vi.fn();
    holdTerminalFocus(focus);
    const control = document.createElement("button");
    document.body.append(control);
    try {
      control.focus();
      refocusTerminal();
      vi.runAllTimers();
      expect(focus).not.toHaveBeenCalled();
      control.remove();
      refocusTerminal();
      vi.runAllTimers();
      expect(focus).toHaveBeenCalledTimes(1);
      releaseTerminalFocus(() => {});
      refocusTerminal();
      vi.runAllTimers();
      expect(focus).toHaveBeenCalledTimes(2);
      releaseTerminalFocus(focus);
      refocusTerminal();
      vi.runAllTimers();
      expect(focus).toHaveBeenCalledTimes(2);
    } finally {
      control.remove();
      vi.useRealTimers();
    }
  });
});

describe("focus holders", () => {
  it("falls back to the holder before when the latest lets go, in either order of release", () => {
    const held = focusHolders();
    const page = vi.fn();
    const dialog = vi.fn();
    held.hold(page);
    held.hold(dialog);
    expect(held.current()).toBe(dialog);
    held.release(dialog);
    expect(held.current()).toBe(page);
    held.hold(dialog);
    held.release(page);
    expect(held.current()).toBe(dialog);
    held.release(dialog);
    expect(held.current()).toBeUndefined();
    held.release(dialog);
    expect(held.current()).toBeUndefined();
  });

  it("gives the keyboard to the terminal that held it before, once a later terminal lets go", () => {
    vi.useFakeTimers();
    const page = vi.fn();
    const signIn = vi.fn();
    holdTerminalFocus(page);
    holdTerminalFocus(signIn);
    try {
      refocusTerminal();
      vi.runAllTimers();
      expect(signIn).toHaveBeenCalledTimes(1);
      expect(page).not.toHaveBeenCalled();
      releaseTerminalFocus(signIn);
      refocusTerminal();
      vi.runAllTimers();
      expect(page).toHaveBeenCalledTimes(1);
      releaseTerminalFocus(page);
      expect(() => {
        refocusTerminal();
        vi.runAllTimers();
      }).not.toThrow();
      expect(page).toHaveBeenCalledTimes(1);
      expect(signIn).toHaveBeenCalledTimes(1);
    } finally {
      releaseTerminalFocus(signIn);
      releaseTerminalFocus(page);
      vi.useRealTimers();
    }
  });
});
