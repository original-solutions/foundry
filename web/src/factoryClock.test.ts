import { describe, expect, it } from "vitest";
import { advancing, AT_MOST, FactoryClock, PACE, type PassState, PER_PASS, stateOf, STEP, turns, twoFurtherPasses } from "../e2e/factory-clock";
import { terminal, workspace } from "./test-fixtures";

const PROJECT = "the-project";
const START: PassState = { project: PROJECT, writer: "me", holds: true, generation: 4, pass: 10, titles: ["left from an earlier check"], busy: [] };

type Turn = (world: World) => void;

interface World {
  title: string;
  state: PassState | null;
}

const passes: Turn = (world) => {
  world.state = { ...world.state!, pass: world.state!.pass + 1, titles: [world.title] };
};
const fails: Turn = (world) => {
  world.state = { ...world.state!, pass: world.state!.pass + 1 };
};
const stays: Turn = () => {};
const becomes = (change: Partial<PassState>): Turn => (world) => {
  world.state = { ...world.state!, ...change };
};

async function watched(turns: Turn[], between?: () => void | Promise<void>) {
  const world: World = { title: "", state: { ...START } };
  const left = [...turns];
  const changes: string[] = [];
  let time = 0;
  const outcome = await twoFurtherPasses({
    project: PROJECT,
    within: 5_000,
    read: async () => world.state,
    change: (title) => {
      changes.push(title);
      world.title = title;
    },
    between,
    now: () => time,
    sleep: async (ms) => {
      time += ms;
      (left.shift() ?? stays)(world);
    },
  }).then(
    (state) => ({ state, error: "" }),
    (error: Error) => ({ state: null, error: error.message }),
  );
  return { ...outcome, changes, unused: left.length, time };
}

describe("two further factory passes", () => {
  it("are seen when two passes of one holder each read a new change", async () => {
    const { state, changes } = await watched([passes, passes]);
    expect(state?.pass).toBe(12);
    expect(new Set(changes).size).toBe(2);
  });

  it("are seen when passes that read nothing new come between", async () => {
    const { state } = await watched([fails, stays, passes, fails, fails, stays, passes]);
    expect(state?.pass).toBe(15);
  });

  it.each<[string, Turn[]]>([
    ["the same status read again and again", [stays, stays, stays]],
    ["passes 10, 10 and 11", [stays, passes]],
    ["pass 12 with no change read", [becomes({ pass: 12 })]],
    ["two failed passes that repeat the first good state", [fails, fails]],
    ["two failed passes that repeat the state of a good one", [passes, fails, fails]],
    ["a change read twice by the same pass", [passes, (world) => void (world.state = { ...world.state!, titles: [world.title] })]],
    ["a pass without the lease", [passes, becomes({ holds: false }), passes]],
    ["a good pass on each side of a lost lease", [passes, becomes({ holds: false }), becomes({ holds: true }), passes]],
    ["passes of another project", [becomes({ project: "another" }), passes, passes]],
    ["a good pass on each side of a change of writer", [passes, becomes({ writer: "another" }), passes]],
    ["a good pass on each side of a change of generation", [passes, becomes({ generation: 5 }), passes]],
    ["a good pass on each side of a pass count that went back", [passes, becomes({ pass: 3 }), passes]],
    ["a good pass on each side of a pass count that went back and then past where it was", [passes, becomes({ pass: 3 }), becomes({ pass: 11 }), passes]],
    ["a project with no writer", [becomes({ writer: null }), passes, passes]],
  ])("are not seen in %s", async (_, turns) => {
    const { state, error, unused } = await watched(turns);
    expect(unused).toBe(0);
    expect(state).toBeNull();
    expect(error).toContain("two further factory passes");
  });

  it("are counted again from the start under a new holder", async () => {
    const { state } = await watched([passes, becomes({ writer: "another", generation: 5 }), passes, passes]);
    expect(state).toMatchObject({ writer: "another", generation: 5, pass: 13 });
  });

  it("never use the same change twice, in one check or in the next", async () => {
    const first = await watched([passes, passes]);
    const second = await watched([passes, passes]);
    expect(new Set([...first.changes, ...second.changes]).size).toBe(4);
  });

  it("leave room for an action that comes one pass late", async () => {
    let builds = 1;
    const { state } = await watched([passes, passes], () => {
      builds += 1;
    });
    expect(state).not.toBeNull();
    expect(builds).toBe(2);
  });

  it("are not over while work they started still runs", async () => {
    const { state, changes, unused } = await watched([passes, becomes({ busy: ["a/b#1 building"] }), passes, stays, passes, becomes({ busy: [] })]);
    expect(unused).toBe(0);
    expect(state?.busy).toEqual([]);
    expect(changes).toHaveLength(2);
  });

  it("are not over while the second one shows work it started", async () => {
    const starts: Turn = (world) => {
      passes(world);
      becomes({ busy: ["a/b#1 claimed"] })(world);
    };
    const { state, unused } = await watched([passes, starts, stays, stays, becomes({ busy: [] })]);
    expect(unused).toBe(0);
    expect(state?.pass).toBe(12);
  });

  it("are counted again when the lease is lost while work still runs", async () => {
    const { state, unused } = await watched([passes, becomes({ busy: ["a/b#1 building"] }), passes, becomes({ holds: false, busy: [] }), becomes({ holds: true }), passes, passes]);
    expect(unused).toBe(0);
    expect(state?.pass).toBe(14);
  });

  it("name the work that never ended in the error", async () => {
    const { state, error } = await watched([passes, becomes({ busy: ["a/b#1 building"] }), passes]);
    expect(state).toBeNull();
    expect(error).toContain("a/b#1 building");
  });

  describe("when the last reads give no state", () => {
    const ended = async (reads: (() => Promise<PassState | null>)[]) => {
      const left = [...reads];
      let time = 0;
      const waiting = twoFurtherPasses({
        project: PROJECT,
        within: reads.length * PACE,
        read: () => left.shift()!(),
        change: () => {},
        now: () => time,
        sleep: async (ms) => void (time += ms),
      });
      return waiting.then(
        () => "",
        (error: Error) => error.message,
      );
    };
    const sees = (pass: number) => async () => ({ ...START, pass });
    const breaks = async () => Promise.reject(new Error("the daemon stopped"));

    it("the error holds the last state seen and why the last read failed", async () => {
      const error = await ended([sees(10), sees(17), breaks, breaks]);
      expect(error).toContain('"pass":17');
      expect(error).not.toContain('"pass":10');
      expect(error).toContain("the last read failed: the daemon stopped");
    });

    it("the error holds the last state seen and says the project had no status", async () => {
      const error = await ended([sees(17), async () => null]);
      expect(error).toContain('"pass":17');
      expect(error).toContain("the last read failed: the project had no status");
    });

    it("the error says that no state was ever seen", async () => {
      expect(await ended([breaks])).toContain("the last state was null, and the last read failed: the daemon stopped");
    });

    it("a failed read is not named once a later one gives a state", async () => {
      const error = await ended([breaks, sees(17)]);
      expect(error).toContain('"pass":17');
      expect(error).not.toContain("the last read failed");
    });
  });

  it("stop being waited for at the limit, with the last state in the error", async () => {
    const { error, time } = await watched([passes, fails, becomes({ holds: false })]);
    expect(time).toBeLessThanOrEqual(5_000 + PACE);
    expect(error).toContain("5000 ms");
    expect(error).toContain('"pass":12');
    expect(error).toContain('"holds":false');
  });

  it("make the second change only after what comes between has ended", async () => {
    let ended = false;
    const title: boolean[] = [];
    let time = 0;
    let state = { ...START };
    await twoFurtherPasses({
      project: PROJECT,
      within: 5_000,
      read: async () => state,
      change: (next) => {
        title.push(ended);
        state = { ...state, titles: [next] };
      },
      between: async () => {
        for (let turn = 0; turn < 5; turn += 1) await Promise.resolve();
        ended = true;
      },
      now: () => time,
      sleep: async (ms) => {
        time += ms;
        state = { ...state, pass: state.pass + 1 };
      },
    });
    expect(title).toEqual([false, true]);
  });

  it("stop being waited for when the daemon never answers", async () => {
    const waiting = twoFurtherPasses({
      project: PROJECT,
      within: 60,
      read: (signal) => new Promise((_, reject) => signal.addEventListener("abort", () => reject(new Error("no answer")))),
      change: () => {},
      now: () => performance.now(),
      sleep: (ms) => new Promise((done) => setTimeout(done, ms)),
    });
    await expect(waiting).rejects.toThrow(/no answer/);
  });
});

describe("the state read from the daemon", () => {
  const status = { holds: true, generation: 4, pass: 10, foreign: [{ issue: "a/b#9000", title: "seen", state: "building" }], ready: [] as unknown[], runs: [] as unknown[] };
  const open = { run: "a/b#1", step: "pr-open", holds_slot: false, holds_gate: false, relaunching: false };

  it("is the named project's own", () => {
    const answer = { projects: [{ id: "another", writer: "you", status: { ...status, pass: 99 } }, { id: PROJECT, writer: "me", status }] };
    expect(stateOf(answer, PROJECT)).toEqual({ project: PROJECT, writer: "me", holds: true, generation: 4, pass: 10, titles: ["seen"], busy: [] });
  });

  it.each<[string, { ready?: unknown[]; runs?: unknown[] }, string[]]>([
    ["nothing for a run that only waits at its open pull request", { runs: [open] }, []],
    ["an issue that waits to be claimed, and why", { ready: [{ issue: "a/b#2", reason: "no slot" }] }, ["a/b#2 ready: no slot"]],
    ["a run that is being built", { runs: [open, { ...open, run: "a/b#3", step: "building" }] }, ["a/b#3 building"]],
    ["a run whose session holds a slot", { runs: [{ ...open, holds_slot: true }] }, ["a/b#1 pr-open"]],
    ["a run whose gate or review is going on", { runs: [{ ...open, holds_gate: true }] }, ["a/b#1 pr-open"]],
    ["a run that is about to be started again", { runs: [{ ...open, relaunching: true }] }, ["a/b#1 pr-open"]],
  ])("names as work going on %s", (_, change, busy) => {
    expect(stateOf({ projects: [{ id: PROJECT, writer: "me", status: { ...status, ...change } }] }, PROJECT)?.busy).toEqual(busy);
  });

  it("names as work going on each shadow review of the project whose workspace is still there", () => {
    const answer = { projects: [{ id: PROJECT, writer: "me", status: { ...status, runs: [open] } }] };
    const of = { project: PROJECT };
    const records = [
      workspace("me", "w1", "fac/1-1-s2", of),
      workspace("me", "w2", "fac/3-1-s1", { ...of, deleted: true }),
      workspace("me", "w3", "fac/4-1-s1", { project: "another" }),
      workspace("me", "w4", "fac/1-1", of),
      workspace("me", "w5", "fac/1-1-v1", of),
      workspace("me", "w6", "tidy-s1", of),
      terminal("me", "t1", "w1"),
    ];
    expect(stateOf(answer, PROJECT, records)?.busy).toEqual(["fac/1-1-s2 shadow review"]);
  });

  it("keeps the wait open for a shadow review that the last pass started, until its workspace is gone", async () => {
    let time = 0;
    let title = "";
    let pass = 10;
    const read = async () => {
      const answer = { projects: [{ id: PROJECT, writer: "me", status: { ...status, pass, foreign: [{ ...status.foreign[0], title }], runs: [open] } }] };
      const shadow = workspace("me", "w1", "fac/1-1-s1", { project: PROJECT, deleted: pass >= 15 });
      return stateOf(answer, PROJECT, pass >= 12 ? [shadow] : []);
    };
    const seen = await twoFurtherPasses({
      project: PROJECT,
      within: 5_000,
      read,
      change: (next) => {
        title = next;
      },
      now: () => time,
      sleep: async (ms) => {
        time += ms;
        pass += 1;
      },
    });
    expect(seen.pass).toBe(15);
  });

  it("is nothing for a project with no status or not listed", () => {
    expect(stateOf({ projects: [{ id: PROJECT, writer: null, status: null }] }, PROJECT)).toBeNull();
    expect(stateOf({ projects: [] }, PROJECT)).toBeNull();
  });
});

describe("a factory's clock", () => {
  it("is written as the total, and only for its own factory", () => {
    const [one, other]: string[][] = [[], []];
    const clock = new FactoryClock((text) => one.push(text));
    const untouched = new FactoryClock((text) => other.push(text));
    clock.advance(2);
    clock.advance(5);
    expect(one).toEqual(["2", "7"]);
    expect(clock.ahead).toBe(7);
    expect(other).toEqual([]);
    expect(untouched.ahead).toBe(0);
  });

  it.each([0, -1, 1.5, Number.NaN, PER_PASS + 1])("refuses to go %s seconds at once", (seconds) => {
    const written: string[] = [];
    expect(() => new FactoryClock((text) => written.push(text)).advance(seconds)).toThrow(/seconds/);
    expect(written).toEqual([]);
  });
});

describe("a wait the clock is driven through", () => {
  function driven(answer: (at: number, ahead: number) => string | null | Error) {
    let time = 0;
    const clock = new FactoryClock(() => {});
    const until = async (real: number) => {
      while (time < real) await Promise.resolve();
      return "done";
    };
    const run = <T>(wait: () => Promise<T>) =>
      advancing(wait, {
        clock,
        passes: async () => {
          const told = answer(time, clock.ahead);
          if (told instanceof Error) throw told;
          return told;
        },
        sleep: async (ms) => {
          time += ms;
          for (let turn = 0; turn < 5; turn += 1) await Promise.resolve();
        },
      });
    return { clock, run, until };
  }

  it("goes one step at a time while passes keep coming", async () => {
    const { clock, run, until } = driven((_, ahead) => String(Math.floor(ahead / 10)));
    await expect(run(() => until(20 * PACE))).resolves.toBe("done");
    expect(clock.ahead).toBeGreaterThanOrEqual(18 * STEP);
    expect(clock.ahead).toBeLessThanOrEqual(22 * STEP);
  });

  it("waits for the next pass after the time one pass needs", async () => {
    const { clock, run, until } = driven(() => "10");
    await run(() => until(100 * PACE));
    expect(clock.ahead).toBe(PER_PASS);
  });

  it("does not move while the daemon does not answer", async () => {
    const { clock, run, until } = driven((at) => (at % 2 ? null : new Error("restarting")));
    await run(() => until(50 * PACE));
    expect(clock.ahead).toBe(0);
  });

  it("stops at the most one wait may take", async () => {
    const { clock, run, until } = driven((at) => String(at));
    await run(async () => {
      await until((AT_MOST / STEP) * PACE);
      await new Promise((done) => setTimeout(done, 20));
    });
    expect(clock.ahead).toBe(AT_MOST);
  });

  it("stops when the wait ends, and gives the wait's own failure", async () => {
    const { clock, run, until } = driven((at) => String(at));
    await expect(run(() => until(3 * PACE).then(() => Promise.reject(new Error("the wait failed"))))).rejects.toThrow("the wait failed");
    const { ahead } = clock;
    await new Promise((done) => setTimeout(done, 20));
    expect(clock.ahead).toBe(ahead);
  });

  it("fails when the clock cannot be written", async () => {
    const clock = new FactoryClock(() => {
      throw new Error("no room on the disk");
    });
    const wait = () => new Promise((done) => setTimeout(done, 20));
    await expect(advancing(wait, { clock, passes: async () => "1", sleep: async () => {} })).rejects.toThrow("no room on the disk");
  });
});

describe("the turns of several projects", () => {
  const answer = (passes: Record<string, number | null>) => ({
    projects: Object.entries(passes).map(([id, pass]) => ({ id, writer: "a", status: pass === null ? null : { holds: true, generation: 1, pass, foreign: [], ready: [], runs: [] } })),
  });

  it("a turn ends only when every project has a new pass", () => {
    const turn = turns();
    const first = turn(answer({ a: 10, b: 3 }));
    expect(turn(answer({ a: 10, b: 4 }))).toBe(first);
    expect(turn(answer({ a: 10, b: 9 }))).toBe(first);
    const second = turn(answer({ a: 11, b: 9 }));
    expect(second).not.toBe(first);
    expect(turn(answer({ a: 12, b: 9 }))).toBe(second);
  });

  it("there is no turn while a project has no status, or while there is no project", () => {
    const turn = turns();
    expect(turn(answer({ a: 1, b: null }))).toBeNull();
    expect(turn(answer({}))).toBeNull();
  });
});
