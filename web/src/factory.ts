import { useQuery, useQueryClient } from "@tanstack/react-query";
import { createContext, useContext, useEffect, useRef } from "react";
import { factoryOverview, type FactoryOverview, type FactorySettings, type FactoryStatus, type FactoryWaiting, type IssueKey, type ProjectFactory, type RunParts, type Workspace } from "./api";
import type { GateSession } from "./generated/wire";
import { plural } from "./labels";
import { localTimes } from "./localTimes";
import { RETRY_EVERY } from "./poll";

export const factoryKey = ["factory"] as const;

export function useFactoryOverview(statuses: Record<string, FactoryStatus> | undefined, seq: number) {
  const client = useQueryClient();
  const query = useQuery({ queryKey: factoryKey, queryFn: factoryOverview, retry: false, refetchInterval: (q) => (q.state.status === "error" ? RETRY_EVERY : false) });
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

const keyOf = (f: ProjectFactory) => `${f.on}|${f.paused}|${(f.logins ?? [f.login]).join(",")}|${f.priority ?? "normal"}|${f.director ?? ""}|${f.merge_queue ?? "off"}|${f.release_manager ?? true}|${[...(f.machines ?? [])].sort().join(",")}|${f.model ?? ""}|${f.effort ?? ""}|${f.council_gate ?? ""}|${f.follows?.login === true},${f.follows?.on === true},${f.follows?.priority === true}`;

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

export interface Repo {
  owner: string;
  repo: string;
}

export function runParts(item: { run?: string | null; parts?: RunParts }): RunParts | undefined {
  return item.parts ?? (item.run ? parseRun(item.run) : undefined);
}

const COUNT = "0|[1-9][0-9]*";
const KEY = `(?:[A-Z][A-Z0-9]{0,9}-)?(?:${COUNT})`;

const count = new RegExp(`^(${COUNT})$`);
const wholeKey = new RegExp(`^${KEY}$`);

export function readIssue(text: string): IssueKey | undefined {
  if (!wholeKey.test(text)) return undefined;
  return count.test(text) ? Number(text) : text;
}

export const issueShown = (issue: IssueKey): string => (typeof issue === "number" ? `#${issue}` : issue);

export const inRepo = (repo: string | null | undefined, issue: IssueKey): string => (repo ? `${repo}${typeof issue === "number" ? "" : " "}${issueShown(issue)}` : issueShown(issue));

function keyParts(issue: IssueKey): [string, number] {
  if (typeof issue === "number") return ["", issue];
  const dash = issue.indexOf("-");
  return [issue.slice(0, dash), Number(issue.slice(dash + 1))];
}

export function byIssue(a: IssueKey, b: IssueKey): number {
  const [left, first] = keyParts(a);
  const [right, second] = keyParts(b);
  if (left !== right) return left < right ? -1 : 1;
  return first - second;
}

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
  const issue = readIssue(head.slice(middle + 2));
  const repo = head.slice(0, middle);
  if (!owner || !repo || issue === undefined || !count.test(attempt)) return undefined;
  return { owner, repo, issue, attempt: Number(attempt) };
}

export function runWorkspace(run: { issue: IssueKey; attempt: number }): string {
  return `fac/${run.issue}-${run.attempt}`;
}

const RUN_NAME = new RegExp(`^fac/(${KEY})-`);

const T3_BRANCH = /^t3\/(\d+)/;

export function branchIssue(branch: string): IssueKey | undefined {
  const t3 = T3_BRANCH.exec(branch)?.[1];
  if (t3 !== undefined) return Number(t3);
  const run = RUN_NAME.exec(branch)?.[1];
  return run === undefined ? undefined : readIssue(run);
}

export function namesRun(name: string): boolean {
  return RUN_NAME.test(name);
}

const RELEASE_MANAGER_WORKSPACE = "fac/release-manager";

export function workspaceName({ name, branch }: Pick<Workspace, "name" | "branch">): string {
  return name === RELEASE_MANAGER_WORKSPACE && branch === "" ? "Release Manager" : name;
}

const GATE_WORKSPACE = new RegExp(`^(fac/${KEY}-\\d+)-g(\\d+)$`);

export function gateWorkspace(name: string): { run: string; gate: number } | undefined {
  const parts = GATE_WORKSPACE.exec(name);
  return parts ? { run: parts[1], gate: Number(parts[2]) } : undefined;
}

const MADE_AGAIN = new RegExp(`^gate (#\\d+|${KEY}) · \\d+-\\d+$`);

export const gateMadeAgain = (name: string): boolean => MADE_AGAIN.test(name);

export function gateShown({ run, part }: GateSession): string {
  const of = parseRun(run);
  return `gate ${of ? issueShown(of.issue) : run}${part === "unknown" ? "" : ` · ${part}`}`;
}

const SHADOW_WORKSPACE = new RegExp(`^(fac/(${KEY})-\\d+)-s(\\d+)$`);

export function shadowWorkspace(name: string): { run: string; issue: IssueKey; shadow: number } | undefined {
  const parts = SHADOW_WORKSPACE.exec(name);
  const issue = parts ? readIssue(parts[2]) : undefined;
  return parts && issue !== undefined ? { run: parts[1], issue, shadow: Number(parts[3]) } : undefined;
}

export function issueUrl(of: Repo & { issue: number }): string;
export function issueUrl(of: Repo & { issue: IssueKey }): string | undefined;
export function issueUrl(of: Repo & { issue: IssueKey }): string | undefined {
  if (typeof of.issue !== "number") return undefined;
  return `https://github.com/${of.owner}/${of.repo}/issues/${of.issue}`;
}

export function issueNumber(url: string | null | undefined): number | undefined {
  const number = /^https:\/\/github\.com\/[^/]+\/[^/]+\/issues\/(\d+)$/.exec(url ?? "")?.[1];
  return number === undefined ? undefined : Number(number);
}

export function prNumber(url: string | null | undefined): number | undefined {
  const number = /\/pull\/(\d+)/.exec(url ?? "")?.[1];
  return number === undefined ? undefined : Number(number);
}

export function leaseHolder(entry: FactoryOverview["projects"][number], status: FactoryStatus): string | null {
  return status.holds && entry.status?.holds && entry.status.generation === status.generation ? entry.writer : null;
}

export const IDLE_LEAD = "Idle: ";

export function projectLine(entry: FactoryOverview["projects"][number], status: FactoryStatus | undefined, name: (machine: string) => string): string[] {
  if (!entry.factory.on) return ["Factory off"];
  if (!status) return ["No status yet"];
  if (status.holds) {
    const known = leaseHolder(entry, status);
    const lines = [`Holds the lease at generation ${status.generation}${known ? `, on ${name(known)}` : ""}`];
    if (status.idle) lines.push(`${IDLE_LEAD}${localTimes(status.idle)}`);
    return lines;
  }
  const why = status.not_holding;
  if (why?.kind === "no_token") return [`${IDLE_LEAD}this coordinator holds no token for ${why.login}`];
  if (why?.kind === "held_by") return [`Idle here: ${name(why.machine)} holds the lease at generation ${why.generation}`];
  return [status.idle ? `${IDLE_LEAD}${localTimes(status.idle)}` : "Idle"];
}

export interface Tally {
  ready: number;
  building: number;
  review: number;
  held: number;
  finished: number;
}

export const PR_OPEN = "pr-open";

export const inReview = (run: { step?: string }): boolean => run.step === PR_OPEN;

export const atBuildingStep = (run: { step?: string }): boolean => run.step === "building";

export type StepStage = "triage" | "building" | "gate" | "review";

export function stepStage(run: { step?: string; gating?: boolean; gate?: boolean }): StepStage | undefined {
  if (run.gate) return "gate";
  if (inReview(run)) return "review";
  if (atBuildingStep(run)) return run.gating ? "gate" : "building";
  return run.step === "claimed" || run.step === "triage" ? "triage" : undefined;
}

export const buildingNow = (run: { step?: string; gating?: boolean; gate?: boolean } | undefined): boolean => run !== undefined && stepStage(run) === "building";

export function upNext(status: FactoryStatus): FactoryWaiting[] {
  const taken = new Set([...status.runs, ...status.held_up].flatMap((run) => runParts(run)?.issue ?? []));
  return status.ready.filter((entry) => !taken.has(entry.issue));
}

export const readyBlocked = (entry: FactoryWaiting): boolean => entry.blockers_read !== false && (entry.blocked_by?.length ?? 0) > 0;

export function tally(statuses: (FactoryStatus | undefined)[]): Tally {
  const sum: Tally = { ready: 0, building: 0, review: 0, held: 0, finished: 0 };
  for (const status of statuses) {
    if (!status) continue;
    sum.ready += status.ready.length;
    const review = status.runs.filter(inReview).length;
    sum.building += status.runs.length - review;
    sum.review += review;
    sum.held += status.held_up.length;
    sum.finished += status.finished.length;
  }
  return sum;
}

export function settingsLine(s: FactorySettings): string {
  const { model, effort } = s.codex ?? s;
  return [model, effort, plural(s.max_runs, "run"), plural(s.max_gates, "gate")].join(" · ");
}
