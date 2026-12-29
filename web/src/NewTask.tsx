import { useNavigate, useSearch } from "@tanstack/react-router";
import { Dialog } from "radix-ui";
import { useCallback, useEffect, useRef, useState, type MutableRefObject } from "react";
import { agentLabel, providerLabel } from "./accounts";
import type { MachineHeld, Project, SharedSettings, When } from "./api";
import { Composer, useCreateWorkspace } from "./Composer";
import { SparkIcon } from "./FirstPrompt";
import { useReturnFocus } from "./Modal";
import type { WorkspaceView } from "./fleet";
import type { NewTaskFrom } from "./TerminalMenu";
import { readShare, SHARE_FAILED, SHARE_GONE } from "./share";

export function useNewTask({
  projects,
  workspaces,
  settings,
  held,
  onCreated,
}: {
  projects: Project[];
  workspaces: WorkspaceView[];
  settings?: SharedSettings;
  held?: MachineHeld;
  onCreated: (session: string) => void;
}) {
  const [create, setCreate] = useState<{ open: boolean; task: string; machine: string | undefined; files?: File[]; note?: string; share?: string; repeat?: When; project?: string; name?: string; pr?: number }>({ open: false, task: "", machine: undefined });
  const navigate = useNavigate();
  const openCreate = useCallback((task = "", machine?: string) => setCreate({ open: true, task, machine }), [setCreate]);
  const openTask = useCallback(({ project, task, name, pr }: NewTaskFrom) => setCreate({ open: true, task, machine: undefined, project, name, pr }), [setCreate]);
  const openSchedule = useCallback((repeat: When) => setCreate({ open: true, task: "", machine: undefined, repeat }), [setCreate]);
  const shared = useSearch({ from: "__root__", select: (search) => search.share });
  useEffect(() => {
    if (shared === undefined) return;
    let live = true;
    void readShare(shared).then((share) => {
      if (!live) return;
      if (share === "failed") return setCreate({ open: true, task: "", machine: undefined, note: SHARE_FAILED });
      setCreate(share === "gone" ? { open: true, task: "", machine: undefined, note: SHARE_GONE } : { open: true, task: share.task, machine: undefined, files: share.files, share: shared });
      void navigate({ to: ".", search: (search) => ({ ...search, share: undefined }), replace: true });
    });
    return () => {
      live = false;
    };
  }, [shared, navigate]);
  const dialog = (
    <NewTask
      projects={projects}
      workspaces={workspaces}
      open={create.open}
      onOpenChange={(open) => setCreate((c) => ({ ...c, open }))}
      task={create.task}
      machine={create.machine}
      files={create.files}
      note={create.note}
      share={create.share}
      repeat={create.repeat}
      project={create.project}
      name={create.name}
      pr={create.pr}
      settings={settings}
      held={held}
      onCreated={onCreated}
    />
  );
  return { openCreate, openSchedule, openTask, dialog };
}

export function NewTask({
  projects,
  workspaces,
  open,
  onOpenChange,
  task = "",
  machine,
  files,
  note,
  share,
  repeat,
  project,
  name,
  pr,
  settings,
  held,
  onCreated,
}: {
  projects: Project[];
  workspaces: WorkspaceView[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  task?: string;
  machine?: string;
  files?: File[];
  note?: string;
  share?: string;
  repeat?: When;
  project?: string;
  name?: string;
  pr?: number;
  settings?: SharedSettings;
  held?: MachineHeld;
  onCreated: (session: string) => void;
}) {
  const started = useRef(false);
  const back = useRef<() => boolean>(() => false);
  const focus = useReturnFocus(() => {
    const opened = started.current;
    started.current = false;
    return opened;
  });
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/60 backdrop-blur-[2px]" />
        <Dialog.Content
          {...focus}
          onEscapeKeyDown={(event) => back.current() && event.preventDefault()}
          className="fixed inset-x-2 top-2 z-50 mx-auto max-h-[calc(100dvh-1rem)] max-w-2xl overflow-y-auto rounded-2xl border border-neutral-700/70 bg-neutral-950 p-4 text-sm text-neutral-100 shadow-2xl shadow-black/60 sm:top-[12vh] sm:p-6"
        >
          <Body
            key={share}
            projects={projects}
            workspaces={workspaces}
            task={task}
            machine={machine}
            files={files}
            note={note}
            repeat={repeat}
            project={project}
            name={name}
            pr={pr}
            settings={settings}
            held={held}
            onCreated={(session) => {
              started.current = true;
              onCreated(session);
            }}
            close={() => onOpenChange(false)}
            backRef={back}
          />
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Body({
  projects,
  workspaces,
  task,
  machine,
  files,
  note,
  repeat,
  project,
  name,
  pr,
  settings,
  held,
  onCreated,
  close,
  backRef,
}: {
  projects: Project[];
  workspaces: WorkspaceView[];
  task: string;
  machine?: string;
  files?: File[];
  note?: string;
  repeat?: When;
  project?: string;
  name?: string;
  pr?: number;
  settings?: SharedSettings;
  held?: MachineHeld;
  onCreated: (session: string) => void;
  close: () => void;
  backRef: MutableRefObject<() => boolean>;
}) {
  const launch = useCreateWorkspace();
  return (
    <div className="space-y-4">
      <Composer
        id="new-task"
        projects={projects}
        workspaces={workspaces}
        launch={launch}
        initialTask={task}
        initialMachine={machine}
        initialFiles={files}
        initialRepeat={repeat}
        initialProject={project}
        initialName={name}
        initialPr={pr}
        settings={settings}
        held={held}
        backRef={backRef}
        onCreated={(session, warning) => {
          onCreated(session);
          if (!warning) close();
        }}
        doneLabel="Close"
        onDone={close}
        keep={false}
        schedulable
        attachable
        heading={(provider) => (
          <div className="space-y-1.5 px-1">
            <Dialog.Title className="flex items-center gap-1.5 text-xs font-semibold tracking-[0.2em] text-neutral-400 uppercase">
              <SparkIcon className="size-3.5 text-emerald-400" />
              New task
            </Dialog.Title>
            <h2 className="text-xl font-semibold tracking-tight text-neutral-50 sm:text-2xl">
              <label htmlFor="new-task">What should {providerLabel(provider)} work on?</label>
            </h2>
            <Dialog.Description className="text-neutral-400">A branch and a folder of its own, with {agentLabel(provider)} at work in it.</Dialog.Description>
            {note && (
              <p role="status" className="text-amber-200">
                {note}
              </p>
            )}
          </div>
        )}
      />
    </div>
  );
}
