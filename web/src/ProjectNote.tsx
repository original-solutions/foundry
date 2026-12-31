import type { ProjectsDraft } from "./useProjectsDraft";

export function ChangedNote({ line }: { line: string | undefined }) {
  return line ? <p className="mt-1 text-xs text-(--set-warn)">{line}</p> : null;
}

export function ProjectNote({ projectId, keys, draft }: { projectId: string; keys: string[]; draft: ProjectsDraft }) {
  const { refused, isStale, changedLine } = draft;
  const note = refused[projectId];
  const refusal = note?.key !== undefined && keys.includes(note.key) ? note.message : undefined;
  return refusal ? <p className="mt-1 text-xs text-(--set-err)">{refusal}</p> : <ChangedNote line={changedLine(keys.find(isStale) ?? keys[0])} />;
}
