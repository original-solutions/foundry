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

  it("is done waiting for room when the ruled gate is placed, the Director's token goes missing or the session takes another turn", () => {
    const queued = [...local, step(20, "gate-failing 1 review"), step(21, "gate-queued 2 review 120000")];
    expect(gateLog(queued)[1].queued).toEqual({ what: "review", since: 21 * 60_000 });
    for (const next of [`ruling-gate-requested 2 4 ${HEAD} m3 1`, "ruling-secret-waiting 1", "turn-read 2"]) expect(gateLog([...queued, step(22, next)])[1].queued).toBeUndefined();
    const broken = [...queued, step(22, "review-could-not-run 2 3 1 2 claude did not answer")];
    expect(gateLog(broken)[1].trouble).toBeDefined();
    expect(gateLog([...broken, step(23, `ruling-gate-requested 2 4 ${HEAD} m3 1`)])[1].trouble).toBeUndefined();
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

  describe("a criterion the gate session found unmet, or a session that has to run again", () => {
    const asked = [...local, step(6, "gate-ended 1 0"), step(6, `gate-session-requested 1 2 ${HEAD} ${BASE} m2 ["It saves the last body"]`), step(7, "gate-session-started 2 s1")];

    it("fails the criteria, and with them the attempt", () => {
      expect(gateLog([...asked, step(9, "gate-receipt-failed 2")])[0].parts[1]).toEqual({ key: "criteria", state: "failed", from: 6 * 60_000, to: 9 * 60_000, note: "1 criterion" });
      const failed = gateLog([...asked, step(9, "gate-receipt-failed 2"), step(10, "gate-failing 1 receipt")])[0];
      expect(failed).toMatchObject({ ended: "failed", by: "receipt", at: 10 * 60_000, parts: [{ key: "suite", state: "passed" }, { key: "criteria", state: "failed", to: 9 * 60_000 }] });
    });

    it("blames the criteria for an attempt that failed on its receipt with no word of its own", () => {
      expect(gateLog([...asked, step(10, "gate-failing 1 receipt")])[0].parts[1]).toMatchObject({ key: "criteria", state: "failed", to: 10 * 60_000 });
    });

    it("waits to try the session again, then runs it with nothing of the trouble left", () => {
      const again = [...asked, step(8, "gate-session-retried 1 2 1 the session stopped early")];
      expect(gateLog(again)[0]).toMatchObject({ trouble: { times: 1, why: "the session stopped early" }, parts: [{}, { key: "criteria", state: "again", to: 8 * 60_000 }] });
      const running = gateLog([...again, step(11, "gate-session-started 2 s2")])[0];
      expect(running.trouble).toBeUndefined();
      expect(running.parts[1]).toEqual({ key: "criteria", state: "running", from: 11 * 60_000, note: "1 criterion" });
    });
  });

  it("opens the attempt a wrong finding leads to with what the ruled attempt had passed", () => {
    const ruled = [
      ...local,
      step(6, "gate-ended 1 0"),
      step(6, `gate-session-requested 1 2 ${HEAD} ${BASE} m2 ["It saves the last body"]`),
      step(8, "gate-receipt-passed 2"),
      step(8, `review-session-requested 1 3 ${HEAD} m2 w1`),
      step(20, `review-saved 3 open 1 4 ${HEAD} 0 1 0 ${COMMENT} F1`),
      step(20, `ruling-requested 1 ${HEAD} m2 F1`),
      step(20, "gate-failing 1 review"),
      step(25, `ruling-saved 1 - [{"id":"F1","ruling":"wrong","reason":"r"}]`),
      step(25, `ruling-gate-requested 2 4 ${HEAD} m3 1`),
      step(25, `gate-passed ${HEAD} 2`),
    ];
    const log = gateLog(ruled);
    expect(log[1]).toEqual({
      n: 2,
      head: HEAD,
      machine: "m3",
      parts: [
        { key: "suite", state: "passed", from: 0, to: 6 * 60_000 },
        { key: "criteria", state: "passed", from: 6 * 60_000, to: 8 * 60_000, note: "1 criterion" },
      ],
    });
    expect(leftOf(log)).toEqual(["review"]);
    const reviewing = gateLog([...ruled, step(26, `review-session-requested 2 5 ${HEAD} m3 w1`)]);
    expect(leftOf(reviewing)).toEqual([]);
    expect(reviewing[0].ended).toBe("failed");
  });

  describe("a council of any number of seats", () => {
    const seats = (...lenses: string[]) => JSON.stringify(lenses.map((lens) => ({ lens, model: "opus", effort: "high" })));
    const ended = (...ready: [string, boolean][]) => JSON.stringify({ seats: ready.map(([lens, is]) => ({ lens, ready: is })) });
    const four = ["correctness", "correctness", "shipping_risk", "intent"];
    const part = (started: string[], end: string, open: string[] = []) => {
      const log = [
        ...local,
        step(20, `council-requested 1 3 ${HEAD} m3 w1 review-1`),
        ...started.map((text) => step(21, text)),
        step(22, "council-started 3"),
        step(25, `council-ended 3 ${end}`),
        step(26, `council-saved 1 review review-1 ${HEAD} ${BASE} {"clean":${open.length === 0},"open":${JSON.stringify(open)},"closed":[],"settled":[]}`),
      ];
      return gateLog(log)[0].parts.find((part) => part.key === "council");
    };
    const council = (started: string[], end: string) => part(started, end)?.state;

    it.each([
      ["four ready seats", four.map((lens) => [lens, true])],
      ["four seats, the last not ready", four.map((lens, i) => [lens, i < 3])],
      ["four seats, the second on correctness not ready", four.map((lens, i) => [lens, i !== 1])],
      ["three of the four seats", four.slice(1).map((lens) => [lens, true])],
      ["five seats where four started", [...four, "intent"].map((lens) => [lens, true])],
    ] as [string, [string, boolean][]][])("decides from the seats the record says it had: %s", (what, ready) => {
      expect(council([`council-seats review 3 ${seats(...four)}`], ended(...ready))).toBe(what === "four ready seats" ? "passed" : "failed");
    });

    it("reads one seat as a whole council", () => {
      expect(council([`council-seats review 3 ${seats("intent")}`], ended(["intent", true]))).toBe("passed");
    });

    it("needs three seats of a record that does not say how many started", () => {
      expect(council([], ended(["correctness", true], ["shipping_risk", true], ["intent", true]))).toBe("passed");
      expect(council([], ended(["correctness", true], ["intent", true]))).toBe("failed");
      expect(council([], ended(...four.map((lens) => [lens, true] as [string, boolean])))).toBe("failed");
      expect(council([], ended(["correctness", true], ["correctness", true], ["intent", true]))).toBe("failed");
    });

    it("takes no count from a shadow council, or from a list it cannot read", () => {
      const three = ended(["correctness", true], ["shipping_risk", true], ["intent", true]);
      expect(council([`council-seats shadow 3 ${seats("intent")}`], three)).toBe("passed");
      expect(council(["council-seats review 3 {"], three)).toBe("passed");
    });

    describe("some of whose seats did not run", () => {
      const three = ["correctness", "correctness", "intent"];
      const missing = (...gone: [string, string][]) => `council-missing review 3 ${JSON.stringify(gone.map(([provider, reason]) => ({ provider, reason })))}`;
      const ran = `council-seats review 3 ${seats(...three)}`;
      const all = ended(...three.map((lens) => [lens, true] as [string, boolean]));

      it("decides from the seats that ran, and says how many ran and why the others did not", () => {
        expect(part([missing(["grok", "not signed in"]), ran], all)).toMatchObject({ state: "passed", note: "3 of 4 seats ran. Grok: not signed in." });
        expect(part([missing(["grok", "not signed in"]), ran], ended(["correctness", true], ["correctness", true]))).toMatchObject({ state: "failed", note: "3 of 4 seats ran. Grok: not signed in." });
      });

      it("counts every missing seat and gives one agent's reason once", () => {
        expect(part([missing(["grok", "not signed in"], ["grok", "not signed in"], ["codex", "at its limit"]), ran], all)?.note).toBe("3 of 6 seats ran. Grok: not signed in. Codex: at its limit.");
      });

      it("keeps the count beside the findings", () => {
        expect(part([missing(["grok", "not signed in"]), ran], all, ["c1", "c2"])).toMatchObject({ state: "failed", note: "2 findings · 3 of 4 seats ran. Grok: not signed in." });
      });

      it("says nothing when every seat ran", () => {
        expect(part([ran], all)?.note).toBeUndefined();
        expect(part([missing(["grok", "not signed in"]), ran, missing()], all)?.note).toBeUndefined();
      });

      it("leaves out the missing seats of a shadow review", () => {
        expect(part([missing(["grok", "not signed in"]).replace("review", "shadow"), ran], all)?.note).toBeUndefined();
      });
    });

    it("counts the seats of the review they belong to", () => {
      expect(council([`council-seats review 3 ${seats(...four)}`, `council-seats review 9 ${seats("intent")}`], ended(...four.map((lens) => [lens, true] as [string, boolean])))).toBe("passed");
    });
  });

  describe("a review carried through a resolved conflict", () => {
    const round = [step(30, `ci-waiting 2 ${NEXT} 3 99 ${BASE}`), step(31, `review-carried 2 ${HEAD} ${NEXT}`)];

    it("is shown as passed, says which head was reviewed, and leaves nothing to run", () => {
      const before = [step(0, `ci-waiting 1 ${HEAD} 3 99 ${BASE}`), step(1, `council-requested 1 2 ${HEAD} m2 w1 7`), step(9, "gate-ready-marked 1")];
      const log = gateLog([...before, ...round]);
      expect(log[1].parts).toEqual([
        { key: "checks", state: "running", from: 30 * 60_000 },
        { key: "council", state: "passed", from: 31 * 60_000, to: 31 * 60_000, note: "carried from 9f3c1ab" },
      ]);
      expect(leftOf(log)).toEqual([]);
    });

    it("is shown as a review when no earlier attempt says which kind it was", () => {
      expect(parts(round)).toEqual(["checks running", "review passed"]);
    });
  });

  describe("the steps as the daemon writes them", () => {
    const written = JSON.parse(readFileSync(path.resolve(import.meta.dirname, "../generated/gate-steps.json"), "utf8")) as string[];
    const events = written.map((text, i) => step(i, text));
    const upTo = (start: string) => gateLog(events.slice(0, written.findIndex((text) => text.startsWith(start)) + 1), PR);

    it("has a sample of every step the page reads, and of no other", () => {
      expect([...new Set(written.map((text) => text.split(" ")[0]))].sort()).toEqual([...STEP_NAMES].sort());
    });

    it("reads the missing seats where the daemon records them", () => {
      expect(upTo("council-seats")[1].parts.find(({ key }) => key === "council")?.note).toBe("3 of 4 seats ran. Grok: not signed in.");
    });

    it("finds each word where the daemon puts it", () => {
      const [a, b] = ["a", "b"].map((letter) => letter.repeat(40));
      const seen = gateLog(events, PR).map(({ n, head, machine, ended, by, parts: list }) => [n, head, machine, ended, by, list.map(({ key, state, note, url }) => [key, state, note, url])]);
      expect(seen).toEqual([
        [1, a, "m2", "failed", "review", [
          ["suite", "passed", undefined, undefined],
          ["criteria", "passed", "2 criteria", undefined],
          ["review", "failed", "3/5 · 1 blocker, 2 actions", `${PR}#issuecomment-31`],
          ["ruling", "passed", "3 findings", undefined],
        ]],
        [2, a, "m4", "moved", undefined, [
          ["suite", "passed", undefined, undefined],
          ["criteria", "passed", "2 criteria", undefined],
          ["checks", "stopped", undefined, undefined],
          ["review", "passed", undefined, undefined],
          ["council", "passed", undefined, `${PR}#issuecomment-32`],
        ]],
        [3, b, "m1", "failed", "receipt", [
          ["checks", "stopped", undefined, undefined],
          ["criteria", "failed", "1 criterion", undefined],
          ["review", "stopped", undefined, undefined],
        ]],
        [4, b, undefined, "moved", undefined, [["checks", "stopped", undefined, undefined]]],
        [5, b, undefined, "ready", undefined, [
          ["checks", "passed", undefined, undefined],
          ["review", "passed", "carried from aaaaaaa", undefined],
          ["council", "passed", "carried from aaaaaaa", undefined],
        ]],
      ]);
    });

    it("reads a wait and a gate that could not run while they last", () => {
      expect(upTo("gate-queued")[0].queued).toEqual({ what: "gate", since: 0 });
      expect(upTo("gate-could-not-run")[0].trouble).toEqual({ times: 2, why: "the disk is full" });
      expect(upTo("gate-session-retried")[0].trouble).toEqual({ times: 3, why: "the session stopped early" });
      expect(upTo("review-could-not-run")[0].trouble).toEqual({ times: 4, why: "claude did not answer" });
    });
  });
});
