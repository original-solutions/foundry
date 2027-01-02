import type { MachineView } from "../fleet";
import { TerminalPane } from "../TerminalPane";
import type { FlowTerminal } from "./place";

export const onThis = (machine: MachineView | undefined, here: string | undefined) => machine !== undefined && machine.id === here;

export function PeekTerminal({ terminal, name, here, readOnly, resumeOnRow }: { terminal: FlowTerminal; name: string; here: string | undefined; readOnly: boolean; resumeOnRow?: boolean }) {
  const local = terminal.kind !== "session" || terminal.relay !== true;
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
      resumeOnRow={resumeOnRow}
    />
  );
}
