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
}

function sharedPool(statuses: (FactoryStatus | undefined)[], mode: PoolMode): { line: string; free: boolean } | undefined {
  const pools = statuses.flatMap((status) => (status?.pool ? [status.pool] : []));
  const lines = new Set(pools.map((pool) => poolLine(pool, mode)));
  if (pools.length < 2 || lines.size !== 1) return undefined;
  return { line: [...lines][0], free: poolState(pools[0]) === "free" };
}

function standing(on: boolean, status: FactoryStatus | undefined, poolShared: boolean): Standing {
  const leftovers = !!status && (status.owner_ignored || (status.to_remove ?? []).length > 0 || status.foreign.length > 0);
  if (!on) return leftovers ? "attention" : "off";
  if (!status || leftovers || !status.holds || status.idle) return "attention";
  if (status.credential?.kind !== "app") return "attention";
  if (!poolShared && status.pool && poolState(status.pool) !== "free") return "attention";
  return "running";
}

function Flag({ on, children }: { on: boolean; children: string }) {
  return (
    <p className={`mt-1.5 flex items-baseline gap-2 text-sm ${on ? "font-medium text-(--set-text)" : "text-(--set-muted)"}`}>
      <span aria-hidden className={`size-1.5 shrink-0 -translate-y-px rounded-full ${on ? "bg-(--set-warn)" : "bg-(--set-border)"}`} />
      {children}
    </p>
  );
}

function Lines({ shown, mode, poolShared, name }: { shown: Shown; mode: PoolMode; poolShared: boolean; name: (id: string) => string }) {
  const { entry, status, factory } = shown;
  const foreign = status?.foreign ?? [];
  const pool = !poolShared && status?.pool ? status.pool : undefined;
  return (
    <>
      {projectLine({ ...entry, factory }, status, name).map((line) => (
        <Flag key={line} on={factory.on && !line.startsWith("Holds the lease")}>
          {line}
        </Flag>
      ))}
      {status?.owner_ignored && <p className="mt-1.5 pl-3.5 text-xs text-(--set-warn)">{OWNER_IGNORED}</p>}
      {factory.on && <Flag on={status?.credential?.kind !== "app"}>{`GitHub credential: ${credentialWords(status?.credential)}`}</Flag>}
      {pool && <Flag on={poolState(pool) !== "free"}>{poolLine(pool, mode)}</Flag>}
      {status && <ToRemove items={status.to_remove ?? []} level={6} />}
      {foreign.length > 0 && (
        <div className="mt-3">
          <List label="Foreign claims" level={6}>
            {foreign.map((claim) => (
              <li key={claim.issue}>{`#${claim.issue} ${claim.title} · ${claim.state}`}</li>
            ))}
          </List>
        </div>
      )}
    </>
  );
}

function Card({ shown, mode, poolShared, name }: { shown: Shown; mode: PoolMode; poolShared: boolean; name: (id: string) => string }) {
  return (
    <section aria-label={shown.entry.name} data-land={projectSpot(shown.entry.id)} className="rounded-lg border border-l-2 border-(--set-border) border-l-(--set-warn) bg-(--set-card) px-3 py-2.5">
      <h5 className="font-medium text-(--set-text)">{shown.entry.name}</h5>
      <Lines shown={shown} mode={mode} poolShared={poolShared} name={name} />
    </section>
  );
}

function Row({ shown, mode, poolShared, name, note }: { shown: Shown; mode: PoolMode; poolShared: boolean; name: (id: string) => string; note: string | undefined }) {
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
          <Lines shown={shown} mode={mode} poolShared={poolShared} name={name} />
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
  const projects = overview?.projects ?? [];
  const refused = refusals(liveMachines(machines, state.records, telemetry?.latest), state.records, name);
  const mode = overview?.settings.pool ?? "ignore";
  const root = useRef<HTMLDivElement>(null);
  useLanding(root, "factory-status", readProject);
  const statuses = projects.map((entry) => state.factory?.[entry.id] ?? entry.status ?? undefined);
  const pool = sharedPool(statuses, mode);
  const shown: Shown[] = projects.map((entry, i) => {
    const factory = effectiveFactory(entry, state.settings);
    return { entry, status: statuses[i], factory, standing: standing(factory.on, statuses[i], !!pool) };
  });
  const of = (standing: Standing) => shown.filter((s) => s.standing === standing);
  const attention = of("attention");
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
        {pool && (
          <p className={`mt-3 flex flex-wrap items-baseline gap-x-2 text-sm ${pool.free ? "text-(--set-muted)" : "font-medium text-(--set-text)"}`}>
            <span className="text-[0.6875rem] font-medium tracking-wide text-(--set-dim) uppercase">Fleet</span>
            {!pool.free && <span aria-hidden className="size-1.5 shrink-0 -translate-y-px self-center rounded-full bg-(--set-warn)" />}
            <span>{pool.line}</span>
          </p>
        )}
        {attention.length > 0 && (
          <Group label={`Needs a look · ${attention.length}`} plain>
            {attention.map((s) => (
              <Card key={s.entry.id} shown={s} mode={mode} poolShared={!!pool} name={name} />
            ))}
          </Group>
        )}
        {running.length > 0 && (
          <Group label={`Running · ${running.length}`}>
            {running.map((s) => (
              <Row key={s.entry.id} shown={s} mode={mode} poolShared={!!pool} name={name} note={holder(s)} />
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
