import { useMutation } from "@tanstack/react-query";
import { useState } from "react";
import { renameSession } from "./api";
import { NameField } from "./NameField";
import { useTerminalActions, type Place } from "./TerminalMenu";

export function useRenaming(terminal: string, place: Place) {
  const at = useTerminalActions();
  if (!at) return undefined;
  return {
    editing: at.renaming?.terminal === terminal && at.renaming.place === place,
    start: () => at.rename(terminal, place),
    stop: at.stopRenaming,
  };
}

export function SessionNameField({ session, name, onClose, inline, className }: { session: string; name: string; onClose: () => void; inline?: boolean; className?: string }) {
  const [text, setText] = useState(name);
  const rename = useMutation({ mutationFn: (next: string) => renameSession(session, next), onSuccess: onClose });
  const changed = text.trim() !== name.trim();
  const save = () => {
    if (!changed) return onClose();
    if (!rename.isPending) rename.mutate(text.trim());
  };
  return (
    <NameField
      label="Session name"
      placeholder="Name this session"
      text={text}
      onText={setText}
      busy={rename.isPending}
      error={rename.isError ? rename.error.message : undefined}
      onSave={save}
      onCancel={onClose}
      onLeave={() => {
        if (!changed) onClose();
        else if (!rename.isError) save();
      }}
      inline={inline}
      className={className}
    />
  );
}
