import type { ActingAs, FactoryOverview, FactoryStatus, IssueKey, PoolLine, PoolMode, PoolState, SharedSettings } from "./api";
import { type CardKind, cardKey, claimCard } from "./cards";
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
  const host = settings.project_host?.[entry.id];
  const logins = !entry.factory.on && host?.on ? [host.login] : entry.factory.logins;
  return { ...entry.factory, logins, on: entry.factory.on || hostOn(settings, entry.id), paused: claimsPaused(settings, entry.id, entry.factory) };
}

export type Entry = FactoryOverview["projects"][number];

export type Standing = "attention" | "running" | "off" | "dismissed";

export interface Shown {
  entry: Entry;
  status: FactoryStatus | undefined;
  factory: ReturnType<typeof effectiveFactory>;
  standing: Standing;
  facts: Readout;
}

export type Part = string | { code: string } | { machine: string } | { link: string; href: string };

export interface Todo {
  act: boolean;
  parts: Part[];
}

const act = (...parts: Part[]): Todo => ({ act: true, parts });
const wait = (...parts: Part[]): Todo => ({ act: false, parts });

export interface Problem {
  key: string;
  cards: string[];
  line?: string;
  list?: "to_remove" | "foreign";
  claims?: FactoryStatus["foreign"];
  createConfig?: true;
  todo: Todo;
}

export interface Readout {
  problems: Problem[];
  dismissed: Problem[];
  routine: string[];
  todo: number;
}

function sharedPool(statuses: (FactoryStatus | undefined)[], mode: PoolMode): { line: string; pool: PoolLine } | undefined {
  const pools = statuses.flatMap((status) => (status?.pool ? [status.pool] : []));
  const lines = new Set(pools.map((pool) => poolLine(pool, mode)));
  if (pools.length < 2 || lines.size !== 1) return undefined;
  return { line: [...lines][0], pool: pools[0] };
}

function standing(on: boolean, status: FactoryStatus | undefined, facts: Readout): Standing {
  if (facts.problems.length > 0) return "attention";
  if (!on) return "off";
  return status?.holds && !status.idle ? "running" : "dismissed";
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

export const appInstallUrl = (slug: string) => `https://github.com/apps/${encodeURIComponent(slug)}/installations/new`;

export const needsActionOnProject = (entry: { id: string }, problem: Problem): boolean => !!problem.line && problem.todo.act && !problem.cards.includes(cardKey("credential_login", entry.id));

export const stopsFactory = (entry: { id: string }, problem: Problem): boolean => needsActionOnProject(entry, problem) && !problem.cards.includes(cardKey("owner_ignored", entry.id));

export const stoppedCount = ({ shown }: Reading): number => shown.filter(({ entry, facts }) => facts.problems.some((problem) => stopsFactory(entry, problem))).length;

function credentialTodo(status: FactoryStatus | undefined): Todo | undefined {
  const credential = status?.credential;
  if (credential?.kind === "app") return undefined;
  if (credential?.kind === "login") {
    if (status?.app_to_install) return act({ link: "Install the GitHub App", href: appInstallUrl(status.app_to_install) }, ` on the repo so the factory acts as its bot, not as ${credential.login}.`);
    return act(`To act as a bot, not as ${credential.login}, store the GitHub App of the repo's owner on the machine that coordinates with `, { code: "foundryd secret set github-app:<owner>" }, ". If it is already stored, Foundry could not check it: see that GitHub answers and accepts its key.");
  }
  if (!status?.holds) return undefined;
  return act("Install the GitHub App on the repo, or store a token for one of the project's logins.");
}

function leaseKind(status: FactoryStatus | undefined): CardKind {
  if (!status) return "no_status";
  return !status.holds && status.not_holding?.kind === "held_by" ? "lease_elsewhere" : "factory_idle";
}

function readout({ entry, status, factory }: Pick<Shown, "entry" | "status" | "factory">, mode: PoolMode, poolShared: boolean, gone: ReadonlySet<string>, name: (id: string) => string): Readout {
  const found: Problem[] = [];
  const routine: string[] = [];
  const cardOf = (kind: CardKind) => cardKey(kind, entry.id);
  const note = (kind: CardKind, line: string, todo: Todo | undefined) => (todo ? found.push({ key: line, cards: [cardOf(kind)], line, todo }) : routine.push(line));
  projectLine({ ...entry, factory }, status, name).forEach((line, i) => note(leaseKind(status), line, factory.on ? leaseTodo(entry, status, i === 0) : undefined));
  const idle = found.at(-1);
  if (idle && factory.on && status?.holds && status.idle && status.config_missing) idle.createConfig = true;
  if (status?.owner_ignored) note("owner_ignored", OWNER_IGNORED, act("Delete factory.owner from the repo's .dw/config.yml."));
  if (factory.on) note(status?.credential?.kind === "login" ? "credential_login" : "credential_missing", `GitHub credential: ${credentialWords(status?.credential)}`, credentialTodo(status));
  if (!poolShared && status?.pool) note(`pool_${poolState(status.pool)}`, poolLine(status.pool, mode), factory.on ? poolTodo(poolState(status.pool), mode) : undefined);
  if ((status?.to_remove ?? []).length > 0) found.push({ key: "to_remove", cards: [cardOf("workspaces_to_remove")], list: "to_remove", todo: wait("Nothing to do: the factory tries to remove them again on each pass.") });
  const claimed = (claim: { issue: IssueKey }) => claimCard(entry.id, claim.issue);
  for (const hidden of [false, true]) {
    const claims = (status?.foreign ?? []).filter((claim) => gone.has(claimed(claim)) === hidden);
    if (claims.length > 0) found.push({ key: "foreign", cards: claims.map(claimed), list: "foreign", claims, todo: act("Foundry leaves these alone: let whatever claimed each one finish, or move it out of its factory label.") });
  }
  const isGone = (problem: Problem) => problem.cards.every((card) => gone.has(card));
  const problems = found.filter((problem) => !isGone(problem));
  return { problems, dismissed: found.filter(isGone), routine, todo: problems.filter((p) => p.todo.act).length };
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
  const gone = new Set(settings.dismissed);
  const shown = read.map(({ entry, status, factory }) => {
    const poolShared = !!shared && !!status?.pool && poolLine(status.pool, mode) === shared.line;
    const facts = readout({ entry, status, factory }, mode, poolShared, gone, name);
    return { entry, status, factory, standing: standing(factory.on, status, facts), facts };
  });
  return { shown, mode, pool: shared && { line: shared.line, todo: poolTodo(poolState(shared.pool), mode, true) } };
}

export function todoCount({ shown, pool }: Reading): number {
  return shown.reduce((sum, s) => sum + s.facts.todo, Number(pool?.todo?.act === true));
}
