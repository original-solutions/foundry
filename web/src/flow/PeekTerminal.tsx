import { useMemo } from "react";
import type { MachineView } from "../fleet";
import { TerminalPane, type KeptScreen } from "../TerminalPane";
import type { FlowTerminal } from "./place";

export const onThis = (machine: MachineView | undefined, here: string | undefined) => machine !== undefined && machine.id === here;

export function PeekTerminal({ terminal, name, here, readOnly, kept, resumeOnRow }: { terminal: FlowTerminal; name: string; here: string | undefined; readOnly: boolean; kept?: KeptScreen; resumeOnRow?: boolean }) {
  const local = terminal.kind !== "session" || terminal.relay !== true;
  const shown = kept?.name;
  const workspace = kept?.workspace;
  const still = useMemo(() => (shown === undefined || workspace === undefined ? undefined : { name: shown, workspace }), [shown, workspace]);
  return (
    <TerminalPane
      id={terminal.terminal}
      running={terminal.kind === "shell" ? terminal.state === "running" : undefined}
      name={name}
      command={terminal.kind === "shell"}
      here={local && onThis(terminal.machine, here)}
      workspace={local && terminal.kind === "session" ? terminal.workspace : undefined}
      changesOf={local ? terminal.workspace : undefined}
      look="flow"
      readOnly={readOnly}
      kept={still}
      resumeOnRow={resumeOnRow}
    />
  );
}
