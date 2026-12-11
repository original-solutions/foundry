import { type ReactNode } from "react";
import { type ActingAs, type AnyRecord, type FactoryOverview, type FactoryStatus, type PoolLine, type PoolMode, type PoolState, type SharedSettings, type ToRemove as ToRemoveItem } from "./api";
import { projectLine, useFactoryOverview } from "./factory";
import { machineName, newerSample, type HeldSample, type LatestSamples } from "./fleet";
import { useFleetView, useTelemetry } from "./FleetView";

export function List({ label, children, quiet = false, cards = false }: { label: string; children: ReactNode; quiet?: boolean; cards?: boolean }) {
  return (
    <div className="mt-2 first:mt-0">
      <h3 className={quiet ? "sr-only" : "text-[0.6875rem] font-medium uppercase tracking-wide text-neutral-500"}>{label}</h3>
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

export function ToRemove({ items }: { items: ToRemoveItem[] }) {
  if (items.length === 0) return null;
  return (
    <div className="mt-3">
      <List label="Workspaces still to be removed">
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

function refusals(records: AnyRecord[], latest: LatestSamples, name: (id: string) => string): Refusal[] {
  const newest = new Map<string, HeldSample>();
  for (const r of records) {
    if (r.kind === "machine_sample" && newerSample(newest.get(r.owner), r)) newest.set(r.owner, r);
  }
  for (const [owner, held] of Object.entries(latest)) {
    if (newerSample(newest.get(owner), held)) newest.set(owner, held);
  }
  const workspaceName = (owner: string, id: string) => {
    const found = records.find((r) => r.kind === "workspace" && !r.deleted && r.owner === owner && r.body.id === id);
    return found?.kind === "workspace" ? found.body.name : id;
  };
  return [...newest].flatMap(([owner, held]) =>
    (held.body.archive_refused ?? []).map((refused) => ({
      key: `${owner}:${refused.workspace}`,
      line: `${workspaceName(owner, refused.workspace)} on ${name(owner)}: ${refused.reason}`,
    })),
  );
}

function Project({ entry, status, settings, mode, name }: { entry: FactoryOverview["projects"][number]; status: FactoryStatus | undefined; settings: SharedSettings; mode: PoolMode; name: (id: string) => string }) {
  const onHost = settings.project_host?.[entry.id]?.on === true;
  const factory = { ...entry.factory, on: entry.factory.on || onHost, paused: entry.factory.on ? entry.factory.paused : settings.project_host?.[entry.id]?.paused === true };
  const foreign = status?.foreign ?? [];
  return (
    <section aria-label={entry.name} className="mt-3 rounded-lg border border-neutral-800 p-3">
      <h3 className="font-medium text-neutral-100">{entry.name}</h3>
      {projectLine({ ...entry, factory }, status, name).map((line) => (
        <p key={line} className="mt-2 text-sm text-neutral-300">
          {line}
        </p>
      ))}
      {status?.owner_ignored && <p className="mt-1 text-xs text-amber-200">{OWNER_IGNORED}</p>}
      {factory.on && <p className="mt-2 text-sm text-neutral-300">{`GitHub credential: ${credentialWords(status?.credential)}`}</p>}
      {status?.pool && <PoolStatus pool={status.pool} mode={mode} />}
      {status && <ToRemove items={status.to_remove ?? []} />}
      {foreign.length > 0 && (
        <div className="mt-3">
          <List label="Foreign claims">
            {foreign.map((claim) => (
              <li key={claim.issue}>{`#${claim.issue} ${claim.title} · ${claim.state}`}</li>
            ))}
          </List>
        </div>
      )}
    </section>
  );
}

export function SettingsFactoryStatus() {
  const { state, machines } = useFleetView();
  const telemetry = useTelemetry();
  const { data: overview } = useFactoryOverview(state.factory, state.settings.seq);
  const name = machineName(machines, state.settings);
  const projects = overview?.projects ?? [];
  const refused = refusals(state.records, telemetry?.latest ?? {}, name);
  const mode = overview?.settings.pool ?? "ignore";
  return (
    <section aria-label="Status" className="mt-8 pb-8">
      <h2 className="text-sm font-semibold text-neutral-100">Status</h2>
      {projects.length === 0 && refused.length === 0 && <p className="mt-2 text-sm text-neutral-500">No factory status yet.</p>}
      {projects.map((entry) => (
        <Project key={entry.id} entry={entry} status={state.factory?.[entry.id] ?? entry.status ?? undefined} settings={state.settings} mode={mode} name={name} />
      ))}
      {refused.length > 0 && (
        <div className="mt-3">
          <List label="Workspaces the tidy will not archive">
            {refused.map((r) => (
              <li key={r.key}>{r.line}</li>
            ))}
          </List>
        </div>
      )}
    </section>
  );
}
