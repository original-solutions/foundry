import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import type { RunEvent } from "../api";
import { gateLog, leftOf, STEP_NAMES } from "./gateLog";

const HEAD = "9f3c1ab000000000000000000000000000000000";
const NEXT = "77aa2ce000000000000000000000000000000000";
const BASE = "1111111000000000000000000000000000000000";
const PR = "https://github.com/o/r/pull/9";
const COMMENT = `${PR}#issuecomment-1`;

const at = (minute: number, event: string, data: Record<string, unknown>): RunEvent => ({ event, data, generation: 1, ms: minute * 60_000 });
const step = (minute: number, text: string) => at(minute, "step_changed", { step: text });
const parts = (events: RunEvent[]) => gateLog(events).at(-1)!.parts.map(({ key, state }) => `${key} ${state}`);

const local = [step(0, `gate-requested 1 1 ${HEAD} ${BASE} m2`), step(1, "gate-created 1 w9"), at(1, "gate_checkout", { attempt: 1, dir: "x", sha: HEAD, base_sha: BASE })];

describe("the gate's record", () => {
  it("is empty for a run whose record names no gate step", () => {
    expect(gateLog([at(0, "claimed", { machine: "m1" }), at(9, "pr_opened", { pr: 9, url: "u" }), at(9, "gate_checkout", { attempt: 1 }), step(10, "turn-read 4"), step(11, "a-step-of-a-later-build 1 2")])).toEqual([]);
  });

  it("follows a gate on a machine: the suite, the criteria, then the review", () => {
    expect(gateLog(local)).toEqual([{ n: 1, head: HEAD, machine: "m2", parts: [{ key: "suite", state: "running", from: 0 }] }]);
    const judged = [...local, step(6, "gate-ended 1 0"), step(6, `gate-session-requested 1 2 ${HEAD} ${BASE} m2 ["It saves the last body","It keeps two lines"]`), step(7, "gate-session-started 2 s1")];
    expect(gateLog(judged)[0].parts).toEqual([
      { key: "suite", state: "passed", from: 0, to: 6 * 60_000 },
      { key: "criteria", state: "running", from: 6 * 60_000, note: "2 criteria" },
    ]);
    const reviewed = [...judged, step(9, "gate-receipt-passed 2"), step(10, `review-session-requested 1 3 ${HEAD} m3 w10`), step(18, `review-saved 3 done 2 5 ${HEAD} 0 0 1 ${COMMENT}`), step(18, "gate-ended 3 0"), step(18, "review-passed 3")];
    expect(gateLog(reviewed)[0]).toMatchObject({ machine: "m3", parts: [{ key: "suite" }, { key: "criteria", state: "passed", to: 9 * 60_000 }, { key: "review", state: "passed", from: 600_000, to: 18 * 60_000, note: "5/5", url: COMMENT }] });
  });

  it("follows a gate in CI, where the checks run beside the criteria and the review", () => {
    const ci = [step(0, `ci-waiting 1 ${HEAD} 3 99 ${BASE}`), step(0, `gate-session-requested 1 1 ${HEAD} ${BASE} m2`), step(3, "gate-receipt-passed 1"), step(3, `review-session-requested 1 2 ${HEAD} m2 w1`)];
    expect(parts(ci)).toEqual(["checks running", "criteria passed", "review running"]);
    const green = [...ci, at(7, "gate_command", { attempt: 1, command: "required check check", exit_code: 0, duration_ms: 0 }), at(7, "gate_command", { attempt: 1, command: "required check e2e", exit_code: 0, duration_ms: 0 }), step(7, `gate-passed ${HEAD} 2`)];
    expect(gateLog(green)[0].parts).toEqual([
      { key: "checks", state: "passed", from: 0, to: 7 * 60_000, note: "check, e2e" },
      { key: "criteria", state: "passed", from: 0, to: 3 * 60_000 },
      { key: "review", state: "running", from: 3 * 60_000 },
    ]);
  });

  it("names the check that failed", () => {
    const red = [step(0, `ci-waiting 1 ${HEAD} 3 99 ${BASE}`), at(7, "gate_command", { attempt: 1, command: "required check check", exit_code: 0, duration_ms: 0 }), at(7, "gate_command", { attempt: 1, command: "required check e2e", exit_code: 1, duration_ms: 0 }), step(8, "gate-failing 1 checks")];
    expect(gateLog(red)[0]).toMatchObject({ ended: "failed", by: "checks", at: 8 * 60_000, parts: [{ key: "checks", state: "failed", note: "e2e failed" }] });
  });

  it("keeps an attempt that failed, says what failed it, and stops what still ran", () => {
    const back = [
      step(0, `ci-waiting 1 ${HEAD} 3 99 ${BASE}`),
      step(1, `review-session-requested 1 2 ${HEAD} m2 w1`),
      step(9, `review-saved 2 open 1 3 ${HEAD} 2 1 0 ${COMMENT} F1,F2,F3`),
      step(9, "gate-failing 1 review"),
      step(9, "gate-sending 1 4"),
      step(20, `ci-waiting 2 ${NEXT} 3 99 ${BASE}`),
    ];
    const log = gateLog(back);
    expect(log.map(({ n, ended, by }) => [n, ended, by])).toEqual([
      [1, "failed", "review"],
      [2, undefined, undefined],
    ]);
    expect(log[0].parts).toEqual([
      { key: "checks", state: "stopped", from: 0, to: 9 * 60_000 },
      { key: "review", state: "failed", from: 60_000, to: 9 * 60_000, note: "3/5 · 2 blockers, 1 action", url: COMMENT },
    ]);
    expect(leftOf(log)).toEqual(["review"]);
  });

  it("says a conflict or a moved head ended an attempt", () => {
    expect(gateLog([step(4, "gate-failing 1 conflict")])).toEqual([{ n: 1, parts: [], ended: "failed", by: "conflict", at: 4 * 60_000 }]);
    const moved = gateLog([...local, step(5, `gate-head-moved 1 ${NEXT}`)]);
    expect(moved[0]).toMatchObject({ ended: "moved", parts: [{ key: "suite", state: "stopped" }] });
  });

  it("takes the checks a local gate waited for last as passed once the pull request is marked ready", () => {
    const waited = [...local, step(6, "gate-ended 1 0"), step(6, `gate-passed ${HEAD} 2`), step(6, "checks-waiting 3 99")];
    expect(parts(waited)).toEqual(["suite passed", "checks running"]);
    expect(gateLog([...waited, step(9, "gate-ready-marked 1")])[0]).toMatchObject({ ended: "ready", parts: [{ state: "passed" }, { key: "checks", state: "passed" }] });
  });

  it("keeps the attempt when the gate could not run, with why and how often, until it runs again", () => {
    const broken = [...local, step(3, "gate-could-not-run 1 1 2 2 its machine is gone"), step(4, "gate-waiting 2")];
    expect(gateLog(broken)[0]).toMatchObject({ trouble: { times: 2, why: "its machine is gone" }, parts: [{ key: "suite", state: "again" }] });
    const again = gateLog([...broken, step(6, `gate-requested 1 2 ${HEAD} ${BASE} m3`)]);
    expect(again).toHaveLength(1);
    expect(again[0].trouble).toBeUndefined();
    expect(again[0]).toMatchObject({ machine: "m3", parts: [{ key: "suite", state: "running", from: 6 * 60_000 }] });
  });

  it("knows a wait for room from its step until the gate is placed", () => {
    const queued = [step(2, "gate-queued 1 gate 120000")];
    expect(gateLog(queued)).toEqual([{ n: 1, parts: [], queued: { what: "gate", since: 120_000 } }]);
    expect(gateLog([...queued, ...local])[0].queued).toBeUndefined();
  });

  const seats = (...ready: boolean[]) => JSON.stringify(["correctness", "shipping_risk", "intent"].slice(0, ready.length).map((lens, i) => ({ lens, model: "m", effort: "high", ready: ready[i], win: null, risk: null })));
  const council = (ended: string, clean: boolean, open: string[], head = HEAD, kind = "review") => [
    step(0, `council-requested 1 1 ${HEAD} m2 w1 4`),
    step(5, `council-ended 1 {"seats":${ended},"clean":${clean},"diff_facts":null}`),
    step(5, `council-saved 9 ${kind} 4 ${head} ${BASE} {"clean":${clean},"open":${JSON.stringify(open)},"closed":[],"settled":[]}`),
    step(6, "council-posted 1 99"),
  ];

  it("follows the council's review and the Director's ruling", () => {
    const events = [...council(seats(true, false, true), false, ["c1", "c2"]), step(6, `ruling-requested 1 ${HEAD} m2 c1,c2`)];
    expect(gateLog(events, PR)[0].parts).toEqual([
      { key: "council", state: "failed", from: 0, to: 5 * 60_000, note: "2 findings", url: `${PR}#issuecomment-99` },
      { key: "ruling", state: "running", from: 6 * 60_000, note: "2 findings" },
    ]);
    expect(parts([...events, step(8, `ruling-saved 1 - [{"id":"c1","ruling":"wrong","reason":"r"}]`)])).toEqual(["council failed", "ruling passed"]);
  });

  it("takes a council that is ready on its second turn, with nothing open, as passed", () => {
    expect(parts(council(seats(true, true, true), false, []))).toEqual(["council passed"]);
    expect(parts(council(seats(true, true, true), true, []))).toEqual(["council passed"]);
  });

  it.each([
    ["a seat is not ready", seats(true, true, false), []],
    ["a finding is open", seats(true, true, true), ["c1"]],
    ["a lens has no seat", seats(true, true), []],
  ])("takes a council as failed when %s", (_, ended, open) => {
    expect(parts(council(ended, false, open))).toEqual(["council failed"]);
  });

  it("does not take a shadow council's record, nor one of another commit, for the gate's own", () => {
    expect(parts(council(seats(true, true, true), true, ["c1"], HEAD, "shadow"))).toEqual(["council running"]);
    expect(parts(council(seats(true, true, true), true, ["c1"], NEXT))).toEqual(["council running"]);
  });

  it("links the council's comment only from its id and the run's pull request", () => {
    const urlOf = (events: RunEvent[], pr?: string) => gateLog(events, pr)[0].parts[0].url;
    const events = council(seats(true, true, true), true, []);
    expect(urlOf(events, PR)).toBe(`${PR}#issuecomment-99`);
    expect(urlOf(events)).toBeUndefined();
    expect(urlOf(events, "javascript:alert(1)//")).toBeUndefined();
    expect(urlOf([...events.slice(0, 3), step(6, `council-posted 1 ${COMMENT}`)], PR)).toBeUndefined();
  });

  it("puts a ruling on the attempt it judges, though it counts its own numbers", () => {
    const events = [
      step(0, `gate-requested 1 1 ${HEAD} ${BASE} m2`),
      step(5, "gate-failing 1 command"),
      step(9, `gate-requested 2 3 ${NEXT} ${BASE} m2`),
      step(12, "gate-ended 3 0"),
      step(12, `review-session-requested 2 4 ${NEXT} m2 w1`),
      step(20, `review-saved 4 open 1 4 ${NEXT} 0 1 0 ${COMMENT} F1`),
      step(21, `ruling-requested 1 ${NEXT} m2 F1`),
    ];
    const keys = (log: ReturnType<typeof gateLog>) => log.map(({ n, parts: list }) => [n, list.map(({ key, state }) => `${key} ${state}`)]);
    expect(keys(gateLog(events))).toEqual([
      [1, ["suite failed"]],
      [2, ["suite passed", "review failed", "ruling running"]],
    ]);
    const later = [...events, step(22, "gate-failing 2 review"), step(30, `ci-waiting 3 ${HEAD} 3 99 ${BASE}`), step(31, `ruling-saved 1 - [{"id":"F1","ruling":"wrong","reason":"r"}]`)];
    expect(keys(gateLog([...events, later.at(-1)!]))[1][1]).toContain("ruling passed");
    expect(keys(gateLog(later))[1][1]).toContain("ruling passed");
    expect(keys(gateLog(later))[2]).toEqual([3, ["checks running"]]);
  });

  it("shows a ruling when the attempt placed no gate request of its own", () => {
    expect(parts([step(0, `ci-waiting 1 ${HEAD} 3 99 ${BASE}`), step(3, `ruling-requested 1 ${HEAD} m2 F1`)])).toEqual(["checks running", "ruling running"]);
  });

  it("leaves out a link that is not a GitHub page, and a step it cannot read", () => {
    const events = [step(0, `review-requested 1 2 ${HEAD} m2`), step(9, `review-saved 2 done 1 5 ${HEAD} 0 0 0 javascript:alert(1)`), step(9, "gate-requested x"), step(9, "gate-ended"), at(9, "step_changed", {})];
    expect(gateLog(events)[0].parts[0]).toEqual({ key: "review", state: "passed", from: 0, to: 9 * 60_000, note: "5/5" });
    expect(gateLog(events)).toHaveLength(1);
  });

  it("reads only steps the daemon still writes", () => {
    const steps = readFileSync(path.resolve(import.meta.dirname, "../../../crates/foundryd/src/factory/ledger/steps.rs"), "utf8");
    expect(STEP_NAMES.filter((name) => !steps.includes(`("${name}", Some(`))).toEqual([]);
  });
});
