import { useRef } from "react";
import type { Project } from "./api";
import { FACTORY_OFF, useProjectFactory } from "./factory";
import { ProjectFactoryControls } from "./FactorySettings";
import { button, Modal } from "./Modal";
import { useRemoval } from "./projectApi";
import { AddProjectForm, RemoveButtons, RemoveRefusal } from "./SettingsProjects";

/**
 * The fleet's projects, each with its repo as the settings show it (any password hidden) and a
 * Remove button that asks once more before it sends, and a form that adds one. A change shows
 * once it arrives in the settings, on every machine. A refused add keeps what was typed and says
 * why under the form; a refused remove says why beside its project. An add sent again with
 * nothing retyped goes under the same id, so an add whose answer came too late is not made twice.
 * Each project also has its factory controls: a switch, the GitHub login it acts as and a pause,
 * as the settings last sent them (read from the factory context, so opening the dialog fetches
 * nothing), and only once the settings have arrived; a refused change says why beside the row. Closing the dialog clears what was typed and
 * every refusal. `onAdded` is given each new project's id. Its Add form and Remove are Settings →
 * Projects', the main place to manage projects.
 */
export function Projects({
  open,
  onOpenChange,
  projects,
  onAdded,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  projects: Project[];
  onAdded: (id: string) => void;
}) {
  const factories = useProjectFactory();
  const removal = useRemoval();
  const name = useRef<HTMLInputElement>(null);

  // The Add form is inside the dialog's content, so closing it clears what was typed and its refusal.
  const change = (next: boolean) => {
    if (!next) {
      removal.setConfirming(null);
      removal.remove.reset();
    }
    onOpenChange(next);
  };

  return (
    <Modal
      open={open}
      onOpenChange={change}
      wide
      // The keyboard starts in the Add form's Name: left to the dialog, it lands on the first project's Remove. An
      // autoFocus on the field loses to the dialog's own focus when Projects opens over New task, so it is placed here.
      onOpenAutoFocus={(event) => {
        if (!name.current) return;
        event.preventDefault();
        name.current.focus();
      }}
      title="Projects"
      description="A project is a repo and a name, shared by every machine. A machine clones it the first time it hosts a workspace for it."
    >
      {projects.length === 0 ? (
        <p className="mt-4 text-neutral-500">No projects yet.</p>
      ) : (
        <ul className="mt-4 divide-y divide-neutral-800 rounded-lg border border-neutral-800">
          {projects.map((p) => (
            <li key={p.id} aria-label={p.name} className="px-3 py-2">
              <div className="flex items-center gap-3">
                <div className="min-w-0 flex-1">
                  <p className="truncate font-medium text-neutral-100">{p.name}</p>
                  <p className="truncate font-mono text-xs text-neutral-500" title={p.repo}>
                    {p.repo}
                  </p>
                </div>
                <RemoveButtons project={p} removal={removal} />
              </div>
              {factories ? (
                <ProjectFactoryControls project={p} factory={factories[p.id] ?? FACTORY_OFF} />
              ) : (
                // Before the settings arrive the factory setting is unknown: a change built from a guess would overwrite it.
                <p className="mt-2 text-xs text-neutral-500">The factory setting shows once the daemon&apos;s settings arrive.</p>
              )}
              <RemoveRefusal project={p} removal={removal} />
            </li>
          ))}
        </ul>
      )}

      <AddProjectForm onAdded={onAdded} className="mt-5" nameRef={name}>
        <button type="button" onClick={() => change(false)} className={button}>
          Close
        </button>
      </AddProjectForm>
    </Modal>
  );
}
