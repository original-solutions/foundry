import { Dialog } from "radix-ui";
import { useRef, type MutableRefObject } from "react";
import type { MachineHeld, Project, SharedSettings, When } from "./api";
import { Composer, useCreateWorkspace } from "./Composer";
import { SparkIcon } from "./FirstPrompt";
import { useReturnFocus } from "./Modal";
import type { WorkspaceView } from "./fleet";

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
  settings?: SharedSettings;
  held?: MachineHeld;
  onCreated: (session: string) => void;
  close: () => void;
  backRef: MutableRefObject<() => boolean>;
}) {
  const launch = useCreateWorkspace();
  return (
    <div className="space-y-4">
      <div className="space-y-1.5 px-1">
        <Dialog.Title className="flex items-center gap-1.5 text-xs font-semibold tracking-[0.2em] text-neutral-400 uppercase">
          <SparkIcon className="size-3.5 text-emerald-400" />
          New task
        </Dialog.Title>
        <h2 className="text-xl font-semibold tracking-tight text-neutral-50 sm:text-2xl">
          <label htmlFor="new-task">What should Claude work on?</label>
        </h2>
        <Dialog.Description className="text-neutral-400">A branch and a folder of its own, with Claude Code at work in it.</Dialog.Description>
        {note && (
          <p role="status" className="text-amber-200">
            {note}
          </p>
        )}
      </div>
      <Composer
        id="new-task"
        projects={projects}
        workspaces={workspaces}
        launch={launch}
        initialTask={task}
        initialMachine={machine}
        initialFiles={files}
        initialRepeat={repeat}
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
      />
    </div>
  );
}
