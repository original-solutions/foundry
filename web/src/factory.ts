import { useQuery, useQueryClient } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useRef } from "react";
import { factoryOverview, type FactoryOverview, type FactorySettings, type FactoryStatus, type ProjectFactory } from "./api";
import { plural } from "./labels";

export const factoryKey = ["factory"] as const;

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

export const FactoryContext = createContext<Record<string, ProjectFactory> | undefined>(undefined);

export const FACTORY_OFF: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };

const keyOf = (f: ProjectFactory) => `${f.on}|${f.paused}|${(f.logins ?? [f.login]).join(",")}|${f.priority ?? "normal"}`;

export interface KeptAnswer {
  value: ProjectFactory;
  seen: string[];
}

export function keepAnswer(prior: KeptAnswer | undefined, value: ProjectFactory, sentFrom: ProjectFactory): KeptAnswer {
  return { value, seen: [...new Set([...(prior?.seen ?? []), ...(prior ? [keyOf(prior.value)] : []), keyOf(sentFrom)])] };
}

export function stillKept(kept: KeptAnswer, held: ProjectFactory): boolean {
  const key = keyOf(held);
  return key !== keyOf(kept.value) && kept.seen.includes(key);
}

export function useProjectFactory(): Record<string, ProjectFactory> | undefined {
  return useContext(FactoryContext);
}

export type NumericSetting = "poll_seconds" | "feedback_seconds" | "max_runs" | "max_gates";

export const SETTING_RANGES: Record<NumericSetting, { min: number; max: number }> = {
  poll_seconds: { min: 10, max: 60 },
  feedback_seconds: { min: 0, max: Number.MAX_SAFE_INTEGER },
  max_runs: { min: 0, max: 4294967295 },
  max_gates: { min: 0, max: 4294967295 },
};

export interface SettingRefusal {
  key: NumericSetting | "model" | "effort";
  rest: string;
}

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
export interface RunParts extends Repo {
  issue: number;
  attempt: number;
}

const count = /^(0|[1-9][0-9]*)$/;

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

export function issueUrl(of: Repo & { issue: number }): string {
  return `https://github.com/${of.owner}/${of.repo}/issues/${of.issue}`;
}

export function prNumber(url: string | null | undefined): number | undefined {
  const number = /\/pull\/(\d+)/.exec(url ?? "")?.[1];
  return number === undefined ? undefined : Number(number);
}

export function githubRepo(url: string): Repo | undefined {
  const match = /^https:\/\/(?:[^@/]*@)?github\.com\/([^/]+)\/([^/]+?)(?:\.git)?\/?$/.exec(url.trim());
  return match ? { owner: match[1], repo: match[2] } : undefined;
}

export function credentialText(status: FactoryStatus | undefined): string {
  const credential = status?.credential;
  if (!credential) return "none";
  return credential.kind === "app" ? `app ${credential.slug}` : `login ${credential.login}`;
}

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

export interface Tally {
  ready: number;
  building: number;
  held: number;
  finished: number;
}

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
