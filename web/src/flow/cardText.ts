import type { LiveRun, Project, SessionState, TerminalState } from "../api";
import { letters } from "../face";
import { gateWorkspace, issueShown, shadowWorkspace } from "../factory";
import { type MachineView, stuckBuildText } from "../fleet";
import type { Provider, RunActivity } from "../generated/wire";
import { chipShape } from "../projectTone";
import { needTitle } from "./needText";
import { ageText, type FlowCard as Placed, type FlowShadow, type FlowTerminal } from "./place";
import type { Reach } from "./reach";

const CHIPS = [
  "text-(--flow-chip-1) bg-(--flow-chip-1-fill)",
  "text-(--flow-chip-2) bg-(--flow-chip-2-fill)",
  "text-(--flow-chip-3) bg-(--flow-chip-3-fill)",
  "text-(--flow-chip-4) bg-(--flow-chip-4-fill)",
  "text-(--flow-chip-5) bg-(--flow-chip-5-fill)",
];

const SESSION: Record<SessionState, { label: string; dot: string; text: string }> = {
  starting: { label: "Starting", dot: "bg-(--flow-accent)", text: "text-(--flow-accent-text)" },
  working: { label: "Working", dot: "bg-(--flow-accent)", text: "text-(--flow-accent-text)" },
  waiting_for_you: { label: "Waiting for you", dot: "bg-(--flow-warn)", text: "text-(--flow-warn)" },
  failed: { label: "Failed", dot: "bg-(--flow-err)", text: "text-(--flow-err)" },
  stuck: { label: "Stuck", dot: "bg-(--flow-err)", text: "text-(--flow-err)" },
  idle: { label: "Idle", dot: "bg-(--flow-dim)", text: "text-(--flow-muted)" },
  finished: { label: "Ended", dot: "bg-(--flow-dim)", text: "text-(--flow-muted)" },
  unreachable: { label: "Unreachable", dot: "bg-(--flow-dim)", text: "text-(--flow-muted)" },
};

const SHELL: Record<TerminalState, string> = { running: "Open", exited: "Ended", unreachable: "Unreachable" };

export const leadOf = (card: Placed) => card.lead?.terminal ?? card.terminals[0]?.terminal;

export type RowLook = { dot: string; name: string; nameLook?: string; label: string; labelLook: string; model?: string; age?: string };

export function sessionLook(session: { state: SessionState; since?: number; provider?: Provider; model?: string; workspace: string; seat?: string; council?: string }, card: Placed, now: number): RowLook {
  const age = session.since === undefined ? undefined : ageText(now - session.since);
  const home = card.workspaces.find((w) => w.workspace.id === session.workspace)?.workspace.name;
  const name = session.seat ?? session.council ?? (home !== undefined && gateWorkspace(home) ? "gate" : (session.provider ?? "claude"));
  const model = session.model === name ? undefined : session.model;
  if (card.column === "merge" && card.kind === "run" && session.state === "idle") return { dot: "bg-(--flow-ok)", name, label: "Done", labelLook: "text-(--flow-ok)", model, age };
  const look = SESSION[session.state];
  return { dot: look.dot, name, label: look.label, labelLook: look.text, model, age };
}

export function shadowLook(shadow: FlowShadow, card: Placed, now: number): RowLook {
  return { ...sessionLook(shadow.top, card, now), name: `shadow council ${shadow.number}`, model: undefined };
}

export function rowLook(terminal: FlowTerminal, card: Placed, now: number): RowLook {
  if (terminal.kind === "shell") return { dot: "bg-(--flow-dim)", name: "shell", nameLook: "text-(--flow-muted)", label: SHELL[terminal.state], labelLook: "text-(--flow-muted)" };
  const look = sessionLook(terminal, card, now);
  return terminal.settled && card.run?.held ? { ...look, label: stuckBuildText(card.run.item) } : look;
}

const ACTIVITY: Record<RunActivity, string | null> = {
  setting_up: "Setting up the build",
  building: null,
  gate_running: "Running the test suite",
  gate_slot: "Waiting for a gate machine",
  gate_session: "Checking the acceptance criteria",
  checks: "Waiting for GitHub checks",
  reviewing: "Reviewing the pull request",
  ruling: "Director ruling on disputed findings",
  sending_back: "Sending findings back to the build",
  finishing: "Marking the pull request ready",
  backing_off: "Backing off after a gate error",
  archiving: "Archiving workspace",
  waiting_on_machine: "Waiting for machine",
  waiting_for_turn: "Waiting for session turn",
  waiting_for_director_token: null,
  council_voting: "The council is voting on a disputed finding",
  unknown: null,
};

export function directorTokenWait(machines: MachineView[]): string {
  const acting = machines.find((machine) => machine.acting === true);
  return `Waiting: the Director's token is not set on ${acting?.name ?? "the acting coordinator"}`;
}

export function activityText(live: LiveRun, machines: MachineView[]): string | null | undefined {
  return live.activity === "waiting_for_director_token" ? directorTokenWait(machines) : live.activity && ACTIVITY[live.activity];
}

export const lastKnown = (text: string, reach: Reach | undefined): string => (reach?.offline ? `Last known: ${text}` : text);

export function sessionTitle(card: Placed, terminal: FlowTerminal | undefined): string {
  if (shadowWorkspace(card.workspaces[0]?.workspace.name ?? "")) return card.title;
  const session = terminal?.kind === "session" ? terminal.session : undefined;
  const title = card.workspaces.flatMap((w) => w.workspace.sessions).find((s) => s.id === session)?.title;
  return title || card.workspaces[0]?.workspace.name || card.title;
}

export function titleOf(card: Placed): string {
  if (card.kind === "ready") return card.ready?.title ?? card.title;
  if (card.kind === "run") return card.title || (card.issue !== undefined ? issueShown(card.issue) : "");
  if (card.kind === "manual") {
    return sessionTitle(card, card.lead);
  }
  if (card.kind === "alert") return needTitle(card);
  return card.title;
}

export function projectChip(id: string | undefined, projects: Project[]): { project: Project; letters: string; look: string } | undefined {
  const at = projects.findIndex((p) => p.id === id);
  if (at < 0) return undefined;
  return { project: projects[at], letters: letters(projects[at].name), look: `${chipShape} ${CHIPS[at % CHIPS.length]}` };
}
