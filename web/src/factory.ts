import { useQuery, useQueryClient } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useRef } from "react";
import { factoryOverview, type FactoryOverview, type FactorySettings, type FactoryStatus, type ProjectFactory, type RunParts } from "./api";
import { plural } from "./labels";

/** The react-query key of the Factory view's overview. */
export const factoryKey = ["factory"] as const;

/**
 * The factory overview, read once and then again whenever `statuses` changes (a state message
 * resets it, and each status after is a new one) or the settings' `seq` does, so its writer and
 * settings follow the events socket and a failed read heals on the next one. Not read again on
 * mount: the first read is the query's own. Gives the query.
 */
export function useFactoryOverview(statuses: Record<string, FactoryStatus> | undefined, seq: number) {
  const client = useQueryClient();
  const query = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false });
  const seen = useRef({ statuses, seq });
  useEffect(() => {
    if (seen.current.statuses === statuses && seen.current.seq === seq) return;
    seen.current = { statuses, seq };
    void client.invalidateQueries({ queryKey: factoryKey });
  }, [client, statuses, seq]);
  return query;
}

/** Each project's factory setting as the settings last sent it; `undefined` where nothing provides it. */
export const FactoryContext = createContext<Record<string, ProjectFactory> | undefined>(undefined);

/** A project with no factory setting: off. */
export const FACTORY_OFF: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };

/** A project's factory setting as a key that does not depend on the order of a JSON object's fields. */
const keyOf = (f: ProjectFactory) => `${f.on}|${f.paused}|${(f.logins ?? [f.login]).join(",")}|${f.priority ?? "normal"}`;

/**
 * The daemon's answer to a project's last accepted save, shown until the settings catch up over the
 * events socket, and the keys of every setting they may pass through on their way to it: what they
 * held when each save of the chain was sent, and the answers before.
 */
export interface KeptAnswer {
  value: ProjectFactory;
  seen: string[];
}

/**
 * `value`, the answer to a save sent from `sentFrom`, kept after `prior`, the answer that was kept
 * when the save was sent, if any. What the settings hold when the answer arrives is not added: if
 * they moved to an answer of the chain, `prior` already has it; if they moved anywhere else, it was
 * a change made elsewhere, and without a version it cannot be told whether it came before this save
 * or after, so the answer gives way to it and the settings are shown.
 */
export function keepAnswer(prior: KeptAnswer | undefined, value: ProjectFactory, sentFrom: ProjectFactory): KeptAnswer {
  return { value, seen: [...new Set([...(prior?.seen ?? []), ...(prior ? [keyOf(prior.value)] : []), keyOf(sentFrom)])] };
}

/**
 * Whether `kept` still stands over `held`, what the settings hold for its project now. It is dropped
 * once they hold the answer, or a setting not seen on the way to it, so it cannot come back if they
 * go back. The Projects dialog, which saves each control at once, and Settings → Projects, which
 * saves a batch through its review bar, both take this rule as it is: two saves before the settings
 * catch up can happen in either, and the settings can then catch up to them one at a time.
 */
export function stillKept(kept: KeptAnswer, held: ProjectFactory): boolean {
  const key = keyOf(held);
  return key !== keyOf(kept.value) && kept.seen.includes(key);
}

/** Each project's factory setting by project id, or `undefined` when nothing provides it. */
export function useProjectFactory(): Record<string, ProjectFactory> | undefined {
  return useContext(FactoryContext);
}

/** The settings that are whole numbers. */
export type NumericSetting = "poll_seconds" | "feedback_seconds" | "max_runs" | "max_gates";

/** The whole numbers the daemon takes for each number setting: the poll's range is the spec's, the rest are as wide as the daemon's integers. */
export const SETTING_RANGES: Record<NumericSetting, { min: number; max: number }> = {
  poll_seconds: { min: 10, max: 60 },
  feedback_seconds: { min: 0, max: Number.MAX_SAFE_INTEGER },
  max_runs: { min: 0, max: 4294967295 },
  max_gates: { min: 0, max: 4294967295 },
};

/** A setting refused before it is sent, and what it has to be, for a form to say after the field's own name. */
export interface SettingRefusal {
  key: NumericSetting | "model" | "effort";
  rest: string;
}

/** The first thing wrong with `values`: the setting and what is allowed, or `null` when all is well. */
export function checkSettings(values: FactorySettings): SettingRefusal | null {
  for (const key of Object.keys(SETTING_RANGES) as NumericSetting[]) {
    const { min, max } = SETTING_RANGES[key];
    const value = values[key];
    if (!Number.isInteger(value) || value < min || value > max) return { key, rest: `must be a whole number from ${min} to ${max}` };
  }
  for (const key of ["model", "effort"] as const) {
    const value = values[key];
    if (value === "" || /\s/.test(value) || value.startsWith("-")) return { key, rest: `is one word that does not start with "-"` };
  }
  return null;
}

export interface Repo {
  owner: string;
  repo: string;
}

/** The parts of the run `item` names: those the daemon sent beside it, else, from a daemon built before it sent them, its id taken apart. */
export function runParts(item: { run?: string | null; parts?: RunParts }): RunParts | undefined {
  return item.parts ?? (item.run ? parseRun(item.run) : undefined);
}

const count = /^(0|[1-9][0-9]*)$/;

/** A run id from a daemon that sends no parts, `<owner>__<repo>__<issue>__<attempt>`, taken apart: the owner ends at the first `__`, the numbers are the last two fields. */
export function parseRun(id: string): RunParts | undefined {
  const first = id.indexOf("__");
  if (first < 0) return undefined;
  const owner = id.slice(0, first);
  const rest = id.slice(first + 2);
  const last = rest.lastIndexOf("__");
  if (last < 0) return undefined;
  const attempt = rest.slice(last + 2);
  const head = rest.slice(0, last);
  const middle = head.lastIndexOf("__");
  if (middle < 0) return undefined;
  const issue = head.slice(middle + 2);
  const repo = head.slice(0, middle);
  if (!owner || !repo || !count.test(issue) || !count.test(attempt)) return undefined;
  return { owner, repo, issue: Number(issue), attempt: Number(attempt) };
}

/** Where an issue of `owner/repo` lives on GitHub. */
export function issueUrl(of: Repo & { issue: number }): string {
  return `https://github.com/${of.owner}/${of.repo}/issues/${of.issue}`;
}

/** The number of the pull request `url` names (`…/pull/12`), if it names one. */
export function prNumber(url: string | null | undefined): number | undefined {
  const number = /\/pull\/(\d+)/.exec(url ?? "")?.[1];
  return number === undefined ? undefined : Number(number);
}

/** The GitHub owner and repo a project's repo URL names, when it is an https one; any user or hidden password is ignored. */
export function githubRepo(url: string): Repo | undefined {
  const match = /^https:\/\/(?:[^@/]*@)?github\.com\/([^/]+)\/([^/]+?)(?:\.git)?\/?$/.exec(url.trim());
  return match ? { owner: match[1], repo: match[2] } : undefined;
}

/** The credential a pass acted with as a person reads it, as `foundryd status` prints it: `app <slug>`, `login <login>`, or `none`. */
export function credentialText(status: FactoryStatus | undefined): string {
  const credential = status?.credential;
  if (!credential) return "none";
  return credential.kind === "app" ? `app ${credential.slug}` : `login ${credential.login}`;
}

/**
 * What a project's head says, a line each: off, no status yet, or what its holder is doing and why
 * it is idle. The holder is named only when the overview's own status for the project holds at the
 * same generation, since only then is its `writer` the machine that holds it. `name` gives a
 * machine's name from its id.
 */
export function projectLine(entry: FactoryOverview["projects"][number], status: FactoryStatus | undefined, name: (machine: string) => string): string[] {
  if (!entry.factory.on) return ["Factory off"];
  if (!status) return ["No status yet"];
  if (status.holds) {
    const known = entry.status?.holds && entry.status.generation === status.generation ? entry.writer : null;
    const lines = [`Holds the lease at generation ${status.generation}${known ? `, on ${name(known)}` : ""}`];
    if (status.idle) lines.push(`Idle: ${status.idle}`);
    return lines;
  }
  const why = status.not_holding;
  if (why?.kind === "no_token") return [`Idle: this coordinator holds no token for ${why.login}`];
  if (why?.kind === "held_by") return [`Idle here: ${name(why.machine)} holds the lease at generation ${why.generation}`];
  return [status.idle ? `Idle: ${status.idle}` : "Idle"];
}

/** How many issues stand at each station of the line: waiting to be claimed, being built, held up for a person, and finished. */
export interface Tally {
  ready: number;
  building: number;
  held: number;
  finished: number;
}

/** What `statuses` hold at each station, summed; a project with no status yet adds nothing. */
export function tally(statuses: (FactoryStatus | undefined)[]): Tally {
  const sum: Tally = { ready: 0, building: 0, held: 0, finished: 0 };
  for (const status of statuses) {
    if (!status) continue;
    sum.ready += status.ready.length;
    sum.building += status.runs.length;
    sum.held += status.held_up.length;
    sum.finished += status.finished.length;
  }
  return sum;
}

/** The fleet's factory settings as one line to read when the form is folded. */
export function settingsLine(s: FactorySettings): string {
  return [
    s.model,
    `${s.effort} effort`,
    `${plural(s.max_runs, "run")} at once`,
    `${plural(s.max_gates, "gate")} at once`,
    `looks every ${s.poll_seconds}s`,
    `feedback every ${s.feedback_seconds}s`,
  ].join(" · ");
}
