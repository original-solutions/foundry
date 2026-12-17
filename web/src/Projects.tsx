import { useRef } from "react";
import type { Project, ProjectHost } from "./api";
import { FACTORY_OFF, useProjectFactory } from "./factory";
import { ProjectFactoryControls } from "./FactorySettings";
import { button, Modal } from "./Modal";
import { useRemoval } from "./projectApi";
import { AddProjectForm, RemoveButtons, RemoveRefusal } from "./SettingsProjects";

export function Projects({
  open,
  onOpenChange,
  projects,
  onAdded,
  hosts,
  vimsLogin,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  projects: Project[];
  onAdded: (id: string) => void;
  hosts?: Record<string, ProjectHost>;
  vimsLogin?: string;
}) {
  const factories = useProjectFactory();
  const removal = useRemoval();
  const name = useRef<HTMLInputElement>(null);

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
      onOpenAutoFocus={(event) => {
        if (!name.current) return;
        event.preventDefault();
        name.current.focus();
      }}
      onEscapeKeyDown={(event) => {
        if (removal.confirming === null || removal.remove.isPending) return;
        event.preventDefault();
        removal.setConfirming(null);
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
                  <p className="truncate font-medium text-neutral-100" title={p.name}>
                    {p.name}
                  </p>
                  <p className="truncate font-mono text-xs text-neutral-500" title={p.repo}>
                    {p.repo}
                  </p>
                </div>
                <RemoveButtons project={p} removal={removal} />
              </div>
              {factories ? (
                <ProjectFactoryControls project={p} factory={factories[p.id] ?? FACTORY_OFF} host={hosts?.[p.id]} vimsLogin={vimsLogin} />
              ) : (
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
