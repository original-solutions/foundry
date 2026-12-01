import { Dialog } from "radix-ui";
import { useRef } from "react";
import type { Project } from "./api";
import { Composer, useCreateWorkspace } from "./Composer";
import { SparkIcon } from "./FirstPrompt";
import { useReturnFocus } from "./Modal";
import type { WorkspaceView } from "./fleet";

/**
 * The New task dialog: the first run's task box, open over whatever is on screen, so a workspace
 * is made the same way from the sidebar, the jump palette, the board and the first run. The task
 * names the workspace and its branch; with no task, a typed name makes a workspace with Claude
 * idle in it. Start hands the session to `onCreated` and closes, unless the daemon has something
 * to say about the workspace's setup. The machines view opens it set to a machine. Its Repeat
 * schedules the task instead of starting it, and the dialog stays to say when it runs next. Images
 * and other files are attached with the paperclip, pasted into the task box or dropped on the
 * dialog, and are sent to the new workspace with the task. A phone's share opens it with the shared
 * text as the task and the shared files attached, or with a line saying the share is gone.
 */
export function NewTask({
  projects,
  workspaces,
  open,
  onOpenChange,
  task = "",
  machine = "",
  files,
  note,
  onCreated,
}: {
  projects: Project[];
  /** The workspaces open now, so a name a project already has is never sent. */
  workspaces: WorkspaceView[];
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The task it opens with, as typed in the jump palette. */
  task?: string;
  /** The machine it opens set to: empty for this machine, `"choose"`, or another machine's id. */
  machine?: string;
  /** The files it opens with attached, as a phone's share hands them over. */
  files?: File[];
  /** A line it opens with above the task box, as when the share it was opened for is gone. */
  note?: string;
  /** Called with the new session's id once it has started, so the layout can open it. */
  onCreated: (session: string) => void;
}) {
  // A started task opens its session, which takes the keyboard; otherwise closing gives it back to what opened the dialog.
  const started = useRef(false);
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
          className="fixed inset-x-2 top-2 z-50 mx-auto max-h-[calc(100dvh-1rem)] max-w-2xl overflow-y-auto rounded-2xl border border-neutral-700/70 bg-neutral-950 p-4 text-sm text-neutral-100 shadow-2xl shadow-black/60 sm:top-[12vh] sm:p-6"
        >
          {/* Mounted while open, so each opening starts from what it was given. */}
          <Body
            projects={projects}
            workspaces={workspaces}
            task={task}
            machine={machine}
            files={files}
            note={note}
            onCreated={(session) => {
              started.current = true;
              onCreated(session);
            }}
            close={() => onOpenChange(false)}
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
  onCreated,
  close,
}: {
  projects: Project[];
  workspaces: WorkspaceView[];
  task: string;
  machine: string;
  files?: File[];
  note?: string;
  onCreated: (session: string) => void;
  close: () => void;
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
        mode="page"
        id="new-task"
        projects={projects}
        workspaces={workspaces}
        launch={launch}
        initialTask={task}
        initialMachine={machine}
        initialFiles={files}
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
