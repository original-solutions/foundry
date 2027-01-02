import { useState } from "react";
import { useArchiving } from "../Archive";
import { locate, settledSessions, type WorkspaceView } from "../fleet";
import { useFleetView } from "../FleetView";
import { sessionEnded } from "../labels";
import { keepsScreen, stillKept } from "../watched";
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
  review?: true;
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
  const reviewRows = card.review?.rows ?? [];
  const all = [...own, ...shadows.flatMap((shadow) => shadow.seats), ...reviewRows.flatMap((row) => row.session ?? [])];

  const found = watched && all.find((t) => t.terminal === watched.row.terminal);
  const session = watched?.row.kind === "session" ? watched.row.session : undefined;
  const resumed = session === undefined ? undefined : all.find((t) => t.kind === "session" && t.session === session && t.terminal !== watched?.row.terminal && !over(t));
  const settled = watched !== undefined && ((found?.kind === "session" && found.settled === true) || settledSessions(state.records, now).some((s) => s.terminal === watched.row.terminal));
  const gone = watched !== undefined && found === undefined;
  const at = watched && locate(machines, watched.row.terminal)?.workspace;
  const ran = [...(at?.sessions ?? []), ...(at?.reviewers ?? [])].find((s) => s.terminal === watched?.row.terminal);
  const live = at !== undefined && !(ran ? sessionEnded(ran.state) : at.shells.find((s) => s.id === watched?.row.terminal)?.state === "exited");
  const stays =
    watched !== undefined &&
    !resumed &&
    !(gone && watched.review) &&
    (found ? over(found) : settled || !live) &&
    stillKept({ settled, was: watched.settled === true, archived: gone && archiving.includes(watched.row.workspace) });

  const pick = [resumed?.terminal, chosen, watched?.row.terminal].find((terminal) => all.some((t) => t.terminal === terminal));
  const open = stays ? watched.row.terminal : (pick ?? leadOf(card));
  const openRow = all.find((t) => t.terminal === open);

  let next: Watched | undefined;
  if (stays) {
    const row: FlowTerminal = found ?? (ran?.state === "failed" && watched.row.kind === "session" && watched.row.state !== "failed" ? { ...watched.row, state: "failed" } : watched.row);
    next = row === watched.row && (!settled || watched.settled) ? watched : { ...watched, row, settled: settled || watched.settled };
  }
  else if (openRow && watched?.row === openRow) next = watched;
  else if (openRow && !(openRow.kind === "session" && openRow.settled)) {
    const workspace = card.workspaces.find((w) => w.workspace.id === openRow.workspace)?.workspace;
    const shadow = shadows.find((s) => s.seats.some((seat) => seat.terminal === openRow.terminal));
    const reviewer = reviewRows.find((row) => row.session?.terminal === openRow.terminal);
    if (keeps(openRow, workspace)) {
      const look = reviewer ? { name: reviewer.name, model: undefined } : rowLook(openRow, card, now);
      next = {
        row: openRow,
        name: look.name,
        model: look.model,
        at: (shadow?.seats ?? own).findIndex((t) => t.terminal === openRow.terminal),
        workspace: workspace?.name ?? "",
        ...(reviewer && { review: true as const }),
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
    holds: next !== undefined,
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
