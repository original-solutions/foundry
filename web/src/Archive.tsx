import { MutationObserver, useMutationState, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Dialog } from "radix-ui";
import { ApiError, archiveWorkspace, type Blockers, type FileChange } from "./api";
import { changesQuery } from "./ChangesPanel";
import { splitPath } from "./changes";
import { Stop } from "./FactoryStop";
import { builtByFactory, rows, runStage, type FactoryRun, type MachineView, type WorkspaceView } from "./fleet";
import { couldNot, plural, words, type Glyph } from "./labels";
import { button, dangerButton, Modal, primaryButton } from "./Modal";
import { Named } from "./Now";
import { glyphText, StateGlyph, StateLabel } from "./StateGlyph";

/** The commits shown before the older ones are counted. */
const SHOWN = 5;

/** What stopping a terminal in this state cuts short. */
const cut: Partial<Record<Glyph, string>> = {
  working: "stops mid-turn",
  starting: "stops before it starts",
  waiting: "stops without your answer",
};

/**
 * What the run does once its build workspace is archived (factory/runs/resume.rs and gating.rs).
 * Its session gone before it reported its pull request is an interruption: resumed in a new
 * workspace from the open pull request's head, else the run's branch when it is on origin, else
 * a new branch from the base (resume.rs), or stuck once the run's resumes are used. Gone after,
 * while the gate or the checks run (the stage reads Gate), the gate goes stuck with
 * `session-gone` wherever it would next need the session, which a recorded pass whose checks
 * then pass does not.
 */
const RUN_NEXT =
  "Archiving ends the factory's session. While the session is still at work, before it has reported its pull request, the factory resumes the run in a new workspace from its open pull request, or from its branch once that is pushed, and otherwise starts it again from the base; once it has used its resumes, it sends the run stuck instead. After the session has reported its pull request, as while the gate or the checks run, the run goes stuck and waits for you, since no session is left to send a failure back to; only a gate that has already passed still marks the pull request ready when its checks pass.";

/** The key every archive's mutation starts with, to find them all. */
export const archiveKey = ["archive"] as const;

/** Archiving `workspace`: one mutation per workspace, so every view can see it under way or done. */
export const archiveOf = (workspace: string) => ({
  mutationKey: [...archiveKey, workspace],
  mutationFn: (force: boolean) => archiveWorkspace(workspace, force),
});

/**
 * Starts archiving a workspace apart from any view, under `archiveOf`'s key, so the dialog that
 * asked can close at once and every view sees the archive under way (`useLeaving`). Answers what
 * the daemon held it up for, or null once archived; `archiving(workspace)` says whether one runs.
 */
export function useArchive() {
  const client = useQueryClient();
  return {
    start: (workspace: string, force: boolean): Promise<Blockers | null> => {
      // An observer of its own, let go once answered, so the mutation is collected as one with no view.
      const observer = new MutationObserver(client, archiveOf(workspace));
      return observer.mutate(force).finally(() => observer.reset());
    },
    archiving: (workspace: string) => client.isMutating({ mutationKey: archiveOf(workspace).mutationKey }) > 0,
  };
}

/**
 * Whether `workspace` is being archived from this page, or was. Its worktree is going or gone,
 * so its changes are not read or shown: a read mid-archive would see its files as deleted.
 */
export function useLeaving(workspace: string): boolean {
  const leaving = useMutationState({
    filters: { mutationKey: archiveOf(workspace).mutationKey, predicate: (m) => m.state.status === "pending" || (m.state.status === "success" && m.state.data === null) },
  });
  return leaving.length > 0;
}

/**
 * Asks before archiving `workspace`, and shows what archiving it means before anything is sent:
 * the commits that stay on its branch, the uncommitted files that go with the worktree, and every
 * terminal that stops, with a turn it would cut short. Its changes are read once, as the changes
 * sheet reads them, or the daemon's reason they cannot be. Confirming asks `onArchive` to archive,
 * which runs apart from the dialog. The daemon still decides: when it held the last archive up,
 * the dialog is shown again with what would be lost (`held`), with a folder that is no longer a git
 * worktree said so, and a factory build that runs there said so too, and Archive anyway forces it;
 * when the last archive failed, it says why (`failed`).
 *
 * For a workspace a live factory run builds in (`builtByFactory`), the dialog first says, above
 * everything else, that the factory archives it itself, naming the run's issue and stage. Its
 * footer button is Leave it running, which has the keyboard and closes it; the run can be stopped
 * there as the Factory view stops one (`Stop`); and Archive anyway…, a link-like text button,
 * shows what the run does next (`RUN_NEXT`) and End the run and archive, which asks for the
 * unforced archive. A dialog that has asked keeps its shape while open, so no button under the
 * pointer turns into Archive: a run stopped, held up or gone meanwhile is said to be no longer
 * live, with its new stage, and Leave it running becomes Close; while its status is not known
 * (`statusUnknown`), the run stays as last seen. One opened as today's asks once a
 * live run shows up, as when the factory status arrives late. Once the daemon held that archive
 * up, or it failed, the dialog is today's.
 *
 * For a workspace on another machine than `here`, the one serving the UI, its changes are not read:
 * that read answers only for this machine's workspaces. The dialog says so, still lists the
 * terminals that stop, and relies on the owning machine, which the daemon carries the archive to,
 * to refuse when work would be lost. While `here` is not known, the changes are read as for this machine.
 */
export function ArchiveDialog({
  workspace,
  machine,
  here,
  held,
  failed,
  onClose,
  onArchive,
}: {
  workspace: WorkspaceView;
  /** The machine that owns the workspace. */
  machine: Pick<MachineView, "id" | "name">;
  /** The machine serving the UI, once known. */
  here?: string;
  /** What the daemon held the last archive up for. */
  held?: Blockers;
  /** Why the last archive failed. */
  failed?: unknown;
  onClose: () => void;
  /** Archives the workspace, forced once the daemon held it up. */
  onArchive: (force: boolean) => void;
}) {
  const leaving = useLeaving(workspace.id);
  const elsewhere = here !== undefined && machine.id !== here;
  const changes = useQuery({ ...changesQuery(workspace.id), enabled: !leaving && !elsewhere, retry: false });
  const blockers = held ?? null;
  const lost = changes.data?.files.filter((f) => f.uncommitted) ?? [];
  const terminals = rows(workspace);
  const cuts = terminals.some((r) => cut[r.glyph]);
  const risky = lost.length > 0 || cuts || blockers !== null;
  // The run as the last known status showed it. A status not known (a resend of the fleet drops
  // every status until they follow, and one no longer believed stays so) is no news: the run
  // stays as last seen, as alerts.ts keeps such a session tended.
  const [seen, setSeen] = useState(workspace.factory);
  if (!workspace.statusUnknown && workspace.factory !== seen) setSeen(workspace.factory);
  const known = workspace.statusUnknown ? seen : workspace.factory;
  const tended = builtByFactory(known) ? known : undefined;
  // A live run's workspace asks first whether to leave it to the factory, until an archive was sent.
  // Once asked, it asks while open (only ever toward asking), so its buttons do not change under the pointer.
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
              {/* The heading is set in capitals; a branch name is not, as git knows it by its case. */}
              Kept on <span className="font-mono tracking-normal normal-case">{workspace.branch ?? ""}</span>
            </>
          }
          tone="text-emerald-400"
          icon="M4 2.5v11M4 5.5c0 2 1.5 3 4 3h1.5M11.5 8.5a1.5 1.5 0 1 0 3 0 1.5 1.5 0 0 0-3 0"
        >
          {elsewhere ? (
            <p className="text-xs text-neutral-500">
              {words.unreadable}. {machine.name} lists any work that would be lost before it archives.
            </p>
          ) : changes.isError ? (
            // The daemon says why it could not read them, as for a folder that is no longer a git worktree.
            // #323: any refusal's message (a 500's too) shows in place of words.unreadable.
            <p className="text-xs text-neutral-500">{changes.error instanceof ApiError ? changes.error.message.trim().replace(/\.$/, "") : words.unreadable}.</p>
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
          {changes.data && lost.length === 0 && changes.data.files.length > 0 && <p className="mt-1.5 text-xs text-emerald-400">Every change is committed.</p>}
        </Part>

        {lost.length > 0 && (
          <Part title="Lost with the worktree" tone="text-amber-300" icon="M8 2.5l6 11H2zM8 6.5v3M8 11.5v.01" warn>
            <p className="mb-1 text-xs text-neutral-400">{plural(lost.length, "file")} with work not committed:</p>
            <ul className="flex flex-col gap-0.5 font-mono text-xs">
              {lost.map((f) => (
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
                <li key={r.terminal} className={`flex min-w-0 items-center gap-2.5 ${r.glyph === "done" || r.glyph === "away" ? "text-neutral-500" : "text-neutral-200"}`}>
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
          <Part title="Archiving now would lose this work" tone="text-red-400" icon="M8 2.5l6 11H2zM8 6.5v3M8 11.5v.01" warn>
            {blockers.factorySessions.length > 0 && <p className="text-xs text-neutral-300">A factory build is running here. Archiving ends it.</p>}
            {blockers.detached && (
              <p className="text-xs text-neutral-300">
                Its folder is no longer a git worktree, so what is in it can't be checked. Archive anyway deletes the folder; branch <Branch name={workspace.branch ?? ""} /> stays.
              </p>
            )}
            <Held title="Uncommitted files" items={blockers.uncommitted} />
            <Held title="Unpushed commits" items={blockers.unpushed} />
            <Held title="Submodules" items={blockers.submodules} />
          </Part>
        )}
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

/**
 * The factory part of a live run's archive dialog: the run's issue and stage, that the factory
 * archives the workspace itself, Stop the run instead, and Archive anyway…, which shows what the
 * run does next and End the run and archive (`onArchive`). The line takes the keyboard as it
 * shows, since the text button that showed it is gone. A run no longer `live` (stopped, held up or
 * gone while the dialog is open) is said to be so, with no Stop and no archive here.
 */
function FactoryPart({ run, live, onArchive }: { run: FactoryRun; live: boolean; onArchive: () => void }) {
  const [ending, setEnding] = useState(false);
  const next = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (ending) next.current?.focus();
  }, [ending]);
  // A run gone from the view has no stage now; the one it had when the dialog asked is stale.
  const stage = live || run.held ? runStage(run) : undefined;
  return (
    <Part title="Factory run" tone="text-sky-300" icon="M2.5 13.5v-7l3.5 2.5V6.5l3.5 2.5V3h4v10.5z">
      <p className="flex flex-wrap items-baseline gap-x-2 text-xs">
        {run.url && run.issue !== undefined ? (
          <a href={run.url} target="_blank" rel="noreferrer" className="text-sky-300 hover:underline">
            #{run.issue}
          </a>
        ) : (
          <span className="text-neutral-200">{run.run}</span>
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

/** A branch's name, as code. */
function Branch({ name }: { name: string }) {
  return <code className="rounded bg-neutral-800 px-1 font-mono text-xs text-neutral-200">{name}</code>;
}

/** One part of the dialog: a small heading with its icon, then what it says. */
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
