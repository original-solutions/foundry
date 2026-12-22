import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useId, type ReactNode } from "react";
import { DiskBar } from "./DiskBar";
import {
  absorb,
  bySize,
  cleanupLine,
  cleanupsKey,
  diskSize,
  fetchOlder,
  fetchStorage,
  logRows,
  measuredAgo,
  newestTerminal,
  NOT_KNOWN,
  NOT_MEASURED,
  oldestDone,
  olderStorage,
  PAGE_EVERY,
  readLog,
  storageKey,
  workspaceTotal,
  type CleanupLog,
} from "./diskStorage";
import { useFleetView } from "./FleetView";
import type { NamedSize, StorageAnswer, StoredWorkspace } from "./generated/rest";
import { couldNot, plural } from "./labels";
import { button } from "./Modal";
import { pollEvery } from "./poll";
import { useNow } from "./StepsPanel";

export function MachineStoragePage({ id }: { id: string }) {
  const { machines, state } = useFleetView();
  const machine = machines.find((m) => m.id === id);
  if (!machine) return <Frame title={`No machine ${id} in this fleet`} />;
  const title = `Storage on ${machine.name}`;
  if (machine.status === "offline") return <Frame title={title}>{<Notice>{`${machine.name} is offline. Its storage shows when it is back.`}</Notice>}</Frame>;
  if (olderStorage(id, state.protocols)) return <Frame title={title}>{<Notice>{`${machine.name} runs an older Foundry. Update it to see its storage.`}</Notice>}</Frame>;
  return (
    <Frame title={title}>
      <Storage machine={id} />
    </Frame>
  );
}

function Frame({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="absolute inset-0 overflow-y-auto">
      <div className="mx-auto flex max-w-7xl flex-col gap-5 px-4 pt-4 pb-16 md:px-6 md:pt-6">
        <div className="flex flex-col gap-1">
          <Link to="/machines" className="self-start text-xs text-sky-300 hover:underline">
            Back to Machines
          </Link>
          <h1 className="text-lg font-semibold wrap-anywhere text-neutral-100">{title}</h1>
        </div>
        {children}
      </div>
    </div>
  );
}

const Notice = ({ children }: { children: string }) => <p className="rounded-xl border border-neutral-800 bg-neutral-900/60 px-4 py-3 text-sm text-neutral-300">{children}</p>;

function Storage({ machine }: { machine: string }) {
  const { state } = useFleetView();
  const now = useNow(1000);
  const storage = useQuery({ queryKey: storageKey(machine), queryFn: ({ signal }) => fetchStorage(machine, signal), refetchInterval: pollEvery(PAGE_EVERY, true) });
  const projectName = (id: string) => state.settings?.projects.find((p) => p.id === id)?.name ?? id;
  const { data } = storage;
  return (
    <>
      {storage.error && <Problem>{couldNot("read the storage", storage.error)}</Problem>}
      {data ? <Measurement answer={data} now={now} projectName={projectName} /> : storage.isPending && <Loading>Loading storage…</Loading>}
      <Log machine={machine} now={now} projectName={projectName} />
    </>
  );
}

const Problem = ({ children }: { children: string }) => (
  <p role="alert" className="text-xs text-red-300">
    {children}
  </p>
);

const Loading = ({ children }: { children: string }) => (
  <p role="status" className="text-xs text-neutral-500">
    {children}
  </p>
);

function Section({ title, children }: { title: string; children: ReactNode }) {
  const heading = useId();
  return (
    <section aria-labelledby={heading} className="flex flex-col gap-2.5">
      <h2 id={heading} className="text-sm font-semibold text-neutral-200">
        {title}
      </h2>
      {children}
    </section>
  );
}

function Measurement({ answer, now, projectName }: { answer: StorageAnswer; now: number; projectName: (id: string) => string }) {
  const { measured, workspaces, unclaimed, outside } = answer;
  return (
    <>
      <Section title="Disk">
        {measured ? (
          <>
            <DiskBar measured={measured} />
            <p className="text-xs text-neutral-500">{measuredAgo(measured.at, now)}</p>
            {measured.unread > 0 && <p className="text-xs text-amber-300">{`${plural(measured.unread, "folder")} could not be read.`}</p>}
          </>
        ) : (
          <p className="text-xs text-neutral-500">{NOT_MEASURED}</p>
        )}
      </Section>
      <Section title="Workspaces">
        {workspaces.length === 0 ? <p className="text-xs text-neutral-500">No workspaces on this machine.</p> : <Workspaces workspaces={workspaces} projectName={projectName} />}
      </Section>
      <Folders title="Unclaimed in worktrees" entries={unclaimed}>
        No workspace uses these. Foundry removes a git worktree here only at a start, and only when it holds no work. It never deletes anything else here.
      </Folders>
      <Folders title="Outside Foundry" entries={outside}>
        Foundry never deletes these.
      </Folders>
    </>
  );
}

const ROW = "grid grid-cols-3 gap-x-4 gap-y-1 px-4 md:col-span-full md:grid-cols-subgrid";

function Workspaces({ workspaces, projectName }: { workspaces: StoredWorkspace[]; projectName: (id: string) => string }) {
  const { state } = useFleetView();
  return (
    <div
      role="table"
      aria-label="Workspaces by size"
      className="rounded-xl border border-neutral-800 bg-neutral-900/60 text-sm md:grid md:grid-cols-[minmax(0,1fr)_minmax(0,2fr)_auto_auto_auto_minmax(0,2fr)]"
    >
      <div role="row" className={`${ROW} hidden py-2 text-xs text-neutral-500 md:grid`}>
        <span role="columnheader">Project</span>
        <span role="columnheader">Workspace</span>
        <span role="columnheader" className="text-right">
          Worktree
        </span>
        <span role="columnheader" className="text-right">
          Build files
        </span>
        <span role="columnheader" className="text-right">
          Total
        </span>
        <span role="columnheader">Why it is here</span>
      </div>
      {bySize(workspaces).map((w) => {
        const total = workspaceTotal(w);
        return (
          <div key={w.id} role="row" className={`${ROW} border-t border-neutral-800 py-2.5 first-of-type:border-t-0 md:first-of-type:border-t`}>
            <span role="cell" className="col-span-3 min-w-0 wrap-anywhere text-neutral-400 md:col-span-1">
              {projectName(w.project)}
            </span>
            <span role="cell" className="col-span-3 min-w-0 wrap-anywhere md:col-span-1">
              <WorkspaceName name={w.name} terminal={newestTerminal(state.records, w.id)} />
              {w.large && <span className="ml-2 inline-block rounded-full bg-amber-400/10 px-2 py-px text-[11px] font-medium text-amber-300">Large build files</span>}
            </span>
            {total === null ? (
              <span role="cell" aria-colspan={3} className="col-span-3 text-neutral-500 md:text-right">
                {NOT_MEASURED}
              </span>
            ) : (
              <>
                <Size label="Worktree" bytes={w.worktree} />
                <Size label="Build files" bytes={w.build_files} />
                <Size label="Total" bytes={total} strong />
              </>
            )}
            <span role="cell" className="col-span-3 min-w-0 wrap-anywhere text-neutral-300 md:col-span-1">
              {w.reason}
            </span>
          </div>
        );
      })}
    </div>
  );
}

function WorkspaceName({ name, terminal }: { name: string; terminal: string | undefined }) {
  if (terminal === undefined) return <span className="font-medium text-neutral-100">{name}</span>;
  return (
    <Link to="/terminals/$terminalId" params={{ terminalId: terminal }} className="font-medium text-sky-300 hover:underline">
      {name}
    </Link>
  );
}

function Size({ label, bytes, strong = false }: { label: string; bytes: number | null; strong?: boolean }) {
  return (
    <span role="cell" className={`tabular-nums md:text-right ${strong ? "font-medium text-neutral-100" : "text-neutral-300"}`}>
      <span className="block text-[11px] font-normal text-neutral-500 md:hidden">{label}</span>
      {bytes === null ? NOT_KNOWN : diskSize(bytes)}
    </span>
  );
}

function Folders({ title, entries, children }: { title: string; entries: NamedSize[]; children: string }) {
  if (entries.length === 0) return null;
  return (
    <Section title={title}>
      <p className="text-xs text-neutral-400">{children}</p>
      <ul className="divide-y divide-neutral-800 rounded-xl border border-neutral-800 bg-neutral-900/60 text-sm">
        {entries.map(({ name, bytes }) => (
          <li key={name} className="flex items-baseline justify-between gap-4 px-4 py-2">
            <span className="min-w-0 font-mono text-xs wrap-anywhere text-neutral-200">{name}</span>
            <span className="shrink-0 text-neutral-300 tabular-nums">{diskSize(bytes)}</span>
          </li>
        ))}
      </ul>
    </Section>
  );
}

function Log({ machine, now, projectName }: { machine: string; now: number; projectName: (id: string) => string }) {
  const client = useQueryClient();
  const key = cleanupsKey(machine);
  const log = useQuery({ queryKey: key, queryFn: ({ signal }) => readLog(machine, () => client.getQueryData<CleanupLog>(key), signal), refetchInterval: pollEvery(PAGE_EVERY, true) });
  const older = useMutation({
    mutationFn: (before: number) => fetchOlder(machine, before),
    onSuccess: (rows) => client.setQueryData<CleanupLog>(key, (held) => held && absorb(held, rows)),
  });
  const { data } = log;
  const lines = data ? logRows(data) : [];
  return (
    <Section title="Cleanup log">
      {log.error && <Problem>{couldNot("read the cleanup log", log.error)}</Problem>}
      {!data && log.isPending && <Loading>Loading the cleanup log…</Loading>}
      {data && <p className="text-xs text-neutral-400">{`About ${diskSize(data.freed)} freed in the last 7 days`}</p>}
      {data && lines.length === 0 && <p className="text-xs text-neutral-500">Nothing deleted yet.</p>}
      {lines.length > 0 && (
        <ul className="divide-y divide-neutral-800 rounded-xl border border-neutral-800 bg-neutral-900/60 text-sm">
          {lines.map((row) => (
            <li key={row.id} className={`px-4 py-2 wrap-anywhere ${row.state === "failed" ? "text-amber-300" : "text-neutral-300"}`}>
              {cleanupLine(row, projectName, now)}
            </li>
          ))}
        </ul>
      )}
      {older.error && <Problem>{couldNot("read older rows", older.error)}</Problem>}
      {data?.more && (
        <button type="button" className={`${button} self-start`} disabled={older.isPending} onClick={() => older.mutate(oldestDone(data))}>
          Show older
        </button>
      )}
    </Section>
  );
}
