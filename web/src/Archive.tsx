import { MutationObserver, useMutationState, useQuery, useQueryClient, type Mutation } from "@tanstack/react-query";
import { useContext, useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { Dialog } from "radix-ui";
import { archiveWorkspace, type Blockers, type FileChange } from "./api";
import { changesQuery } from "./changesRead";
import { splitPath } from "./changes";
import { issueShown } from "./factory";
import { Stop } from "./FactoryStop";
import { FleetViewContext } from "./FleetView";
import { builtByFactory, rows, runStage, type FactoryRun, type MachineView, type WorkspaceView } from "./fleet";
import { couldNot, plural, quietGlyph, words, type Glyph } from "./labels";
import { button, dangerButton, Modal, primaryButton } from "./Modal";
import { Named } from "./Now";
import { shippingQuery } from "./shippingRead";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";

export const LOSING = "Archiving now would lose this work";

const SHOWN = 5;

const cut: Partial<Record<Glyph, string>> = {
  working: "stops mid-turn",
  starting: "stops before it starts",
  waiting: "stops without your answer",
};

const RUN_NEXT =
  "Archiving ends the factory's session. While the session is still at work, before it has reported its pull request, the factory resumes the run in a new workspace from its open pull request, or from its branch once that is pushed, and otherwise starts it again from the base; once it has used its resumes, it sends the run stuck instead. After the session has reported its pull request, as while the gate or the checks run, the run goes stuck and waits for you, since no session is left to send a failure back to; only a gate that has already passed still marks the pull request ready when its checks pass.";

export const archiveKey = ["archive"] as const;

export const archiveOf = (workspace: string) => ({
  mutationKey: [...archiveKey, workspace],
  mutationFn: (force: boolean) => archiveWorkspace(workspace, force),
});

export function useArchive() {
  const client = useQueryClient();
  return useMemo(
    () => ({
      start: (workspace: string, force: boolean): Promise<Blockers | null> => {
        const observer = new MutationObserver(client, archiveOf(workspace));
        return observer.mutate(force).finally(() => observer.reset());
      },
      archiving: (workspace: string) => client.isMutating({ mutationKey: archiveOf(workspace).mutationKey }) > 0,
    }),
    [client],
  );
}

const underway = (m: Mutation) => m.state.status === "pending" || (m.state.status === "success" && m.state.data === null);

export function useLeaving(workspace: string): boolean {
  const leaving = useMutationState({
    filters: { mutationKey: archiveOf(workspace).mutationKey, predicate: underway },
  });
  return leaving.length > 0;
}

export function useArchiving(): string[] {
  return useMutationState({ filters: { mutationKey: archiveKey, predicate: underway }, select: (m) => String(m.options.mutationKey?.[1]) });
}

export function ArchiveDialog({
  workspace,
  machine,
  held,
  failed,
  onClose,
  onArchive,
}: {
  workspace: WorkspaceView;
  machine: Pick<MachineView, "name" | "status">;
  held?: Blockers;
  failed?: unknown;
  onClose: () => void;
  onArchive: (force: boolean) => void;
}) {
  const leaving = useLeaving(workspace.id);
  const unreachable = machine.status === "offline";
  const changes = useQuery({ ...changesQuery(workspace.id), enabled: !leaving && !unreachable, retry: false });
  const blockers = held ?? null;
  const shipping = useQuery({ ...shippingQuery(workspace.id), enabled: !leaving && !unreachable, retry: false });
  const unpushed = shipping.data?.unpushed ?? 0;
  const lost = changes.data?.files.filter((f) => f.uncommitted) ?? [];
  const lostOnly = blockers ? lost.filter((f) => !blockers.uncommitted.includes(f.path)) : lost;
  const terminals = rows(workspace);
  const records = useContext(FleetViewContext)?.state.records ?? [];
  const resumable = records.some((r) => r.kind === "session" && !r.deleted && r.body.workspace === workspace.id && !!r.body.conversation && !r.body.run);
  const cuts = terminals.some((r) => cut[r.glyph]);
  const risky = lost.length > 0 || unpushed > 0 || cuts || blockers !== null || changes.isError || shipping.isError;
  const [seen, setSeen] = useState(workspace.factory);
  if (!workspace.statusUnknown && workspace.factory !== seen) setSeen(workspace.factory);
  const known = workspace.statusUnknown ? seen : workspace.factory;
  const tended = builtByFactory(known) ? known : undefined;
  const [asked, setAsked] = useState(tended);
  if (tended && !asked) setAsked(tended);
  const asking = asked !== undefined && held === undefined && failed === undefined;
  const live = tended !== undefined;

  return (
    <Modal
      open
      wide
      onOpenChange={(open) => !open && onClose()}
      title={`Archive ${workspace.name}?`}
      description={
        <>
          Its terminals stop and its worktree is removed. Branch <Branch name={workspace.branch ?? ""} /> stays.
        </>
      }
    >
      <div className="mt-4 flex max-h-[min(60dvh,32rem)] flex-col gap-4 overflow-y-auto">
        {asking && <FactoryPart run={known ?? asked} live={live} onArchive={() => onArchive(false)} />}
        <Part
          title={
            <>
              Kept on <span className="font-mono tracking-normal normal-case">{workspace.branch ?? ""}</span>
            </>
          }
          tone="text-emerald-400"
          icon="M4 2.5v11M4 5.5c0 2 1.5 3 4 3h1.5M11.5 8.5a1.5 1.5 0 1 0 3 0 1.5 1.5 0 0 0-3 0"
        >
          {unreachable ? (
            <p className="text-xs text-neutral-500">
              {words.unreadable}. {machine.name} lists any work that would be lost before it archives.
            </p>
          ) : changes.isError ? (
            <p className="text-xs text-amber-300">{couldNot("read its changes", changes.error)} Anything not committed is lost with the worktree.</p>
          ) : !changes.data ? (
            <p className="text-xs text-neutral-600">Reading what it changed…</p>
          ) : changes.data.commits.length === 0 ? (
            <p className="text-xs text-neutral-500">No commits since {changes.data.base}: only the branch name stays.</p>
          ) : (
            <ul className="flex flex-col gap-0.5 text-xs">
              {changes.data.commits.slice(0, SHOWN).map((c) => (
                <li key={c.hash} className="flex min-w-0 items-baseline gap-2">
                  <span className="shrink-0 font-mono text-[11px] text-neutral-500">{c.hash}</span>
                  <span className="truncate text-neutral-200">{c.subject}</span>
                </li>
              ))}
              {changes.data.commits.length > SHOWN && <li className="text-neutral-500">and {plural(changes.data.commits.length - SHOWN, "older commit")}</li>}
            </ul>
          )}
          {shipping.isError ? (
            <p className="mt-1.5 text-xs text-amber-300">{couldNot("check what is not pushed", shipping.error)}</p>
          ) : unpushed > 0 ? (
            <p className="mt-1.5 text-xs text-amber-300">{plural(unpushed, "commit")} not pushed.</p>
          ) : (
            changes.data && lost.length === 0 && changes.data.files.length > 0 && <p className="mt-1.5 text-xs text-emerald-400">Every change is committed.</p>
          )}
        </Part>

        {lostOnly.length > 0 && (
          <Part title="Lost with the worktree" tone="text-amber-300" icon="M8 2.5l6 11H2zM8 6.5v3M8 11.5v.01" warn>
            <p className="mb-1 text-xs text-neutral-400">{plural(lostOnly.length, "file")} with work not committed:</p>
            <ul className="flex flex-col gap-0.5 font-mono text-xs">
              {lostOnly.map((f) => (
                <Lost key={f.path} file={f} />
              ))}
            </ul>
          </Part>
        )}

        <Part title="Stops" tone="text-neutral-300" icon="M8 2.5v5M4.8 4.6a4.8 4.8 0 1 0 6.4 0">
          {terminals.length === 0 ? (
            <p className="text-xs text-neutral-500">No terminals.</p>
          ) : (
            <ul className="flex flex-col gap-0.5 text-sm">
              {terminals.map((r) => (
                <li key={r.terminal} className={`flex min-w-0 items-center gap-2.5 ${quietGlyph(r.glyph) ? "text-neutral-500" : "text-neutral-200"}`}>
                  <StateGlyph glyph={r.glyph} />
                  <Named name={r.name} title={r.title} />
                  <StateLabel of={r} className={`shrink-0 text-xs ${glyphText[r.glyph]}`} />
                  {cut[r.glyph] && <span className="shrink-0 rounded bg-amber-400/15 px-1.5 text-[11px] text-amber-300">{cut[r.glyph]}</span>}
                </li>
              ))}
            </ul>
          )}
        </Part>

        {blockers && (
          <Part title={LOSING} tone="text-red-400" icon="M8 2.5l6 11H2zM8 6.5v3M8 11.5v.01" warn>
            <BlockerLines blockers={blockers} branch={workspace.branch ?? ""} />
          </Part>
        )}

        {resumable && <p className="text-xs text-neutral-400">Its sessions can be resumed for 7 days. Uncommitted files are still lost.</p>}
      </div>
      {failed !== undefined && (
        <p role="alert" className="mt-3 text-xs text-red-400">
          {couldNot(`archive ${workspace.name}`, failed)}
        </p>
      )}
      <div className="mt-5 flex justify-end gap-2">
        {asking ? (
          <Dialog.Close autoFocus className={primaryButton}>
            {live ? "Leave it running" : "Close"}
          </Dialog.Close>
        ) : (
          <>
            <Dialog.Close className={button}>Cancel</Dialog.Close>
            <button type="button" onClick={() => onArchive(blockers !== null)} className={risky ? dangerButton : primaryButton}>
              {blockers ? "Archive anyway" : "Archive"}
            </button>
          </>
        )}
      </div>
    </Modal>
  );
}

function FactoryPart({ run, live, onArchive }: { run: FactoryRun; live: boolean; onArchive: () => void }) {
  const [ending, setEnding] = useState(false);
  const next = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (ending) next.current?.focus();
  }, [ending]);
  const stage = live || run.held ? runStage(run) : undefined;
  return (
    <Part title="Factory run" tone="text-sky-300" icon="M2.5 13.5v-7l3.5 2.5V6.5l3.5 2.5V3h4v10.5z">
      <p className="flex flex-wrap items-baseline gap-x-2 text-xs">
        {run.url && run.issue !== undefined ? (
          <a href={run.url} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
            {issueShown(run.issue)}
          </a>
        ) : (
          <span className="text-neutral-200">{typeof run.issue === "string" ? run.issue : run.run}</span>
        )}
        {stage && <span className="text-neutral-300">{stage.label}</span>}
      </p>
      {live ? (
        <>
          <p className="mt-1 text-xs text-neutral-300">
            The factory is still running this. It ends the session and archives this workspace itself after the run's gate passes, or when the run ends. You don&apos;t need to archive it.
          </p>
          <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
            {run.issue !== undefined && <Stop run={run.run} issue={run.issue} label="Stop the run instead" />}
            {!ending && (
              <button type="button" onClick={() => setEnding(true)} className="text-neutral-400 underline underline-offset-2 hover:text-neutral-200">
                Archive anyway…
              </button>
            )}
          </div>
        </>
      ) : (
        <p className="mt-1 text-xs text-neutral-300">
          The run is no longer live, so the factory no longer looks after this workspace. Close this and archive it again to see what archiving does now.
        </p>
      )}
      {live && ending && (
        <div className="mt-2 rounded-lg border border-red-400/30 bg-red-400/5 px-3 py-2">
          <p ref={next} tabIndex={-1} className="text-xs text-neutral-200 outline-none">
            {RUN_NEXT}
          </p>
          <div className="mt-2">
            <button type="button" onClick={onArchive} className={dangerButton}>
              End the run and archive
            </button>
          </div>
        </div>
      )}
    </Part>
  );
}

export function BlockerLines({ blockers, branch }: { blockers: Blockers; branch: string }) {
  return (
    <>
      {blockers.factory_sessions.length > 0 && <p className="text-xs text-neutral-300">A factory build is running here. Archiving ends it.</p>}
      {blockers.detached && (
        <p className="text-xs text-neutral-300">
          Its folder is no longer a git worktree, so what is in it can't be checked. Archive anyway deletes the folder; branch <Branch name={branch} /> stays.
        </p>
      )}
      <Held title="Uncommitted files" items={blockers.uncommitted} />
      <Held title="Unpushed commits" items={blockers.unpushed} />
      <Held title="Submodules" items={blockers.submodules} />
    </>
  );
}

function Branch({ name }: { name: string }) {
  return <code className="rounded bg-neutral-800 px-1 font-mono text-xs text-neutral-200">{name}</code>;
}

function Part({ title, tone, icon, warn, children }: { title: ReactNode; tone: string; icon: string; warn?: boolean; children: ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className={warn ? "rounded-lg border border-amber-400/30 bg-amber-400/5 px-3 py-2.5" : ""}>
      <h3 id={id} className={`mb-1.5 flex items-center gap-1.5 text-[11px] font-semibold tracking-wider uppercase ${tone}`}>
        <svg viewBox="0 0 16 16" className="size-3.5 shrink-0" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d={icon} />
        </svg>
        {title}
      </h3>
      {children}
    </section>
  );
}

function Lost({ file }: { file: FileChange }) {
  const { dir, name } = splitPath(file.path);
  return (
    <li className="flex min-w-0 items-baseline gap-2" title={file.path}>
      <span className="min-w-0 flex-1 truncate">
        <span className="text-neutral-500">{dir}</span>
        <span className="text-neutral-200">{name}</span>
      </span>
      {file.status === "untracked" ? (
        <span className="shrink-0 text-[11px] text-amber-300">new</span>
      ) : (
        file.added !== null && (
          <span className="shrink-0 text-[11px]">
            <span className="text-emerald-400">+{file.added}</span> <span className="text-red-400">−{file.removed}</span>
          </span>
        )
      )}
    </li>
  );
}

function Held({ title, items }: { title: string; items: string[] }) {
  if (items.length === 0) return null;
  return (
    <div className="mt-1">
      <h4 className="text-xs text-neutral-400">{title}</h4>
      <ul className="font-mono text-xs text-neutral-200">
        {items.map((item) => (
          <li key={item}>{item}</li>
        ))}
      </ul>
    </div>
  );
}
