import { Link } from "@tanstack/react-router";
import { type ReactNode, useRef } from "react";
import { type ActingAs, type AnyRecord, type FactoryOverview, type FactoryStatus, type PoolLine, type PoolMode, type PoolState, type SharedSettings, type ToRemove as ToRemoveItem } from "./api";
import { leaseHolder, projectLine } from "./factory";
import { liveMachines, machineName, type FleetState, type LiveMachine, type MachineView } from "./fleet";
import { useTelemetry } from "./FleetView";
import { projectSpot, readProject, useLanding } from "./landing";
import { Section } from "./SettingsRow";

export function List({ label, children, quiet = false, cards = false, level = 3 }: { label: string; children: ReactNode; quiet?: boolean; cards?: boolean; level?: 3 | 4 | 5 | 6 }) {
  const Heading = `h${level}` as const;
  return (
    <div className="mt-2 first:mt-0">
      <Heading className={quiet ? "sr-only" : "text-[0.6875rem] font-medium uppercase tracking-wide text-neutral-500"}>{label}</Heading>
      <ul aria-label={label} className={`mt-1 space-y-1.5 text-sm text-neutral-300 ${cards ? "[&>li]:rounded-md [&>li]:border [&>li]:border-neutral-800 [&>li]:bg-neutral-950 [&>li]:px-2 [&>li]:py-1.5" : ""}`}>
        {children}
      </ul>
    </div>
  );
}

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

export function PoolStatus({ pool, mode }: { pool: PoolLine; mode: PoolMode }) {
  return <p className="mt-2 text-sm text-neutral-300">{poolLine(pool, mode)}</p>;
}

export function credentialWords(credential: ActingAs | null | undefined): string {
  if (!credential) return "none";
  return credential.text ?? (credential.kind === "app" ? `app ${credential.slug}` : `login ${credential.login}`);
}

export function ToRemove({ items, level }: { items: ToRemoveItem[]; level?: 3 | 6 }) {
  if (items.length === 0) return null;
  return (
    <div className="mt-3">
      <List label="Workspaces still to be removed" level={level}>
        {items.map((w) => (
          <li key={`${w.run}:${w.name}`} className="font-mono text-xs">
            {w.name}
          </li>
        ))}
      </List>
    </div>
  );
}

export const OWNER_IGNORED = "This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.";

interface Refusal {
  key: string;
  line: string;
}

function refusals(live: LiveMachine[], records: AnyRecord[], name: (id: string) => string): Refusal[] {
  const workspaceName = (owner: string, id: string) => {
    const found = records.find((r) => r.kind === "workspace" && !r.deleted && r.owner === owner && r.body.id === id);
    return found?.kind === "workspace" ? found.body.name : id;
  };
  return live.flatMap((machine) =>
    (machine.sample?.archive_refused ?? []).map((refused) => ({
      key: `${machine.id}:${refused.workspace}`,
      line: `${workspaceName(machine.id, refused.workspace)} on ${name(machine.id)}: ${refused.reason}`,
    })),
  );
}

export const hostOn = (settings: SharedSettings, id: string) => settings.project_host?.[id]?.on === true;

export function claimsPaused(settings: SharedSettings, id: string, own: { on: boolean; paused: boolean } | undefined): boolean {
  if (own?.on) return own.paused;
  return hostOn(settings, id) && settings.project_host?.[id]?.paused === true;
}

export function effectiveFactory(entry: FactoryOverview["projects"][number], settings: SharedSettings) {
  return { ...entry.factory, on: entry.factory.on || hostOn(settings, entry.id), paused: claimsPaused(settings, entry.id, entry.factory) };
}

type Entry = FactoryOverview["projects"][number];

type Standing = "attention" | "running" | "off";

interface Shown {
  entry: Entry;
  status: FactoryStatus | undefined;
  factory: ReturnType<typeof effectiveFactory>;
  standing: Standing;
  facts: Readout;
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

type Part = string | { code: string } | { machine: string };

interface Todo {
  act: boolean;
  parts: Part[];
}

const act = (...parts: Part[]): Todo => ({ act: true, parts });
const wait = (...parts: Part[]): Todo => ({ act: false, parts });

interface Problem {
  key: string;
  line?: string;
  list?: "to_remove" | "foreign";
  todo: Todo;
}

interface Readout {
  problems: Problem[];
  routine: string[];
  todo: number;
}

const GITHUB_SPENT = " is spent until ";

function idleTodo(reason: string): Todo {
  if (reason.includes(GITHUB_SPENT)) return wait("Nothing to do: the factory starts again on its first pass after GitHub's limit resets.");
  return act("Fix what it names; the factory starts again on its next pass.");
}

export function poolTodo(state: PoolState, mode: PoolMode): Todo | undefined {
  if (state === "free") return undefined;
  if (state === "no_accounts") return act("Enable an account on the gateway of the machine holding the lease.");
  if (state === "unknown") return wait("Nothing to do here: a gateway that cannot be read raises Gateway unhealthy.");
  if (mode === "defer_bulk") return wait("Nothing to do: issues without priority:high are claimed again once capacity returns.");
  return wait("Nothing to do; it frees up on its own. To hold back issues without priority:high meanwhile, set When the model pool is spent above.");
}

function leaseTodo(entry: Entry, status: FactoryStatus | undefined, first: boolean): Todo | undefined {
  if (!status) return wait("Wait for the factory's first pass. If this stays, check that a machine that coordinates is on.");
  if (status.holds) return first ? undefined : idleTodo(status.idle ?? "");
  const why = status.not_holding;
  if (why?.kind === "no_token") return act("Run ", { code: `foundryd secret set github:${why.login}` }, " on ", entry.writer ? { machine: entry.writer } : "the machine that coordinates", ".");
  if (why?.kind === "held_by") return wait("Nothing to do here while ", { machine: why.machine }, " runs it. If its runs stall, check that it is on and can reach GitHub.");
  if (status.idle) return idleTodo(status.idle);
  return act("Check that the machine holding the lease is on and can reach GitHub.");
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

function TodoLine({ todo, name, known }: { todo: Todo; name: (id: string) => string; known: (id: string) => boolean }) {
  return (
    <p className={`mt-0.5 flex items-baseline gap-2 pl-3.5 text-[0.8125rem] ${todo.act ? "text-(--set-text)" : "text-(--set-muted)"}`}>
      <span aria-hidden className={todo.act ? "text-(--set-warn)" : "text-(--set-dim)"}>
        →
      </span>
      <span>
        {todo.parts.map((part, i) => {
          if (typeof part === "string") return part;
          if ("code" in part)
            return (
              <code key={i} className="rounded bg-(--set-raised) px-1 py-px font-mono text-xs whitespace-nowrap text-(--set-text) select-all">
                {part.code}
              </code>
            );
          if (!known(part.machine)) return name(part.machine);
          return (
            <Link key={i} to="/settings/machines/$machine" params={{ machine: part.machine }} className="underline decoration-(--set-dim) underline-offset-2 hover:text-(--set-text)">
              {name(part.machine)}
            </Link>
          );
        })}
      </span>
    </p>
  );
}

function Lines({ shown, name, known }: { shown: Shown; name: (id: string) => string; known: (id: string) => boolean }) {
  const { status, facts } = shown;
  return (
    <>
      {facts.problems.map((problem) => (
        <div key={problem.key} className="mt-2.5">
          {problem.line && (
            <p className={`flex items-baseline gap-2 text-sm text-(--set-text) ${problem.todo.act ? "font-medium" : ""}`}>
              <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px rounded-full ${problem.todo.act ? "bg-(--set-warn)" : "bg-(--set-dim)"}`} />
              {problem.line}
            </p>
          )}
          {problem.list === "to_remove" && status && <ToRemove items={status.to_remove ?? []} level={6} />}
          {problem.list === "foreign" && (
            <List label="Foreign claims" level={6}>
              {(status?.foreign ?? []).map((claim) => (
                <li key={claim.issue}>{`#${claim.issue} ${claim.title} · ${claim.state}`}</li>
              ))}
            </List>
          )}
          <TodoLine todo={problem.todo} name={name} known={known} />
        </div>
      ))}
      {facts.routine.length > 0 && (
        <p className={`flex flex-wrap gap-x-1.5 text-xs text-(--set-dim) ${facts.problems.length > 0 ? "mt-2.5 border-t border-(--set-border) pt-2" : ""}`}>
          {facts.routine.map((line, i) => (
            <span key={line} className="flex gap-x-1.5">
              {i > 0 && <span aria-hidden>·</span>}
              <span>{line}</span>
            </span>
          ))}
        </p>
      )}
    </>
  );
}

type Names = { name: (id: string) => string; known: (id: string) => boolean };

function Card({ shown, name, known }: { shown: Shown } & Names) {
  const todo = shown.facts.todo;
  return (
    <section aria-label={shown.entry.name} data-land={projectSpot(shown.entry.id)} className={`rounded-lg border border-l-2 border-(--set-border) bg-(--set-card) px-3 py-2.5 ${todo > 0 ? "border-l-(--set-warn)" : "border-l-(--set-dim)"}`}>
      <div className="flex items-baseline gap-2">
        <h5 className="min-w-0 truncate font-medium text-(--set-text)">{shown.entry.name}</h5>
        <span className={`ml-auto shrink-0 text-xs ${todo > 0 ? "font-medium text-(--set-warn)" : "text-(--set-dim)"}`}>{todo > 0 ? `${todo} to do` : "Nothing to do"}</span>
      </div>
      <Lines shown={shown} name={name} known={known} />
    </section>
  );
}

function Row({ shown, name, known, note }: { shown: Shown; note: string | undefined } & Names) {
  return (
    <section aria-label={shown.entry.name} data-land={projectSpot(shown.entry.id)} className="border-t border-(--set-border) first:border-t-0">
      <details className="group">
        <summary className="flex cursor-pointer list-none items-center gap-2.5 px-3 py-2 text-sm hover:bg-(--set-raised) [&::-webkit-details-marker]:hidden">
          <span aria-hidden className="size-2 shrink-0 rounded-full bg-(--set-ok)" />
          <h5 className="min-w-0 truncate text-(--set-text)">{shown.entry.name}</h5>
          {note && <span className="ml-auto shrink-0 text-xs text-(--set-dim)">{note}</span>}
          <span aria-hidden className={`shrink-0 text-xs text-(--set-dim) transition-transform group-open:rotate-90 ${note ? "" : "ml-auto"}`}>
            ›
          </span>
        </summary>
        <div className="px-3 pb-2.5 pl-[1.625rem]">
          <Lines shown={shown} name={name} known={known} />
        </div>
      </details>
    </section>
  );
}

function Off({ shown, mode, poolShared }: { shown: Shown; mode: PoolMode; poolShared: boolean }) {
  const pool = !poolShared && shown.status?.pool ? [poolLine(shown.status.pool, mode)] : [];
  return (
    <section aria-label={shown.entry.name} data-land={projectSpot(shown.entry.id)} className="flex items-center gap-2.5 border-t border-(--set-border) px-3 py-2 text-sm first:border-t-0">
      <span aria-hidden className="size-2 shrink-0 rounded-full border border-(--set-dim)" />
      <h5 className="min-w-0 truncate text-(--set-muted)">{shown.entry.name}</h5>
      <span className="ml-auto flex shrink-0 flex-col items-end text-xs text-(--set-dim)">
        {["Factory off", ...pool].map((line) => (
          <span key={line}>{line}</span>
        ))}
      </span>
    </section>
  );
}

function Fleet({ line, todo, name, known }: { line: string; todo: Todo | undefined } & Names) {
  return (
    <div className="mt-3">
      <p className={`flex flex-wrap items-baseline gap-x-2 text-sm ${todo ? `text-(--set-text) ${todo.act ? "font-medium" : ""}` : "text-(--set-muted)"}`}>
        <span className="text-[0.6875rem] font-medium tracking-wide text-(--set-dim) uppercase">Fleet</span>
        {todo && <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px self-center rounded-full ${todo.act ? "bg-(--set-warn)" : "bg-(--set-dim)"}`} />}
        <span>{line}</span>
      </p>
      {todo && (
        <div className="sm:pl-[2.875rem]">
          <TodoLine todo={todo} name={name} known={known} />
        </div>
      )}
    </div>
  );
}

function Group({ label, children, plain = false }: { label: string; children: ReactNode; plain?: boolean }) {
  return (
    <div className="mt-5">
      <h4 className="text-[0.6875rem] font-medium tracking-wide text-(--set-dim) uppercase">{label}</h4>
      <div className={plain ? "mt-2 space-y-2" : "mt-2 overflow-hidden rounded-lg border border-(--set-border) bg-(--set-card)"}>{children}</div>
    </div>
  );
}

export function SettingsFactoryStatus({ state, machines, overview }: { state: FleetState; machines: MachineView[]; overview: FactoryOverview | undefined }) {
  const telemetry = useTelemetry();
  const name = machineName(machines, state.settings);
  const known = (id: string) => name(id) !== id;
  const projects = overview?.projects ?? [];
  const refused = refusals(liveMachines(machines, state.records, telemetry?.latest), state.records, name);
  const mode = overview?.settings.pool ?? "ignore";
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "factory-status", readProject);
  const statuses = projects.map((entry) => state.factory?.[entry.id] ?? entry.status ?? undefined);
  const pool = sharedPool(statuses, mode);
  const shown: Shown[] = projects.map((entry, i) => {
    const factory = effectiveFactory(entry, state.settings);
    const status = statuses[i];
    return { entry, status, factory, standing: standing(factory.on, status, !!pool), facts: readout({ entry, status, factory }, mode, !!pool, name) };
  });
  const of = (standing: Standing) => shown.filter((s) => s.standing === standing);
  const attention = of("attention").sort((a, b) => Number(b.facts.todo > 0) - Number(a.facts.todo > 0));
  const running = of("running");
  const off = of("off");
  const holder = (s: Shown) => {
    const at = s.status && leaseHolder(s.entry, s.status);
    return at ? `on ${name(at)}` : undefined;
  };
  return (
    <div ref={root}>
      <Section title="Status" className="mt-8 pb-8">
        {overview && projects.length === 0 && refused.length === 0 && <p className="mt-2 text-sm text-neutral-500">No factory status yet.</p>}
        {pool && <Fleet line={pool.line} todo={poolTodo(poolState(pool.pool), mode)} name={name} known={known} />}
        {attention.length > 0 && (
          <Group label={`Needs a look · ${attention.length}`} plain>
            {attention.map((s) => (
              <Card key={s.entry.id} shown={s} name={name} known={known} />
            ))}
          </Group>
        )}
        {running.length > 0 && (
          <Group label={`Running · ${running.length}`}>
            {running.map((s) => (
              <Row key={s.entry.id} shown={s} name={name} known={known} note={holder(s)} />
            ))}
          </Group>
        )}
        {off.length > 0 && (
          <Group label={`Factory off · ${off.length}`}>
            {off.map((s) => (
              <Off key={s.entry.id} shown={s} mode={mode} poolShared={!!pool} />
            ))}
          </Group>
        )}
        {refused.length > 0 && (
          <div className="mt-5">
            <List label="Workspaces the tidy will not archive" level={4}>
              {refused.map((r) => (
                <li key={r.key}>{r.line}</li>
              ))}
            </List>
          </div>
        )}
      </Section>
    </div>
  );
}
