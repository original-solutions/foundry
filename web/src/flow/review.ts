import type { AnyRecord } from "../api";
import { CHECKER, type MachineView, providerOf, reviewerName } from "../fleet";
import type { ReviewChecked, ReviewSession, Session } from "../generated/wire";
import { plural, sessionLabel } from "../labels";
import { modelName } from "../modelName";
import type { FlowSession } from "./place";

const NOTICED = ["waiting_for_you", "stuck", "failed", "unreachable"];

export interface ReviewRow {
  persona: string;
  name: string;
  state: "waiting" | "working" | "done" | "failed" | "unrun";
  text: string;
  warn?: true;
  session?: FlowSession;
}

export interface FlowReview {
  project?: string;
  pullRequest: number;
  workspaces: string[];
  state: "running" | "finished" | "incomplete";
  line: string;
  count?: string;
  open: number;
  why?: string;
  rows: ReviewRow[];
}

interface Seat {
  body: Session;
  review: ReviewSession;
  owner: string;
  version: number;
  closed: boolean;
}

const findingsText = (count: number): string => (count === 0 ? "no findings" : plural(count, "finding"));

const checkedText = ({ kept, joined, dropped = 0 }: ReviewChecked): string => [`${kept} kept`, joined > 0 && `${joined} joined`, dropped > 0 && `${dropped} dropped`].filter(Boolean).join(" · ");

const answered = ({ review }: Seat): boolean => review.findings !== undefined || review.checked !== undefined;

function best(seats: Seat[]): Seat | undefined {
  return [...seats].sort((a, b) => Number(answered(b)) - Number(answered(a)) || Number(a.closed) - Number(b.closed) || b.version - a.version)[0];
}

function flowSession({ body, closed, owner }: Seat, machines: MachineView[]): FlowSession {
  const machine = machines.find((m) => m.id === owner);
  return {
    kind: "session",
    terminal: body.terminal,
    session: body.id,
    state: !closed && machine?.status === "offline" ? "unreachable" : body.state,
    ...(body.since != null && { since: body.since }),
    ...providerOf(body),
    model: modelName(body),
    machine,
    workspace: body.workspace,
    ...(closed && { settled: true as const }),
  };
}

type Look = Pick<ReviewRow, "state" | "text" | "warn">;

function lookOf(checker: boolean, name: string, seat: Seat | undefined, session: FlowSession | undefined, over: boolean, why: string | undefined): Look {
  if (seat?.review.checked) return { state: "done", text: checkedText(seat.review.checked) };
  const findings = seat?.review.findings;
  if (findings !== undefined) return findings === 0 ? { state: "done", text: "No findings" } : { state: "done", text: plural(findings, "finding"), warn: true };
  if (why?.startsWith(`${checker ? "The checker" : name}: `)) return { state: "failed", text: "Failed", warn: true };
  if (over) return { state: "unrun", text: seat ? "Stopped" : "Did not run" };
  if (!session) return { state: "waiting", text: checker ? "Waits for the others" : "Waits to start" };
  return NOTICED.includes(session.state) ? { state: "working", text: sessionLabel[session.state], warn: true } : { state: "working", text: "Working" };
}

function reviewOf(project: string | undefined, pullRequest: number, all: Seat[], machines: MachineView[]): FlowReview {
  const newest = Math.max(...all.map((s) => s.review.round));
  const seats = all.filter((s) => s.review.round === newest);
  const ended = seats.find((s) => s.review.end !== undefined || s.review.outcome !== undefined)?.review;
  const end = seats.find((s) => s.review.end !== undefined)?.review.end;
  const incomplete = seats.some((s) => s.review.outcome === "incomplete") || end?.why !== undefined;
  const panel = seats.find((s) => s.review.panel !== undefined)?.review.panel ?? [...new Set(seats.map((s) => s.review.persona))].filter((id) => id !== CHECKER).map((id) => ({ id, name: seats.find((s) => s.review.persona === id)?.body.name ?? id }));
  const rows = [...panel, { id: CHECKER, name: reviewerName({ persona: CHECKER }) }].map(({ id, name }): ReviewRow => {
    const seat = best(seats.filter((s) => s.review.persona === id));
    const session = seat && flowSession(seat, machines);
    return { persona: id, name, ...lookOf(id === CHECKER, name, seat, session, ended !== undefined, end?.why), ...(session && { session }) };
  });
  const found = panel.reduce((sum, { id }) => sum + (best(seats.filter((s) => s.review.persona === id))?.review.findings ?? 0), 0);
  const open = end?.open ?? found;
  const state = incomplete ? "incomplete" : ended ? "finished" : "running";
  const says = state === "incomplete" ? "incomplete" : state === "running" && open === 0 ? "no findings yet" : findingsText(open);
  const count = state === "running" ? `${rows.filter((row) => row.state === "done").length} of ${rows.length} done` : end?.score === undefined ? undefined : `${end.score}/5`;
  return {
    ...(project !== undefined && { project }),
    pullRequest,
    workspaces: [...new Set(seats.map((s) => s.body.workspace))],
    state,
    line: `Review · round ${seats.find((s) => s.review.pr_round !== undefined)?.review.pr_round ?? newest} · ${says}`,
    ...(count !== undefined && { count }),
    open,
    ...(end?.why !== undefined && { why: end.why }),
    rows,
  };
}

export function reviewsIn(records: AnyRecord[], machines: MachineView[]): FlowReview[] {
  const closed = new Set<string>();
  const projects = new Map<string, string>();
  for (const r of records) {
    if (r.kind === "terminal" && r.deleted) closed.add(r.body.id);
    if (r.kind === "workspace") projects.set(r.body.id, r.body.project);
  }
  const found = new Map<string, { project?: string; pullRequest: number; seats: Seat[] }>();
  for (const r of records) {
    if (r.kind !== "session" || r.deleted || r.body.review?.pull_request === undefined) continue;
    const { review } = r.body;
    const pullRequest = r.body.review.pull_request;
    const project = projects.get(r.body.workspace);
    const key = `${project ?? r.body.workspace}#${pullRequest}`;
    const held = found.get(key) ?? { project, pullRequest, seats: [] };
    held.seats.push({ body: r.body, review, owner: r.owner, version: r.version, closed: closed.has(r.body.terminal) });
    found.set(key, held);
  }
  return [...found.values()].map(({ project, pullRequest, seats }) => reviewOf(project, pullRequest, seats, machines));
}
