import { useState } from "react";
import { useArchiving } from "../Archive";
import { locate, settledSessions, type WorkspaceView } from "../fleet";
import { useFleetView } from "../FleetView";
import { sessionEnded } from "../labels";
import { keepsScreen } from "../watched";
import { leadOf, rowLook } from "./cardText";
import type { FlowCard as Placed, FlowShadow, FlowTerminal } from "./place";

interface Shadow {
  workspace: string;
  number: number;
}

interface Watched {
  row: FlowTerminal;
  name: string;
  model?: string;
  at: number;
  workspace: string;
  shadow?: Shadow;
  settled?: boolean;
}

export interface KeptRow {
  terminal: string;
  name: string;
  model?: string;
  workspace: string;
  gone: boolean;
}

const over = (row: FlowTerminal) => (row.kind === "shell" ? row.state === "exited" : row.settled === true || sessionEnded(row.state));

const endedRow = (row: FlowTerminal): FlowTerminal => {
  if (row.kind === "shell") return { ...row, state: "exited" };
  return { ...row, since: undefined, state: row.state === "failed" ? "failed" : "finished" };
};

const put = (rows: FlowTerminal[], row: FlowTerminal, at: number) => [...rows.slice(0, at), row, ...rows.slice(at)];

const keeps = (row: FlowTerminal, workspace: WorkspaceView | undefined) =>
  row.kind === "session" || (workspace !== undefined && keepsScreen(workspace, row.terminal, undefined));

export function useOpenRow(card: Placed, own: FlowTerminal[]) {
  const { machines, state, now } = useFleetView();
  const archiving = useArchiving();
  const [chosen, setChosen] = useState<string>();
  const [watched, setWatched] = useState<Watched>();
  const shadows = card.shadows ?? [];
  const all = [...own, ...shadows.flatMap((shadow) => shadow.seats)];

  const found = watched && all.find((t) => t.terminal === watched.row.terminal);
  const session = watched?.row.kind === "session" ? watched.row.session : undefined;
  const resumed = session === undefined ? undefined : all.find((t) => t.kind === "session" && t.session === session && t.terminal !== watched?.row.terminal && !over(t));
  const settled = watched !== undefined && ((found?.kind === "session" && found.settled === true) || settledSessions(state.records, now).some((s) => s.terminal === watched.row.terminal));
  const gone = watched !== undefined && found === undefined;
  const stays =
    watched !== undefined &&
    !resumed &&
    (found ? over(found) : settled || locate(machines, watched.row.terminal) === undefined) &&
    (settled || !(watched.settled || (gone && archiving.includes(watched.row.workspace))));

  const pick = [resumed?.terminal, chosen, watched?.row.terminal].find((terminal) => all.some((t) => t.terminal === terminal));
  const open = stays ? watched.row.terminal : (pick ?? leadOf(card));
  const openRow = all.find((t) => t.terminal === open);

  let next: Watched | undefined;
  if (stays) next = settled && !watched.settled ? { ...watched, settled } : watched;
  else if (openRow && watched?.row === openRow) next = watched;
  else if (openRow && !(openRow.kind === "session" && openRow.settled)) {
    const workspace = card.workspaces.find((w) => w.workspace.id === openRow.workspace)?.workspace;
    const shadow = shadows.find((s) => s.seats.some((seat) => seat.terminal === openRow.terminal));
    if (keeps(openRow, workspace)) {
      const look = rowLook(openRow, card, now);
      next = {
        row: openRow,
        name: look.name,
        model: look.model,
        at: (shadow?.seats ?? own).findIndex((t) => t.terminal === openRow.terminal),
        workspace: workspace?.name ?? "",
        ...(shadow && { shadow: { workspace: shadow.workspace, number: shadow.number } }),
      };
    }
  }
  if (next !== watched) setWatched(next);
  if (resumed && chosen !== resumed.terminal) setChosen(resumed.terminal);

  const kept: KeptRow | undefined = stays && (settled || gone) ? { terminal: watched.row.terminal, name: watched.name, model: watched.model, workspace: watched.workspace, gone } : undefined;
  const missing = kept?.gone ? watched : undefined;
  const fill = (rows: FlowTerminal[]) => (missing ? put(rows, endedRow(missing.row), missing.at) : rows);
  const home = missing?.shadow;
  const sections: Pick<FlowShadow, "workspace" | "number" | "seats">[] = home && !shadows.some((s) => s.workspace === home.workspace) ? [...shadows, { ...home, seats: [] }].sort((a, b) => a.number - b.number) : shadows;
  return {
    open,
    kept,
    rows: missing && !home ? fill(own) : own,
    shadows: sections.map((s) => (home?.workspace === s.workspace ? { ...s, seats: fill(s.seats) } : s)),
    choose: (terminal: string) => {
      if (terminal === open) return;
      setWatched(undefined);
      setChosen(terminal);
    },
  };
}
