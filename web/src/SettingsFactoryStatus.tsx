import { type ReactNode, useRef } from "react";
import { type ActingAs, type AnyRecord, type FactoryOverview, type FactoryStatus, type PoolLine, type PoolMode, type PoolState, type SharedSettings, type ToRemove as ToRemoveItem } from "./api";
import { projectLine } from "./factory";
import { liveMachines, machineName, type FleetState, type LiveMachine, type MachineView } from "./fleet";
import { useTelemetry } from "./FleetView";
import { type Spot, useLanding } from "./landing";
import { Section } from "./SettingsRow";

const projectMark = "project:";

export const projectSpot = (project: string) => `${projectMark}${project}`;

const readProject = (hash: string): Spot | undefined => {
  const at = hash.startsWith("#") ? hash.slice(1) : hash;
  return at.startsWith(projectMark) && at.length > projectMark.length ? { mark: at, kept: false } : undefined;
};

export function List({ label, children, quiet = false, cards = false, level = 3 }: { label: string; children: ReactNode; quiet?: boolean; cards?: boolean; level?: 3 | 4 | 5 }) {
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

export function PoolStatus({ pool, mode }: { pool: PoolLine; mode: PoolMode }) {
  const state = poolState(pool);
  return <p className="mt-2 text-sm text-neutral-300">{`Model pool: ${poolWords(state, pool)}${poolSuffix(state, mode)}`}</p>;
}

export function credentialWords(credential: ActingAs | null | undefined): string {
  if (!credential) return "none";
  return credential.text ?? (credential.kind === "app" ? `app ${credential.slug}` : `login ${credential.login}`);
}

export function ToRemove({ items, level }: { items: ToRemoveItem[]; level?: 3 | 5 }) {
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

function Project({ entry, status, settings, mode, name }: { entry: FactoryOverview["projects"][number]; status: FactoryStatus | undefined; settings: SharedSettings; mode: PoolMode; name: (id: string) => string }) {
  const factory = effectiveFactory(entry, settings);
  const foreign = status?.foreign ?? [];
  return (
    <section aria-label={entry.name} data-land={projectSpot(entry.id)} className="mt-3 rounded-lg border border-neutral-800 p-3">
      <h4 className="font-medium text-neutral-100">{entry.name}</h4>
      {projectLine({ ...entry, factory }, status, name).map((line) => (
        <p key={line} className="mt-2 text-sm text-neutral-300">
          {line}
        </p>
      ))}
      {status?.owner_ignored && <p className="mt-1 text-xs text-amber-200">{OWNER_IGNORED}</p>}
      {factory.on && <p className="mt-2 text-sm text-neutral-300">{`GitHub credential: ${credentialWords(status?.credential)}`}</p>}
      {status?.pool && <PoolStatus pool={status.pool} mode={mode} />}
      {status && <ToRemove items={status.to_remove ?? []} level={5} />}
      {foreign.length > 0 && (
        <div className="mt-3">
          <List label="Foreign claims" level={5}>
            {foreign.map((claim) => (
              <li key={claim.issue}>{`#${claim.issue} ${claim.title} · ${claim.state}`}</li>
            ))}
          </List>
        </div>
      )}
    </section>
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
  return (
    <div ref={root}>
      <Section title="Status" className="mt-8 pb-8">
        {overview && projects.length === 0 && refused.length === 0 && <p className="mt-2 text-sm text-neutral-500">No factory status yet.</p>}
        {projects.map((entry) => (
          <Project key={entry.id} entry={entry} status={state.factory?.[entry.id] ?? entry.status ?? undefined} settings={state.settings} mode={mode} name={name} />
        ))}
        {refused.length > 0 && (
          <div className="mt-3">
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
