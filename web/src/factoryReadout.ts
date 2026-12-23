import type { ActingAs, FactoryOverview, FactoryStatus, PoolLine, PoolMode, PoolState, SharedSettings } from "./api";
import { projectLine } from "./factory";

const pad = (n: number) => String(n).padStart(2, "0");

const POOL_STATES: readonly PoolState[] = ["free", "spent", "no_accounts", "unknown"];

export const poolState = (pool: PoolLine): PoolState => (POOL_STATES.includes(pool.state) ? pool.state : "unknown");

export function poolWords(state: PoolState, pool: PoolLine): string {
  if (state === "free") return "free";
  if (state === "spent") {
    const at = pool.horizon ? new Date(pool.horizon) : undefined;
    return at && !Number.isNaN(at.getTime()) ? `spent · capacity expected around ${pad(at.getHours())}:${pad(at.getMinutes())}` : "spent · capacity time unknown";
  }
  if (state === "no_accounts") return "no enabled accounts";
  return pool.reason ? `unknown (${pool.reason})` : "unknown";
}

export function poolSuffix(state: PoolState, mode: PoolMode): string {
  if (mode !== "defer_bulk") return " · not held back (Settings → Factory)";
  if (state === "spent" || state === "no_accounts") return " · issues without priority:high wait";
  if (state === "free") return "";
  return " · claims as usual";
}

export function poolLine(pool: PoolLine, mode: PoolMode): string {
  const state = poolState(pool);
  return `Model pool: ${poolWords(state, pool)}${poolSuffix(state, mode)}`;
}

export function credentialWords(credential: ActingAs | null | undefined): string {
  if (!credential) return "none";
  return credential.text ?? (credential.kind === "app" ? `app ${credential.slug}` : `login ${credential.login}`);
}

export const OWNER_IGNORED = "This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.";

export const hostOn = (settings: SharedSettings, id: string) => settings.project_host?.[id]?.on === true;

export const factoryWatched = (settings: SharedSettings, id: string) => settings.project_factory?.[id]?.on === true || hostOn(settings, id);

export function claimsPaused(settings: SharedSettings, id: string, own: { on: boolean; paused: boolean } | undefined): boolean {
  if (own?.on) return own.paused;
  return hostOn(settings, id) && settings.project_host?.[id]?.paused === true;
}

export function effectiveFactory(entry: FactoryOverview["projects"][number], settings: SharedSettings) {
  return { ...entry.factory, on: entry.factory.on || hostOn(settings, entry.id), paused: claimsPaused(settings, entry.id, entry.factory) };
}

export type Entry = FactoryOverview["projects"][number];

export type Standing = "attention" | "running" | "off";

export interface Shown {
  entry: Entry;
  status: FactoryStatus | undefined;
  factory: ReturnType<typeof effectiveFactory>;
  standing: Standing;
  facts: Readout;
}

export type Part = string | { code: string } | { machine: string };

export interface Todo {
  act: boolean;
  parts: Part[];
}

const act = (...parts: Part[]): Todo => ({ act: true, parts });
const wait = (...parts: Part[]): Todo => ({ act: false, parts });

export interface Problem {
  key: string;
  line?: string;
  list?: "to_remove" | "foreign";
  todo: Todo;
}

export interface Readout {
  problems: Problem[];
  routine: string[];
  todo: number;
}

function sharedPool(statuses: (FactoryStatus | undefined)[], mode: PoolMode): { line: string; pool: PoolLine } | undefined {
  const pools = statuses.flatMap((status) => (status?.pool ? [status.pool] : []));
  const lines = new Set(pools.map((pool) => poolLine(pool, mode)));
  if (pools.length < 2 || lines.size !== 1) return undefined;
  return { line: [...lines][0], pool: pools[0] };
}

function standing(on: boolean, status: FactoryStatus | undefined, poolShared: boolean): Standing {
  const leftovers = !!status && (status.owner_ignored || (status.to_remove ?? []).length > 0 || status.foreign.length > 0);
  if (!on) return leftovers ? "attention" : "off";
  if (!status || leftovers || !status.holds || status.idle) return "attention";
  if (status.credential?.kind !== "app") return "attention";
  if (!poolShared && status.pool && poolState(status.pool) !== "free") return "attention";
  return "running";
}

export const GITHUB_SPENT = " is spent until ";

function idleTodo(reason: string): Todo {
  if (reason.includes(GITHUB_SPENT)) return wait("Nothing to do: the factory starts again on its first pass after GitHub's limit resets.");
  return act("Fix what it names; the factory starts again on its next pass.");
}

export function poolTodo(state: PoolState, mode: PoolMode, fleet = false): Todo | undefined {
  if (state === "free") return undefined;
  if (state === "no_accounts") return act(`Enable an account on the gateway of ${fleet ? "each machine holding a lease" : "the machine holding the lease"}.`);
  if (state === "unknown") return wait("Nothing to do here: a gateway that cannot be read raises Gateway unhealthy.");
  if (mode === "defer_bulk") return wait("Nothing to do: issues without priority:high are claimed again once capacity returns.");
  return wait("Nothing to do; it frees up on its own. To hold back issues without priority:high meanwhile, set When the model pool is spent above.");
}

function leaseTodo(entry: Entry, status: FactoryStatus | undefined, first: boolean): Todo | undefined {
  if (!status) return wait("Wait for the factory's first pass. If this stays, check that a machine that coordinates is on.");
  if (status.holds) return first ? undefined : idleTodo(status.idle ?? "");
  const why = status.not_holding;
  if (why?.kind === "no_token") {
    const reporter = entry.status?.not_holding?.kind === "no_token" ? entry.writer : null;
    return act("Run ", { code: `foundryd secret set github:${why.login}` }, " on ", reporter ? { machine: reporter } : "the machine that coordinates", ".");
  }
  if (why?.kind === "held_by") return wait("Nothing to do here while ", { machine: why.machine }, " runs it. If its runs stall, check that it is on and can reach GitHub.");
  if (status.idle) return idleTodo(status.idle);
  return act("Check that a machine that coordinates is on and can reach GitHub.");
}

function credentialTodo(status: FactoryStatus | undefined): Todo | undefined {
  const credential = status?.credential;
  if (credential?.kind === "app") return undefined;
  if (credential?.kind === "login") return act(`Install the GitHub App on the repo so the factory acts as its bot, not as ${credential.login}.`);
  if (!status?.holds) return undefined;
  return act("Install the GitHub App on the repo, or store a token for one of the project's logins.");
}

function readout({ entry, status, factory }: Pick<Shown, "entry" | "status" | "factory">, mode: PoolMode, poolShared: boolean, name: (id: string) => string): Readout {
  const problems: Problem[] = [];
  const routine: string[] = [];
  const note = (line: string, todo: Todo | undefined) => (todo ? problems.push({ key: line, line, todo }) : routine.push(line));
  projectLine({ ...entry, factory }, status, name).forEach((line, i) => note(line, factory.on ? leaseTodo(entry, status, i === 0) : undefined));
  if (status?.owner_ignored) note(OWNER_IGNORED, act("Delete factory.owner from the repo's .dw/config.yml."));
  if (factory.on) note(`GitHub credential: ${credentialWords(status?.credential)}`, credentialTodo(status));
  if (!poolShared && status?.pool) note(poolLine(status.pool, mode), factory.on ? poolTodo(poolState(status.pool), mode) : undefined);
  if ((status?.to_remove ?? []).length > 0) problems.push({ key: "to_remove", list: "to_remove", todo: wait("Nothing to do: the factory tries to remove them again on each pass.") });
  if ((status?.foreign ?? []).length > 0) problems.push({ key: "foreign", list: "foreign", todo: act("Foundry leaves these alone: let whatever claimed each one finish, or move it out of its factory label.") });
  return { problems, routine, todo: problems.filter((p) => p.todo.act).length };
}

export interface Reading {
  shown: Shown[];
  pool: { line: string; todo: Todo | undefined } | undefined;
  mode: PoolMode;
}

export function readFactory(overview: FactoryOverview | undefined, live: Record<string, FactoryStatus> | undefined, settings: SharedSettings, name: (id: string) => string): Reading {
  const projects = overview?.projects ?? [];
  const mode = overview?.settings.pool ?? "ignore";
  const read = projects.map((entry) => ({ entry, status: live?.[entry.id] ?? entry.status ?? undefined, factory: effectiveFactory(entry, settings) }));
  const shared = sharedPool(
    read.filter(({ factory }) => factory.on).map(({ status }) => status),
    mode,
  );
  const shown = read.map(({ entry, status, factory }) => {
    const poolShared = !!shared && !!status?.pool && poolLine(status.pool, mode) === shared.line;
    return { entry, status, factory, standing: standing(factory.on, status, poolShared), facts: readout({ entry, status, factory }, mode, poolShared, name) };
  });
  return { shown, mode, pool: shared && { line: shared.line, todo: poolTodo(poolState(shared.pool), mode, true) } };
}

export function todoCount({ shown, pool }: Reading): number {
  return shown.reduce((sum, s) => sum + s.facts.todo, Number(pool?.todo?.act === true));
}
