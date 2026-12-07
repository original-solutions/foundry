import { Link } from "@tanstack/react-router";
import { type ReactNode } from "react";
import { type ActingAs, type AnyRecord, type FactoryOverview, type FactoryStatus, type FactoryWaiting, type FinishedRun, type HeldUp, type LiveRun, type PoolLine, type PoolMode, type PoolState, type RunHost, type SharedSettings, type ToRemove as ToRemoveItem } from "./api";
import { inReview, runParts, projectLine, tally, useFactoryOverview, type Repo, type Tally } from "./factory";
import { Intro, Line, LineNote, SettingsSummary, STATIONS } from "./FactoryLine";
import { githubRepo, integrationOf } from "./integrations";
import { rows, type MachineView, type WorkspaceView } from "./fleet";
import { couldNot } from "./labels";
import { useFactoryIdle } from "./attention/AttentionList";
import { Ticks } from "./Ticks";
import { button } from "./Modal";
import { Stop } from "./FactoryStop";
import { Issue, RunPlace } from "./FactoryRun";
import { Slots, SlotCounts } from "./FactorySlots";
import { slotCounts, slotRows } from "./slots";

const FINISHED_SHOWN = 20;

function List({ label, children, quiet = false, cards = false }: { label: string; children: ReactNode; quiet?: boolean; cards?: boolean }) {
  return (
    <div className="mt-2 first:mt-0">
      <h3 className={quiet ? "sr-only" : "text-[0.6875rem] font-medium uppercase tracking-wide text-neutral-500"}>{label}</h3>
      <ul aria-label={label} className={`mt-1 space-y-1.5 text-sm text-neutral-300 ${cards ? "[&>li]:rounded-md [&>li]:border [&>li]:border-neutral-800 [&>li]:bg-neutral-950 [&>li]:px-2 [&>li]:py-1.5" : ""}`}>
        {children}
      </ul>
    </div>
  );
}

function Waiting({ items, label, repo, quiet }: { items: FactoryWaiting[]; label: string; repo?: Repo; quiet?: boolean }) {
  if (items.length === 0) return null;
  return (
    <List label={label} quiet={quiet} cards>
      {items.map((w) => (
        <li key={`${w.issue}:${w.run ?? ""}`}>
          <Issue number={w.issue} repo={runParts(w) ?? repo} /> {w.title} <span className="text-neutral-500">— {w.reason}</span>
        </li>
      ))}
    </List>
  );
}

const workspaceOf = (workspaces: string[], machines: MachineView[]): WorkspaceView | undefined => {
  const all = machines.flatMap((m) => m.workspaces);
  const id = [...workspaces].reverse().find((w) => all.some((x) => x.id === w));
  return all.find((w) => w.id === id);
};

function WorkspaceLink({ workspaces, sessions = [], machines, missing }: { workspaces: string[]; sessions?: string[]; machines: MachineView[]; missing: string }) {
  const workspace = workspaceOf(workspaces, machines);
  if (!workspace) return <span className="text-neutral-500">{missing}</span>;
  const list = rows(workspace);
  const terminal = (list.find((r) => r.session !== undefined && sessions.includes(r.session)) ?? list[0])?.terminal;
  if (!terminal) return <span>{workspace.name}</span>;
  return (
    <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} className="text-sky-300 hover:underline">
      {workspace.name}
    </Link>
  );
}

function HostWorkspace({ host }: { host: RunHost }) {
  const kind = integrationOf(host.kind);
  return (
    <>
      <span>
        <span className="font-mono text-neutral-200">{host.workspace}</span> {kind && <span className="text-neutral-500">· {kind.open(host.workspace)}</span>}
      </span>
      {host.waits_on && <span className="text-neutral-400">waits on {host.waits_on}</span>}
      {host.unreachable && <span className="text-amber-200">{kind?.label ?? host.kind} cannot be reached</span>}
    </>
  );
}

function Live({ run, machines, name }: { run: LiveRun; machines: MachineView[]; name: (id: string) => string }) {
  const parts = runParts(run);
  return (
    <li>
      <p>
        {parts ? <Issue number={parts.issue} repo={parts} /> : run.run} {run.title}
      </p>
      <p className="mt-0.5 flex flex-wrap gap-x-2 text-xs text-neutral-400">
        <span className="text-sky-300">{run.step}</span>
        <RunPlace run={run} name={name} />
        <span>attempt {parts?.attempt ?? "?"}</span>
        <span>gate retries {run.gate_retries_used}</span>
        <span>{run.minutes_used} min</span>
      </p>
      <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
        {run.host ? <HostWorkspace host={run.host} /> : <WorkspaceLink workspaces={run.workspaces} sessions={run.sessions} machines={machines} missing="workspace not here yet" />}
        {parts && <Stop run={run.run} issue={parts.issue} />}
      </div>
    </li>
  );
}

function Held({ item, machines, onChanges }: { item: HeldUp; machines: MachineView[]; onChanges: (workspace: string) => void }) {
  const parts = runParts(item);
  const workspace = workspaceOf(item.workspaces ?? [], machines);
  return (
    <li>
      {parts ? <Issue number={parts.issue} repo={parts} /> : item.run} <span className="text-amber-200">{item.kind === "stuck" ? "stuck" : "needs info"}</span>{" "}
      <span className="text-neutral-500">— {item.reason}</span>
      {item.kind === "stuck" && <p className="text-xs text-neutral-500">Its workspace is kept until the issue leaves stuck; any uncommitted work there is lost then.</p>}
      <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
        <WorkspaceLink workspaces={item.workspaces ?? []} machines={machines} missing="workspace not here" />
        {workspace && (
          <button type="button" aria-label={`Changes in ${workspace.name}`} onClick={() => onChanges(workspace.id)} className={button}>
            Changes
          </button>
        )}
      </div>
    </li>
  );
}

function Done({ item }: { item: FinishedRun }) {
  const parts = runParts(item);
  return (
    <li>
      {parts ? <Issue number={parts.issue} repo={parts} /> : item.run} {item.title}{" "}
      <span className="text-neutral-500">
        — {item.outcome}
        {item.pr_end ? `, ${item.pr_end}` : ""}
      </span>
      {item.pr_url && (
        <>
          {" "}
          <a href={item.pr_url} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
            PR
          </a>
        </>
      )}
    </li>
  );
}

function Station({ at, empty, count, children }: { at: keyof Tally; empty: string; count: number; children: ReactNode }) {
  const { label, dot } = STATIONS.find((s) => s.key === at)!;
  const any = count > 0;
  return (
    <div role="group" aria-label={label} className="min-w-0 rounded-md bg-neutral-900/60 p-2">
      <p aria-hidden className="mb-1.5 flex items-center gap-1.5 text-[0.6875rem] font-medium uppercase tracking-wide text-neutral-500">
        <span className={`size-1.5 rounded-full ${any ? dot : "bg-neutral-700"}`} />
        {label}
      </p>
      {any ? children : <p className="text-xs text-neutral-600">{empty}</p>}
    </div>
  );
}

const pad = (n: number) => String(n).padStart(2, "0");

const POOL_STATES: readonly PoolState[] = ["free", "spent", "no_accounts", "unknown"];

const poolState = (pool: PoolLine): PoolState => (POOL_STATES.includes(pool.state) ? pool.state : "unknown");

function poolWords(state: PoolState, pool: PoolLine): string {
  if (state === "free") return "free";
  if (state === "spent") {
    const at = pool.horizon ? new Date(pool.horizon) : undefined;
    return at && !Number.isNaN(at.getTime()) ? `spent · capacity expected around ${pad(at.getHours())}:${pad(at.getMinutes())}` : "spent · capacity time unknown";
  }
  if (state === "no_accounts") return "no enabled accounts";
  return pool.reason ? `unknown (${pool.reason})` : "unknown";
}

function poolSuffix(state: PoolState, mode: PoolMode): string {
  if (mode !== "defer_bulk") return " · not held back (Settings → Factory)";
  if (state === "spent" || state === "no_accounts") return " · issues without priority:high wait";
  if (state === "free") return "";
  return " · claims as usual";
}

function PoolStatus({ pool, mode }: { pool: PoolLine; mode: PoolMode }) {
  const state = poolState(pool);
  return <p className="mt-2 text-sm text-neutral-300">{`Model pool: ${poolWords(state, pool)}${poolSuffix(state, mode)}`}</p>;
}

function Body({ status, repo, machines, name, onChanges, mode }: { status: FactoryStatus; repo?: Repo; machines: MachineView[]; name: (id: string) => string; onChanges: (workspace: string) => void; mode: PoolMode }) {
  const review = status.runs.filter(inReview);
  const building = status.runs.filter((run) => !inReview(run));
  const anything = status.ready.length + status.feedback_waiting.length + status.runs.length + status.held_up.length + status.finished.length > 0;
  return (
    <>
      {status.owner_ignored && <p className="mt-1 text-xs text-amber-200">This repo sets factory.owner, which Foundry ignores: the lease decides which machine acts.</p>}
      {status.pool && <PoolStatus pool={status.pool} mode={mode} />}
      {anything && (
        <div className="@container mt-3">
          <div className="grid gap-2 @2xl:grid-cols-5">
            <Station at="ready" empty="Nothing ready" count={status.ready.length + status.feedback_waiting.length}>
              <Waiting items={status.ready} label="Ready" repo={repo} quiet />
              <Waiting items={status.feedback_waiting} label="Feedback waiting" repo={repo} />
            </Station>
            <Station at="building" empty="Nothing building" count={building.length}>
              <List label="Live runs" quiet cards>
                {building.map((run) => (
                  <Live key={run.run} run={run} machines={machines} name={name} />
                ))}
              </List>
            </Station>
            <Station at="review" empty="Nothing in review" count={review.length}>
              <List label="In review" quiet cards>
                {review.map((run) => (
                  <Live key={run.run} run={run} machines={machines} name={name} />
                ))}
              </List>
            </Station>
            <Station at="held" empty="Nothing held up" count={status.held_up.length}>
              <List label="Held up" quiet cards>
                {status.held_up.map((item) => (
                  <Held key={item.run} item={item} machines={machines} onChanges={onChanges} />
                ))}
              </List>
            </Station>
            <Station at="finished" empty="Nothing finished yet" count={status.finished.length}>
              <List label="Finished" quiet>
                {status.finished.slice(0, FINISHED_SHOWN).map((item) => (
                  <Done key={item.run} item={item} />
                ))}
              </List>
            </Station>
          </div>
        </div>
      )}
    </>
  );
}

function ToRemove({ items }: { items: ToRemoveItem[] }) {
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

function Overview({
  overview,
  statuses,
  settings,
  machines,
  name,
  onChanges,
  records,
  synced,
}: {
  records: AnyRecord[];
  synced: boolean;
  overview: FactoryOverview;
  statuses: Record<string, FactoryStatus> | undefined;
  settings: SharedSettings;
  machines: MachineView[];
  name: (id: string) => string;
  onChanges: (workspace: string) => void;
}) {
  const statusOf = (entry: FactoryOverview["projects"][number]) => statuses?.[entry.id] ?? entry.status ?? undefined;
  const vimsOn = (id: string) => settings.project_host?.[id]?.on === true;
  const on = overview.projects.filter((p) => p.factory.on || vimsOn(p.id));
  const idle = useFactoryIdle();
  const slots = slotRows(
    overview.projects.map((entry) => ({ name: entry.name, status: statusOf(entry), onHost: vimsOn(entry.id) })),
    records,
    synced,
  );
  const held = slotCounts(overview.projects.map(statusOf));
  return (
    <>
      <div className="mt-5">
        <Line tally={tally(on.map(statusOf))} label="The line" />
        <div className="mt-2">
          <SlotCounts runs={held.runs} gates={held.gates} maxRuns={overview.settings.max_runs} maxGates={overview.settings.max_gates} />
        </div>
        {on.length > 0 ? <LineNote on={on.length} total={overview.projects.length} paused={overview.settings.paused} /> : <Intro paused={overview.settings.paused} />}
      </div>
      <Slots rows={slots} name={name} />
      <div className="mt-5">
        <SettingsSummary settings={overview.settings} />
      </div>
      {overview.projects.length === 0 && (
        <p className="mt-6 text-neutral-500">
          No projects yet. Add one in{" "}
          <Link to="/settings/$category" params={{ category: "projects" }} className="text-sky-300 hover:underline">
            Settings → Projects
          </Link>
          , then turn its factory on there.
        </p>
      )}
      {overview.projects.map((entry) => {
        const factory = { ...entry.factory, on: entry.factory.on || vimsOn(entry.id), paused: entry.factory.on ? entry.factory.paused : settings.project_host?.[entry.id]?.paused === true };
        const status = statusOf(entry);
        const project = settings.projects.find((p) => p.id === entry.id);
        const repo = githubRepo(project?.repo ?? "");
        const stalled = idle.find((item) => item.project === entry.id);
        return (
          <section key={entry.id} aria-label={entry.name} className="mt-5 rounded-lg border border-neutral-800 p-3">
            <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1">
              <h2 className="flex items-center gap-2 font-medium text-neutral-100">
                {entry.name}
                {factory.on && factory.paused && <span className="rounded-full border border-amber-400/40 px-1.5 text-[0.6875rem] font-normal text-amber-200">Claims paused</span>}
              </h2>
              {factory.on && <Line small tally={tally([status])} label={`Line for ${entry.name}`} />}
            </div>
            {projectLine({ ...entry, factory }, status, name).map((line) => (
              <p key={line} className="mt-2 text-sm text-neutral-300">
                {line}
              </p>
            ))}
            {factory.on && stalled && (
              <div className="mt-2 text-sm">
                <p className="text-amber-300">
                  <Ticks text={stalled.what} />
                </p>
                <p className="text-neutral-400">
                  <Ticks text={stalled.todo} />
                </p>
              </div>
            )}
            {factory.on && <p className="mt-2 text-sm text-neutral-300">{`GitHub credential: ${credentialWords(status?.credential)}`}</p>}
            <p className="mt-2 text-xs">
              <Link
                to="/settings/$category"
                params={{ category: "projects" }}
                hash={`project-${entry.id}`}
                aria-label={`Factory settings for ${entry.name}`}
                className="text-sky-300 hover:underline"
              >
                Factory settings
              </Link>
            </p>
            {factory.on && status && <Body status={status} repo={repo} machines={machines} name={name} onChanges={onChanges} mode={overview.settings.pool ?? "ignore"} />}
            {!factory.on && status && status.runs.length > 0 && (
              <div className="mt-3">
                <List label="Runs that have not ended" cards>
                  {status.runs.map((run) => (
                    <Live key={run.run} run={run} machines={machines} name={name} />
                  ))}
                </List>
              </div>
            )}
            {status && <ToRemove items={status.to_remove ?? []} />}
          </section>
        );
      })}
    </>
  );
}

export function FactoryView({
  statuses,
  settings,
  machines,
  onChanges,
  records,
  synced,
}: {
  statuses: Record<string, FactoryStatus> | undefined;
  settings: SharedSettings;
  machines: MachineView[];
  onChanges: (workspace: string) => void;
  records: AnyRecord[];
  synced: boolean;
}) {
  const { data: overview, error } = useFactoryOverview(statuses, settings.seq);

  const name = (id: string) => machines.find((m) => m.id === id)?.name ?? settings.machines.find((m) => m.id === id)?.name ?? id;

  return (
    <div className="h-full overflow-y-auto px-6 py-5">
      <header className="flex flex-wrap items-center gap-4">
        <h1 className="text-lg font-semibold text-neutral-100">Factory</h1>
      </header>
      {error && (
        <p role="alert" className="mt-3 text-sm text-red-400">
          {couldNot("read the factory", error)}
        </p>
      )}
      {overview && <Overview overview={overview} statuses={statuses} settings={settings} machines={machines} name={name} onChanges={onChanges} records={records} synced={synced} />}
    </div>
  );
}

function credentialWords(credential: ActingAs | null | undefined): string {
  if (!credential) return "none";
  return credential.text ?? (credential.kind === "app" ? `app ${credential.slug}` : `login ${credential.login}`);
}
