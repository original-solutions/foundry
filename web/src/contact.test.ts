import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BACK_WITHIN, bridged, awaitedBy, useContact } from "./contact";
import { emptyState, type FleetState } from "./fleet";
import { factoryStatus, ME, OTHER, session, settings } from "./test-fixtures";
import type { Link } from "./useFleet";

const T0 = 1_800_000_000_000;

const shared = settings({
  machines: [ME, OTHER, "machine-3"].map((id) => ({ id, name: id, address: "", key: "" })),
  project_factory: { p1: { on: true } } as never,
});

const at = (over: Partial<FleetState> = {}): FleetState => ({
  ...emptyState,
  synced: true,
  settings: shared,
  online: [ME, OTHER],
  records: [session(ME, "s1", "w1", "t1", "working"), session(OTHER, "s2", "w2", "t2", "working")],
  factory: factoryStatus("p1", {}),
  ...over,
});

const masked = [session(ME, "s1", "w1", "t1", "idle"), session(OTHER, "s2", "w2", "t2", "unreachable")];
const thin = (over: Partial<FleetState> = {}) => at({ online: [ME], records: masked, factory: {}, ...over });
const stateOf = (fleet: FleetState, id: string) => fleet.records.flatMap((r) => (r.kind === "session" && r.body.id === id ? [r.body.state] : []))[0];

describe("bridged", () => {
  it("keeps the last word of a machine that was online and has not been heard from again, and of a factory that has not reported", () => {
    const shown = bridged(at(), thin());
    expect(stateOf(shown, "s2")).toBe("working");
    expect(shown.status?.[OTHER]).toBe("unknown");
    expect(shown.online).toEqual([ME, OTHER]);
    expect(Object.keys(shown.factory ?? {})).toEqual(["p1"]);
  });

  it("keeps what a machine it waits for last said of its logins, and takes the daemon's word for the others", () => {
    const says = (...logins: string[]) => ({ logins }) as never;
    const shown = bridged(at({ held: { [ME]: says("old"), [OTHER]: says("bot") } }), thin({ held: { [ME]: says("new") } }));
    expect(shown.held).toEqual({ [ME]: says("new"), [OTHER]: says("bot") });
  });

  it("takes the daemon's word for a machine that is back", () => {
    expect(stateOf(bridged(at(), thin()), "s1")).toBe("idle");
  });

  it("takes the daemon's word for a machine that was offline before, one taken off the fleet, and a project whose factory was turned off", () => {
    expect(awaitedBy(at({ online: [ME] }), thin())).toEqual({ machines: [], projects: ["p1"] });
    expect(awaitedBy(at(), thin({ settings: settings() }))).toEqual({ machines: [], projects: [] });
  });

  it("waits for a project whose only switch is its Vims one", () => {
    const vims = settings({ projects: [{ id: "p1", name: "demo", repo: "r" }], project_host: { p1: { on: true, paused: false, login: "bot", kind: "vims", template: "t", gate_template: "g" } } });
    const before = { ...emptyState, synced: true, settings: vims, factory: factoryStatus("p1", {}) };
    expect(awaitedBy(before, { ...before, factory: {} }).projects).toEqual(["p1"]);
  });

  it("does not take a status from a machine that does not run the factory for the word of the one that does", () => {
    const standIn = { p1: { ...factoryStatus("p1", {}).p1, holds: false } };
    const before = at({ factory: factoryStatus("p1", { "o__r__1__1": [] }) });
    expect(awaitedBy(before, at({ factory: standIn })).projects).toEqual(["p1"]);
    expect(bridged(before, at({ factory: standIn })).factory?.p1.runs).toHaveLength(1);
    expect(awaitedBy(at({ factory: standIn }), at({ factory: standIn })).projects).toEqual([]);
  });

  it("is the daemon's own state once everyone has answered", () => {
    const now = at({ records: masked });
    expect(bridged(at(), now)).toBe(now);
  });

  it("keeps the Vims sessions and workspaces until the daemon names them again", () => {
    const [sessions, workspaces] = [[{ session: "h1" }], [{ workspace: "v1" }]] as unknown as [NonNullable<FleetState["hostSessions"]>, NonNullable<FleetState["hostWorkspaces"]>];
    const before = at({ hostSessions: sessions, hostWorkspaces: workspaces });
    expect(bridged(before, thin())).toMatchObject({ hostSessions: sessions, hostWorkspaces: workspaces });
    expect(bridged(before, thin({ hostSessions: [], hostWorkspaces: [] }))).toMatchObject({ hostSessions: [], hostWorkspaces: [] });
  });

  it("does not bring back a record that is gone", () => {
    expect(stateOf(bridged(at(), thin({ records: [masked[0]] })), "s2")).toBeUndefined();
  });
});

describe("useContact", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(T0);
  });
  afterEach(() => vi.useRealTimers());

  const live: Link = { tries: 0, retry: () => {} };
  const lost: Link = { ...live, lostAt: T0, tries: 1 };
  const back: Link = { ...live, back: { after: 1000, at: T0 + 1000 } };

  const watch = () => {
    const before = at();
    const view = renderHook(({ sent, link }: { sent: FleetState; link: Link }) => useContact(sent, link, Date.now()), { initialProps: { sent: before, link: live } });
    view.rerender({ sent: before, link: lost });
    act(() => vi.advanceTimersByTime(1000));
    return view;
  };

  it("names who the daemon has not heard from after a restart, and stops once they are all back", () => {
    const { result, rerender } = watch();
    expect(result.current.contact.awaited).toEqual({ machines: [], projects: [] });

    rerender({ sent: thin(), link: back });
    expect(result.current.contact.awaited).toEqual({ machines: [OTHER], projects: ["p1"] });
    expect(stateOf(result.current.state, "s2")).toBe("working");

    const whole = at();
    rerender({ sent: whole, link: back });
    expect(result.current.contact.awaited).toEqual({ machines: [], projects: [] });
    expect(result.current.state).toBe(whole);

    const dropped = at({ factory: {} });
    rerender({ sent: dropped, link: back });
    expect(result.current.state).toBe(dropped);
  });

  it("gives up on a machine that does not come back, says which, and since when it is offline", () => {
    const { result, rerender } = watch();
    const sent = thin();
    rerender({ sent, link: back });
    act(() => vi.advanceTimersByTime(BACK_WITHIN - 1));
    expect(result.current.contact.missed).toBeUndefined();
    act(() => vi.advanceTimersByTime(1));
    expect(result.current.contact.missed).toEqual({ at: T0 + 1000 + BACK_WITHIN, machines: [OTHER], projects: ["p1"] });
    expect(result.current.state).toBe(sent);
    expect(result.current.contact.since).toEqual({ [OTHER]: T0 + 1000 + BACK_WITHIN });
  });

  it("names a factory that does not report though every machine is back", () => {
    const { result, rerender } = watch();
    rerender({ sent: at({ factory: {} }), link: back });
    act(() => vi.advanceTimersByTime(BACK_WITHIN));
    expect(result.current.contact.missed).toEqual({ at: T0 + 1000 + BACK_WITHIN, machines: [], projects: ["p1"] });
  });

  it("keeps the last whole picture when the daemon goes away again before everyone is back", () => {
    const { result, rerender } = watch();
    const sent = thin();
    rerender({ sent, link: back });
    rerender({ sent, link: { ...lost, lostAt: T0 + 1000 } });
    expect(stateOf(result.current.state, "s2")).toBe("working");
    act(() => vi.advanceTimersByTime(BACK_WITHIN * 2));
    expect(stateOf(result.current.state, "s2")).toBe("working");
  });

  it("notes when a machine goes offline, forgets it when it is back, and says nothing of one it never saw online", () => {
    const { result, rerender } = renderHook(({ sent }: { sent: FleetState }) => useContact(sent, live, Date.now()), { initialProps: { sent: at() } });
    expect(result.current.contact.since).toEqual({});
    act(() => vi.advanceTimersByTime(5000));
    rerender({ sent: at({ online: [ME] }) });
    expect(result.current.contact.since).toEqual({ [OTHER]: T0 + 5000 });
    act(() => vi.advanceTimersByTime(5000));
    rerender({ sent: at({ online: [ME] }) });
    expect(result.current.contact.since).toEqual({ [OTHER]: T0 + 5000 });
    rerender({ sent: at() });
    expect(result.current.contact.since).toEqual({});
  });
});
