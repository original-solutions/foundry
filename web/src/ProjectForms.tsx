import { useMutation } from "@tanstack/react-query";
import { useEffect, useRef, useState, type FormEvent, type ReactNode, type Ref } from "react";
import type { Project } from "./api";
import { button, dangerButton, field, inlineField, primaryButton } from "./Modal";
import { Words } from "./AddAccount";
import { addProject, newId, repoUnread, type Removal, type Renaming } from "./projectApi";

export function RemoveButtons({ project, removal }: { project: Project; removal: Removal }) {
  const { confirming, setConfirming, remove } = removal;
  return confirming === project.id ? (
    <>
      <button type="button" onClick={() => setConfirming(null)} disabled={remove.isPending} className={button}>
        Cancel
      </button>
      <button type="button" onClick={() => remove.mutate(project.id)} disabled={remove.isPending} className={dangerButton}>
        Remove from every machine
      </button>
    </>
  ) : (
    <button
      type="button"
      onClick={() => {
        remove.reset();
        setConfirming(project.id);
      }}
      disabled={remove.isPending}
      aria-label={`Remove ${project.name}`}
      className={button}
    >
      Remove
    </button>
  );
}

export function RemoveRefusal({ project, removal }: { project: Project; removal: Removal }) {
  const { remove } = removal;
  if (!remove.isError || remove.variables !== project.id) return null;
  return (
    <p role="alert" className="mt-1 text-xs text-(--set-err)">
      {remove.error.message}
    </p>
  );
}

export function RenameForm({ project, renaming }: { project: Project; renaming: Renaming }) {
  const [name, setName] = useState(project.name);
  const { rename, setRenaming } = renaming;
  const save = (event: FormEvent) => {
    event.preventDefault();
    rename.mutate({ id: project.id, name });
  };
  return (
    <form onSubmit={save} className="flex gap-1.5">
      <input aria-label={`Name for ${project.name}`} value={name} onChange={(event) => setName(event.target.value)} autoFocus className={`${inlineField} w-48 font-sans text-xs`} />
      <button type="button" onClick={() => setRenaming(null)} disabled={rename.isPending} className={button}>
        Cancel
      </button>
      <button type="submit" disabled={rename.isPending} className={primaryButton}>
        Save
      </button>
    </form>
  );
}

export function RenameRefusal({ project, renaming }: { project: Project; renaming: Renaming }) {
  const { rename } = renaming;
  if (!rename.isError || rename.variables.id !== project.id) return null;
  return (
    <p role="alert" className="mt-1 text-xs text-(--set-err)">
      {rename.error.message}
    </p>
  );
}

export function AddProjectForm({
  onAdded,
  className,
  heading,
  nameRef,
  children,
}: {
  onAdded: (id: string) => void;
  className: string;
  heading?: ReactNode;
  nameRef?: Ref<HTMLInputElement>;
  children?: ReactNode;
}) {
  const [name, setName] = useState("");
  const [repo, setRepo] = useState("");
  const pendingId = useRef<string | null>(null);
  const asking = useRef<AbortController | null>(null);
  useEffect(() => () => asking.current?.abort(), []);
  const add = useMutation({
    mutationFn: addProject,
    onSuccess: (id) => {
      setName("");
      setRepo("");
      pendingId.current = null;
      onAdded(id);
    },
  });
  const unread = repoUnread(add.error);
  const ready = name.trim() !== "" && repo.trim() !== "" && !add.isPending;

  const typed = (set: (value: string) => void) => (value: string) => {
    pendingId.current = null;
    if (add.isError) add.reset();
    set(value);
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!ready) return;
    pendingId.current ??= newId();
    asking.current = new AbortController();
    add.mutate({ name: name.trim(), repo: repo.trim(), id: pendingId.current, anyway: unread, signal: asking.current.signal });
  };

  return (
    <form onSubmit={submit} className={`${className} space-y-3`}>
      {heading}
      <label className="block text-xs text-(--set-muted)">
        Name
        <input ref={nameRef} name="name" autoComplete="off" spellCheck={false} disabled={add.isPending} value={name} onChange={(e) => typed(setName)(e.target.value)} placeholder="foundry" className={field} />
      </label>
      <label className="block text-xs text-(--set-muted)">
        Repo URL
        <input
          name="repo"
          autoComplete="off"
          spellCheck={false}
          disabled={add.isPending}
          value={repo}
          onChange={(e) => typed(setRepo)(e.target.value)}
          placeholder="https://github.com/org/repo"
          className={`${field} font-mono`}
        />
      </label>
      <p aria-live="polite" className="min-h-4 text-xs text-(--set-muted)">
        {add.isPending && `Adding ${name.trim()} to the fleet…`}
      </p>
      {add.isError && (
        <p role="alert" className="text-xs text-(--set-err)">
          <Words>{add.error.message}</Words>
        </p>
      )}
      <div className="flex justify-end gap-2">
        {children}
        <button type="submit" disabled={!ready} className={primaryButton}>
          {unread ? "Add anyway" : "Add"}
        </button>
      </div>
    </form>
  );
}
