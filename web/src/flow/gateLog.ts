import type { RunEvent } from "../api";
import { ranLine } from "../councilVote";
import { COUNCIL_LENSES } from "../generated/limits";
import type { CouncilAbsent } from "../generated/wire";
import { plural } from "../labels";

export type GatePartKey = "suite" | "checks" | "criteria" | "review" | "council" | "ruling";

export type GatePartState = "running" | "passed" | "failed" | "again" | "stopped";

export interface GatePart {
  key: GatePartKey;
  state: GatePartState;
  from: number;
  to?: number;
  note?: string;
  url?: string;
}

export interface GateAttempt {
  n: number;
  head?: string;
  machine?: string;
  parts: GatePart[];
  queued?: { what: string; since: number };
  trouble?: { times: number; why: string };
  ended?: "failed" | "moved" | "ready";
  by?: string;
  at?: number;
}

const CHECK = "required check ";

const FAILED_PART: Record<string, GatePartKey[]> = { command: ["suite"], checks: ["checks"], receipt: ["criteria"], review: ["review", "council"] };

const CARRIED: GatePartKey[] = ["suite", "checks", "criteria"];

const REVIEWS: GatePartKey[] = ["review", "council"];

const page = (url: string | undefined) => (url?.startsWith("https://github.com/") ? url : undefined);

const comment = (prUrl: string | undefined, id: string | undefined) => (counted(id ?? "") === undefined ? undefined : page(prUrl && `${prUrl}#issuecomment-${id}`));

function seatsStarted(json: string): { seats: unknown; missing: CouncilAbsent[] } {
  const said = parsed(json);
  if (said === null || typeof said !== "object" || Array.isArray(said)) return { seats: said, missing: [] };
  const { seats, missing } = said as { seats?: unknown; missing?: CouncilAbsent[] };
  return { seats, missing: Array.isArray(missing) ? missing : [] };
}

const lensesOf = (seats: unknown): unknown[] | undefined => (Array.isArray(seats) && seats.length > 0 ? seats.map((seat) => seat?.lens) : undefined);

function allReady(json: string, started: unknown[] | undefined): boolean {
  const seats = (parsed(json) as { seats?: unknown } | null | undefined)?.seats;
  const lenses = lensesOf(seats);
  if (lenses === undefined || !(seats as ({ ready?: unknown } | null)[]).every((seat) => seat?.ready === true)) return false;
  if (started === undefined) return lenses.length === COUNCIL_LENSES && new Set(lenses).size === COUNCIL_LENSES;
  return lenses.length === started.length && lenses.every((lens, i) => lens === started[i]);
}

const counted = (text: string): number | undefined => (/^\d+$/.test(text) ? Number(text) : undefined);

function parsed(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

interface Council {
  attempt: GateAttempt;
  head: string;
  review: string;
  seats?: unknown[];
  ran?: string;
  ready: boolean;
}

class Log {
  attempts: GateAttempt[] = [];
  readonly prUrl: string | undefined;
  councils: Council[] = [];
  rulings = new Map<number, GateAttempt>();
  private placed = new Map<number, { attempt: GateAttempt; key?: GatePartKey }>();

  constructor(prUrl: string | undefined) {
    this.prUrl = prUrl;
  }

  council(is: (one: Council) => boolean): Council | undefined {
    return this.councils.filter(is).at(-1);
  }

  attempt(n: number): GateAttempt {
    const known = this.attempts.find((one) => one.n === n);
    if (known) return known;
    const made: GateAttempt = { n, parts: [] };
    this.attempts.push(made);
    return made;
  }

  start(attempt: GateAttempt, key: GatePartKey, ms: number, extra: { k?: number; note?: string } = {}) {
    delete attempt.queued;
    delete attempt.trouble;
    const part: GatePart = { key, state: "running", from: ms, ...(extra.note !== undefined && { note: extra.note }) };
    const at = attempt.parts.findIndex((one) => one.key === key);
    if (at < 0) attempt.parts.push(part);
    else attempt.parts[at] = part;
    if (extra.k !== undefined) this.placed.set(extra.k, { attempt, key });
  }

  place(n: number, k: number, key: GatePartKey, head: string, machine: string, ms: number, note?: string) {
    const attempt = this.attempt(n);
    attempt.head = head;
    attempt.machine = machine;
    this.start(attempt, key, ms, { k, note });
  }

  of(k: number) {
    return this.placed.get(k);
  }

  settle(attempt: GateAttempt | undefined, key: GatePartKey, state: GatePartState, ms: number, extra: { note?: string; url?: string } = {}) {
    const part = attempt?.parts.find((one) => one.key === key);
    if (part === undefined) return;
    if (part.state === "running" || part.state === "again") part.to = ms;
    part.state = state;
    if (extra.note !== undefined) part.note = extra.note;
    if (extra.url !== undefined) part.url = extra.url;
  }

  end(n: number, ended: GateAttempt["ended"], ms: number, by?: string) {
    const attempt = this.attempt(n);
    const failed = attempt.parts.find((part) => part.state === "failed") ? [] : (FAILED_PART[by ?? ""] ?? []);
    for (const key of failed) this.settle(attempt, key, "failed", ms);
    for (const part of attempt.parts) if (part.state === "running" || part.state === "again") this.settle(attempt, part.key, ended === "ready" ? "passed" : "stopped", ms);
    delete attempt.queued;
    delete attempt.trouble;
    attempt.ended = ended;
    attempt.at = ms;
    if (by !== undefined) attempt.by = by;
  }
}

type Read = (log: Log, words: string[], ms: number) => void;

const waitOver: Read = (log) => {
  delete log.attempts.at(-1)?.queued;
};

const numbered = (count: number, read: (log: Log, numbers: number[], words: string[], ms: number) => void): Read => (log, words, ms) => {
  const numbers = words.slice(0, count).map(counted);
  if (numbers.length < count || numbers.some((n) => n === undefined)) return;
  read(log, numbers as number[], words.slice(count), ms);
};

const couldNotRun: Read = numbered(3, (log, [n, k, times], [, ...why], ms) => {
  const attempt = log.attempt(n);
  const key = log.of(k)?.key;
  if (key !== undefined) log.settle(attempt, key, "again", ms);
  attempt.trouble = { times, why: why.join(" ") };
});

const reviewed: Read = numbered(2, (log, [n, k], [head, machine], ms) => log.place(n, k, "review", head, machine, ms));

const moved: Read = numbered(1, (log, [n], _words, ms) => log.end(n, "moved", ms));

const receipt = (state: GatePartState): Read => numbered(1, (log, [k], _words, ms) => log.settle(log.of(k)?.attempt, "criteria", state, ms));

const reviewAs = (state: GatePartState): Read =>
  numbered(1, (log, [k], _words, ms) => {
    const at = log.of(k);
    const part = at?.attempt.parts.find((one) => one.key === at.key);
    if (at?.key !== undefined && part?.state === "running") log.settle(at.attempt, at.key, state, ms);
  });

const READS: Record<string, Read> = {
  "gate-queued": numbered(1, (log, [n], [what], ms) => {
    log.attempt(n).queued = { what, since: ms };
  }),
  "gate-requested": numbered(2, (log, [n, k], [head, , machine], ms) => log.place(n, k, "suite", head, machine, ms)),
  "gate-ended": numbered(1, (log, [k], [code], ms) => {
    const at = log.of(k);
    if (at?.key === "suite") log.settle(at.attempt, "suite", code === "0" ? "passed" : "failed", ms);
  }),
  "gate-session-requested": numbered(2, (log, [n, k], [head, , machine, ...json], ms) => {
    const criteria = parsed(json.join(" "));
    log.place(n, k, "criteria", head, machine, ms, Array.isArray(criteria) && criteria.length > 0 ? (criteria.length === 1 ? "1 criterion" : `${criteria.length} criteria`) : undefined);
  }),
  "gate-session-retried": numbered(3, (log, [n, , times], why, ms) => {
    const attempt = log.attempt(n);
    log.settle(attempt, "criteria", "again", ms);
    attempt.trouble = { times, why: why.join(" ") };
  }),
  "gate-session-started": numbered(1, (log, [k], _words, ms) => {
    const at = log.of(k);
    const part = at?.attempt.parts.find((one) => one.key === "criteria");
    if (at && part?.state === "again") log.start(at.attempt, "criteria", ms, { k, note: part.note });
  }),
  "gate-receipt-passed": receipt("passed"),
  "gate-receipt-failed": receipt("failed"),
  "ci-waiting": numbered(1, (log, [n], [head], ms) => {
    const attempt = log.attempt(n);
    attempt.head = head;
    log.start(attempt, "checks", ms);
  }),
  "checks-waiting": (log, _words, ms) => {
    const attempt = log.attempts.at(-1);
    if (attempt && !attempt.parts.some(({ key }) => key === "checks")) log.start(attempt, "checks", ms);
  },
  "gate-passed": (log, _words, ms) => {
    const attempt = log.attempts.at(-1);
    for (const key of ["suite", "checks"] as const) if (attempt?.parts.some((part) => part.key === key && part.state === "running")) log.settle(attempt, key, "passed", ms);
  },
  "gate-failing": numbered(1, (log, [n], [by], ms) => log.end(n, "failed", ms, by)),
  "gate-head-moved": moved,
  "gate-moved-while-pending": moved,
  "gate-could-not-run": couldNotRun,
  "review-could-not-run": couldNotRun,
  "gate-ready-marked": numbered(1, (log, [n], _words, ms) => log.end(n, "ready", ms)),
  "review-requested": reviewed,
  "review-session-requested": reviewed,
  "review-saved": numbered(1, (log, [k], [status, , score, , blockers, actions, , posted], ms) => {
    const open = [[Number(blockers), "blocker"] as const, [Number(actions), "action"] as const].filter(([n]) => n > 0).map(([n, one]) => plural(n, one));
    log.settle(log.of(k)?.attempt, "review", status === "done" ? "passed" : "failed", ms, { note: [`${score}/5`, open.join(", ")].filter(Boolean).join(" · "), url: page(posted) });
  }),
  "review-passed": reviewAs("passed"),
  "review-dropped": reviewAs("stopped"),
  "review-carried": numbered(1, (log, [n], [from], ms) => {
    const had = REVIEWS.filter((key) => log.attempts.some((one) => one.parts.some((part) => part.key === key)));
    const attempt = log.attempt(n);
    for (const key of had.length > 0 ? had : REVIEWS.slice(0, 1)) {
      log.start(attempt, key, ms, { note: `carried from ${from.slice(0, 7)}` });
      log.settle(attempt, key, "passed", ms);
    }
  }),
  "council-requested": numbered(2, (log, [n, k], [head, machine, , review], ms) => {
    log.place(n, k, "council", head, machine, ms);
    log.councils.push({ attempt: log.attempt(n), head, review, ready: false });
  }),
  "council-seats": (log, [kind, k, ...json]) => {
    const attempt = kind === "review" ? log.of(counted(k ?? "") ?? -1)?.attempt : undefined;
    const council = attempt && log.council((one) => one.attempt === attempt);
    if (!council) return;
    const { seats, missing } = seatsStarted(json.join(" "));
    council.seats = lensesOf(seats);
    council.ran = ranLine(council.seats?.length ?? 0, missing, "seats");
    const part = attempt.parts.find(({ key }) => key === "council");
    if (part) part.note = council.ran;
  },
  "council-ended": numbered(1, (log, [k], json, ms) => {
    const attempt = log.of(k)?.attempt;
    const council = log.council((one) => one.attempt === attempt);
    if (council === undefined) return;
    council.ready = allReady(json.join(" "), council.seats);
    if (!council.ready) log.settle(attempt, "council", "failed", ms);
  }),
  "council-saved": (log, [, kind, review, head, , ...json], ms) => {
    const council = kind === "review" ? log.council((one) => one.review === review && one.head === head) : undefined;
    const open = (parsed(json.join(" ")) as { open?: unknown } | null | undefined)?.open;
    if (council === undefined || !Array.isArray(open)) return;
    log.settle(council.attempt, "council", council.ready && open.length === 0 ? "passed" : "failed", ms, open.length > 0 ? { note: [plural(open.length, "finding"), council.ran].filter(Boolean).join(" · ") } : {});
  },
  "council-posted": numbered(1, (log, [k], [id]) => {
    const part = log.of(k)?.attempt.parts.find((one) => one.key === "council");
    const url = comment(log.prUrl, id);
    if (part && url) part.url = url;
  }),
  "ruling-requested": numbered(1, (log, [k], [, , ids], ms) => {
    const attempt = log.attempts.at(-1);
    if (attempt === undefined) return;
    log.rulings.set(k, attempt);
    log.start(attempt, "ruling", ms, { note: ids ? plural(ids.split(",").length, "finding") : undefined });
  }),
  "ruling-gate-requested": numbered(2, (log, [n], [head, machine, from]) => {
    const carried = log.attempts.find((one) => one.n === counted(from ?? ""))?.parts ?? [];
    const attempt = log.attempt(n);
    delete attempt.queued;
    delete attempt.trouble;
    attempt.head = head;
    attempt.machine = machine;
    attempt.parts = carried.filter(({ key, state }) => CARRIED.includes(key) && state === "passed").map((part) => ({ ...part }));
  }),
  "ruling-secret-waiting": waitOver,
  "turn-read": waitOver,
  "ruling-saved": numbered(1, (log, [k], _words, ms) => log.settle(log.rulings.get(k), "ruling", "passed", ms)),
};

export const STEP_NAMES = Object.keys(READS);

function command(log: Log, data: Record<string, unknown>, ms: number) {
  const { attempt: n, command, exit_code: code } = data;
  if (typeof n !== "number" || typeof command !== "string" || !command.startsWith(CHECK)) return;
  const attempt = log.attempts.find((one) => one.n === n);
  const part = attempt?.parts.find((one) => one.key === "checks");
  if (!attempt || !part) return;
  const name = command.slice(CHECK.length);
  if (code !== 0) log.settle(attempt, "checks", "failed", ms, { note: part.state === "failed" ? `${part.note?.replace(/ failed$/, "")}, ${name} failed` : `${name} failed` });
  else if (part.state !== "failed") log.settle(attempt, "checks", "passed", ms, { note: part.state === "passed" && part.note ? `${part.note}, ${name}` : name });
}

export function gateLog(events: RunEvent[], prUrl?: string): GateAttempt[] {
  const log = new Log(prUrl);
  for (const { event, data, ms } of events) {
    if (event === "gate_command") command(log, data, ms);
    if (event !== "step_changed" || typeof data.step !== "string") continue;
    const [name, ...words] = data.step.split(" ");
    if (Object.hasOwn(READS, name)) READS[name](log, words, ms);
  }
  return log.attempts;
}

export function leftOf(log: GateAttempt[]): GatePartKey[] {
  const now = log.at(-1);
  if (now === undefined || now.ended !== undefined) return [];
  const had = new Set(log.slice(0, -1).flatMap((attempt) => attempt.parts.map(({ key }) => key)));
  had.delete("ruling");
  return [...had].filter((key) => !now.parts.some((part) => part.key === key));
}
