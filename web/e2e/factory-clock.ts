import type { FactoryOverview } from "../src/generated/rest";
import type { AnyRecord } from "../src/generated/wire";

export const STEP = 2;
export const PACE = 200;
export const PER_PASS = 10;
export const AT_MOST = 900;

export interface PassState {
  project: string;
  writer: string | null;
  holds: boolean;
  generation: number;
  pass: number;
  titles: string[];
  busy: string[];
}

function shadowReviews(records: AnyRecord[], project: string): string[] {
  return records.flatMap((record) => {
    if (record.kind !== "workspace" || record.deleted || record.body.project !== project) return [];
    return /^fac\/.+-s\d+$/.test(record.body.name) ? [`${record.body.name} shadow review`] : [];
  });
}

export function stateOf(answer: unknown, project: string, records: AnyRecord[] = []): PassState | null {
  const found = (answer as FactoryOverview).projects.find(({ id }) => id === project);
  if (!found?.status) return null;
  const { holds, generation, pass, foreign, ready, runs } = found.status;
  const working = runs.filter(({ step, holds_slot, holds_gate, relaunching }) => step !== "pr-open" || holds_slot || holds_gate || relaunching);
  const busy = [...ready.map(({ issue, reason }) => `${issue} ready: ${reason}`), ...working.map(({ run, step }) => `${run} ${step}`), ...shadowReviews(records, project)];
  return { project, writer: found.writer, holds, generation, pass, titles: foreign.map(({ title }) => title), busy };
}

export function turns() {
  let last: PassState[] = [];
  let turn = 0;
  return (answer: unknown): string | null => {
    const states = (answer as FactoryOverview).projects.map(({ id }) => stateOf(answer, id));
    if (states.length === 0 || !states.every((state) => state !== null)) return null;
    if (states.every(({ project, pass }) => last.find((at) => at.project === project)?.pass !== pass)) {
      last = states;
      turn += 1;
    }
    return String(turn);
  };
}

export class FactoryClock {
  ahead = 0;

  constructor(private readonly write: (text: string) => void) {}

  advance(seconds: number) {
    if (!Number.isInteger(seconds) || seconds < 1 || seconds > PER_PASS) throw new Error(`the clock goes 1 to ${PER_PASS} whole seconds at once, not ${seconds}`);
    this.write(String(this.ahead + seconds));
    this.ahead += seconds;
  }
}

interface Driving {
  clock: FactoryClock;
  passes: () => Promise<string | null>;
  sleep: (ms: number) => Promise<void>;
}

export async function advancing<T>(wait: () => Promise<T>, { clock, passes, sleep }: Driving): Promise<T> {
  let waiting = true;
  const drive = async () => {
    let seen: string | null = null;
    let sincePass = 0;
    for (let gone = 0; waiting && gone < AT_MOST; await sleep(PACE)) {
      const told = await passes().catch(() => null);
      if (!waiting || told === null) continue;
      if (told !== seen) sincePass = 0;
      seen = told;
      if (sincePass >= PER_PASS) continue;
      clock.advance(STEP);
      sincePass += STEP;
      gone += STEP;
    }
  };
  const driven = drive();
  const ended = Promise.allSettled([driven]);
  const result = await wait().finally(async () => {
    waiting = false;
    await ended;
  });
  await driven;
  return result;
}

interface Watching {
  project: string;
  within: number;
  read: (signal: AbortSignal) => Promise<PassState | null>;
  change: (title: string) => void;
  between?: () => void | Promise<void>;
  now: () => number;
  sleep: (ms: number) => Promise<void>;
}

let changes = 0;

export async function twoFurtherPasses({ project, within, read, change, between, now, sleep }: Watching): Promise<PassState> {
  const until = now() + within;
  let last: PassState | null = null;
  let failed = "";
  let before: PassState | null = null;
  let title = "";
  let proven = 0;
  const next = () => {
    title = `Another factory's work, change ${++changes}`;
    change(title);
  };

  while (now() < until) {
    let state: PassState | null = null;
    try {
      state = await read(AbortSignal.timeout(Math.ceil(until - now())));
      last = state ?? last;
      failed = state ? "" : "the project had no status";
    } catch (error) {
      failed = error instanceof Error ? error.message : String(error);
    }
    const counts = state !== null && state.project === project && state.holds && state.writer !== null;
    if (!state || !counts) {
      before = null;
    } else if (!before || state.writer !== before.writer || state.generation !== before.generation || state.pass < before.pass) {
      before = state;
      proven = 0;
      next();
    } else {
      if (proven < 2 && state.pass > before.pass && state.titles.includes(title)) {
        before = state;
        proven += 1;
        if (proven === 1) {
          await between?.();
          next();
        }
      }
      if (proven === 2 && state.busy.length === 0) return state;
    }
    await sleep(PACE);
  }
  const why = failed && `, and the last read failed: ${failed}`;
  throw new Error(`two further factory passes with no work left going on were not seen in ${within} ms: ${proven} read a new change, and the last state was ${JSON.stringify(last)}${why}`);
}
