import type { ReactNode } from "react";
import { issueShown, prNumber } from "./factory";
import { branchOf, needsYouIn, rows, settledUntil, type FactoryRun, type MachineView, type Row, type SettledSession, type WorkspaceView } from "./fleet";
import { issueOf, type Column, type FlowCard } from "./flow/place";
import { busy, urgency, type Glyph } from "./labels";
import type { FoundIssue, FoundState, IssueKey, Project } from "./api";
import type { Setting } from "./settingSpots";
import { hides, typed } from "./jumpMatch";
import { agoText } from "./trail";
import type { Chosen } from "./jumpTask";

export interface Command {
  key: string;
  title: string;
  group: "Go to" | "Do";
  about: string;
  also?: string;
  hint?: string;
  keys?: string;
  family?: string;
  icon?: ReactNode;
  run: () => void;
}

export interface Facet {
  name: "project" | "branch" | "machine" | "state" | "issue" | "PR";
  value: string;
}

export type Destination =
  | { kind: "terminal"; key: string; terminal: string; title: string; path: string; name: string; place: string; group: string; work?: Work; subtitle?: string; label: string; fullLabel: string; glyph: Glyph; standing: Standing; machine: string; words: string; facets: Facet[]; loose?: boolean }
  | { kind: "settled"; key: string; terminal: string; ended: Ended; gate?: true; title: string; subtitle: string; ago: string; unreachable: boolean; machine: string; words: string; facets: Facet[] }
  | { kind: "shell"; key: string; workspace: string; title: string; machine: string; words: string; facets: Facet[]; loose?: boolean }
  | { kind: "workspace"; key: string; name: string; title: string; machine: string; words: string; project?: Project; chosen?: Chosen }
  | { kind: "archive"; key: string; workspace: WorkspaceView; title: string; machine: string; words: string; facets: Facet[]; loose?: boolean }
  | { kind: "command"; key: string; command: Command; title: string; machine: string; words: string }
  | { kind: "setting"; key: string; setting: Setting; title: string; machine: string; words: string; loose?: boolean }
  | { kind: "card"; key: string; card: FlowCard; doing?: Doing; group?: string; standing?: Standing; loose?: boolean; title: string; subtitle: string; machine: string; words: string; numbers: string[] }
  | { kind: "found"; key: string; item: FoundIssue; title: string; subtitle: string; machine: string; words: string; free?: true }
  | { kind: "more"; key: string; section: string; hidden: number; names: string[]; title: string; machine: string; words: string }
  | { kind: "family"; key: string; family: string; members: Destination[]; names: string[]; on: string[]; title: string; machine: string; words: string };

export interface Doing {
  row: Row;
  path: string;
}

export type Ended = Pick<SettledSession, "id" | "name" | "workspace" | "workspaceId" | "model" | "archived" | "run" | "stuck"> & { until: number };

export type Standing = "need" | "busy" | "rest" | "away";

const STANDINGS: Standing[] = ["need", "busy", "rest", "away"];

export const standingHeading: Record<Standing, string> = { need: "Needs you", busy: "Working", rest: "Idle", away: "Unreachable" };

function standingOf(glyph: Glyph, run: FactoryRun | undefined): Standing {
  if (needsYouIn(glyph, run)) return "need";
  if (glyph === "away") return "away";
  return busy.includes(glyph) ? "busy" : "rest";
}

type Live = Extract<Destination, { kind: "terminal" }>;

function byWork(open: Live[]): Live[] {
  const rank = (d: Live) => STANDINGS.indexOf(d.standing) * urgency.length + (d.standing === "need" ? urgency.indexOf(d.glyph) : 0);
  const works = new Map<string, Live[]>();
  for (const d of open) works.set(d.group, [...(works.get(d.group) ?? []), d]);
  const led = [...works.values()].map((members) => [...members].sort((a, b) => rank(a) - rank(b)));
  led.sort((a, b) => rank(a[0]) - rank(b[0]));
  return led.flatMap((members) => members.map((d) => ({ ...d, standing: members[0].standing })));
}

function groupOf(d: Destination | undefined): string | undefined {
  return d?.kind === "terminal" || d?.kind === "card" ? d.group : undefined;
}

export function joined(shown: Destination[], at: number): boolean {
  const group = groupOf(shown[at]);
  const before = shown[at - 1];
  if (group === undefined || groupOf(before) !== group) return false;
  return before.kind === "terminal" || joined(shown, at - 1);
}

export function leadOf(shown: Destination[], at: number): number {
  let lead = at;
  while (joined(shown, lead)) lead--;
  return lead;
}

export const FLOW_CARD = "Flow card";

export function under(shown: Destination[], at: number): string | undefined {
  const d = shown[at];
  if (!joined(shown, at)) return undefined;
  if (d.kind === "card") return FLOW_CARD;
  if (d.kind !== "terminal") return undefined;
  const first = shown[leadOf(shown, at)];
  return first.kind === "terminal" && first.place === d.place ? d.name : d.path;
}

export interface Work {
  issue: IssueKey;
  title: string;
}

export function workOf(run: FactoryRun | undefined): Work | undefined {
  return run?.issue !== undefined && run.title ? { issue: run.issue, title: run.title } : undefined;
}

export interface FlowCards {
  cards: FlowCard[];
  projects: Project[];
  headings: Record<Column, string>;
}

const NUMBER = /^#?(\d+)$/;
const ARCHIVE = "archive";

export function numberQuery(query: string): string | undefined {
  return NUMBER.exec(query.trim())?.[1];
}

function workGroup(w: WorkspaceView): string {
  return w.factory ? `run:${w.projectId}/${w.factory.run}` : `workspace:${w.id}`;
}

function doingOf(card: FlowCard): { doing: Doing; machine: string } | undefined {
  const lead = card.lead?.terminal;
  for (const { workspace, machine } of card.workspaces) {
    const row = rows(workspace).find((r) => r.terminal === lead);
    if (row) return { doing: { row, path: `${workspace.name} / ${row.name}` }, machine: machine?.name ?? "" };
  }
  return undefined;
}

function cardsOf(flow: FlowCards): Destination[] {
  const found: Destination[] = [];
  for (const card of flow.cards) {
    const pr = card.prUrl === undefined ? undefined : prNumber(card.prUrl);
    const issue = issueOf(card, flow.projects)?.issue;
    if (issue === undefined && pr === undefined) continue;
    const shown = issue === undefined ? `#${pr}` : issueShown(issue);
    const project = flow.projects.find((p) => p.id === card.project)?.name;
    const title = `${shown} ${card.title}`;
    const subtitle = [project, flow.headings[card.column], issue !== undefined && pr !== undefined ? `PR #${pr}` : undefined].filter(Boolean).join(" · ");
    const numbers = [issue, pr].filter((n) => n !== undefined).map(String);
    const under = doingOf(card);
    const home = card.workspaces[0]?.workspace;
    found.push({ kind: "card", key: `card:${card.key}`, card, ...(under && { doing: under.doing }), ...(home && { group: workGroup(home) }), title, subtitle, machine: under?.machine ?? "", words: `${typeof issue === "string" ? `${issue} ` : ""}${card.title} ${project ?? ""}`, numbers });
  }
  return found;
}

function placeOf(w: WorkspaceView, machine: string): Facet[] {
  const run = w.factory;
  const pr = run?.prUrl === undefined ? undefined : prNumber(run.prUrl);
  return [
    { name: "project", value: w.project },
    { name: "branch", value: branchOf(w) },
    { name: "machine", value: machine },
    ...(run?.issue === undefined ? [] : [{ name: "issue", value: issueShown(run.issue) } as const]),
    ...(pr === undefined ? [] : [{ name: "PR", value: `#${pr}` } as const]),
  ];
}

function settledOf(machine: MachineView, now: number): Destination[] {
  const unreachable = machine.status === "offline";
  const found: Destination[] = [];
  for (const s of machine.settled ?? []) {
    const until = settledUntil(s);
    if (until === undefined || s.since === undefined || until <= now) continue;
    found.push({
      kind: "settled",
      key: `settled:${s.id}`,
      terminal: s.terminal,
      ended: { id: s.id, name: s.name, workspace: s.workspace, workspaceId: s.workspaceId, model: s.model, ...(s.archived ? { archived: s.archived } : {}), ...(s.run ? { run: s.run } : {}), ...(s.stuck ? { stuck: s.stuck } : {}), until },
      ...(s.gate ? { gate: true as const } : {}),
      title: s.gate ?? s.name,
      subtitle: [...new Set(s.gate ? [s.name, s.workspace] : s.name === s.workspace ? [] : [s.workspace]), s.model, s.archived ? "workspace archived" : undefined].filter(Boolean).join(" · "),
      ago: agoText(s.since, now),
      unreachable,
      machine: machine.name,
      words: `${s.gate ?? ""} ${s.name} ${s.workspace} ${s.model} ${machine.name}${unreachable ? " unreachable" : ""} ${s.ranModel ?? ""}`,
      facets: [{ name: "machine", value: machine.name }],
    });
  }
  return found;
}

export function destinations(machines: MachineView[], commands: Command[] = [], flow?: FlowCards, now = Date.now()): Destination[] {
  const open: Live[] = [];
  const shells: Destination[] = [];
  const archives: Destination[] = [];
  const settled = machines.flatMap((machine) => settledOf(machine, now));
  for (const machine of machines) {
    for (const w of machine.workspaces) {
      const place = placeOf(w, machine.name);
      const where = `${w.name} ${place.map((f) => f.value).join(" ")}`;
      const work = workOf(w.factory);
      const group = workGroup(w);
      for (const r of rows(w)) {
        const path = `${w.name} / ${r.name}`;
        const state = r.stated ?? r.fullLabel;
        const facets: Facet[] = state === r.label ? place : [...place.slice(0, 3), { name: "state", value: state }, ...place.slice(3)];
        open.push({ kind: "terminal", key: r.terminal, terminal: r.terminal, title: work ? `${issueShown(work.issue)} ${work.title}` : path, path, name: r.name, place: w.name, group, ...(work && { work }), subtitle: r.title, label: r.label, fullLabel: r.fullLabel, glyph: r.glyph, standing: standingOf(r.glyph, w.factory), machine: machine.name, words: `${where} ${r.name} ${r.label} ${state} ${r.title ?? ""} ${work?.title ?? ""} ${r.ranModel ?? ""}`, facets });
      }
      const title = `New shell in ${w.name}`;
      shells.push({ kind: "shell", key: `new-shell:${w.id}`, workspace: w.id, title, machine: machine.name, words: `${title} ${where}`, facets: place });
      if (rows(w).length === 0) archives.push({ kind: "archive", key: `archive:${w.id}`, workspace: w, title: `Archive ${w.name}…`, machine: machine.name, words: where, facets: place });
    }
  }
  const done: Destination[] = commands.map((c) => ({ kind: "command", key: `command:${c.key}`, command: c, title: c.title, machine: "", words: `${c.title} ${c.also ?? ""}` }));
  return [...byWork(open), ...settled, ...done, ...shells, ...archives, ...(flow ? cardsOf(flow) : [])];
}

export function settingRows(settings: Setting[]): Destination[] {
  return settings.map((setting) => ({ kind: "setting", key: `setting:${setting.href}`, setting, title: setting.label, machine: "", words: setting.words }));
}

function matches(d: Destination, word: string): boolean {
  const digits = NUMBER.exec(word)?.[1];
  if (d.kind === "card" && digits !== undefined) return d.numbers.includes(digits);
  if (d.kind === "archive" && ARCHIVE.startsWith(word)) return true;
  return d.words.toLowerCase().includes(word);
}

const KIND: Record<FoundIssue["kind"], string> = { issue: "Issue", pull_request: "Pull request" };
const STATE: Record<FoundState, string> = { open: "Open", closed: "Closed", merged: "Merged" };

export function foundRows(items: FoundIssue[], projects: Project[], boardRead = false): Destination[] {
  return items.map((item) => {
    const project = projects.find((p) => p.id === item.project)?.name ?? item.project;
    const state = item.kind === "pull_request" && item.state === "open" && item.draft ? "Draft" : STATE[item.state];
    const free = boardRead && item.state === "open";
    return { kind: "found", key: `found:${item.project}#${item.number}`, item, title: `#${item.number} ${item.title}`, subtitle: `${project} · ${KIND[item.kind]} · ${state}`, machine: "", words: "", ...(free && { free }) };
  });
}

type CardRow = Extract<Destination, { kind: "card" }>;

function workedOn(found: Destination[], all: Destination[], local: Destination[], project?: string, state?: FoundState): { cards: CardRow[]; github: Destination[] } {
  const cards = all.filter((d): d is CardRow => d.kind === "card");
  const listed = new Set(local.map((d) => d.key));
  const promoted: CardRow[] = [];
  const github: Destination[] = [];
  for (const d of found) {
    const card = d.kind === "found" ? cards.find((c) => c.card.project === d.item.project && c.numbers.includes(String(d.item.number))) : undefined;
    if (d.kind !== "found" || !card) github.push(d);
    else if (listed.has(card.key)) continue;
    else if (kept(card, project, state)) {
      listed.add(card.key);
      promoted.push(card);
    } else github.push({ ...d, free: undefined });
  }
  return { cards: promoted, github };
}

export interface Narrow {
  found?: Destination[];
  project?: string;
  state?: FoundState;
}

function kept(d: Destination, project?: string, state?: FoundState): boolean {
  if (d.kind !== "card") return true;
  return (project === undefined || d.card.project === project) && (state === undefined || state === "open");
}

export function boardCards(all: Destination[], { project, state }: Narrow = {}): Destination[] {
  return all.filter((d) => d.kind === "card" && kept(d, project, state));
}

type Sinkable = Extract<Destination, { kind: "terminal" | "shell" | "archive" }>;

function sunk(rest: Destination[], words: string[]): Destination[] {
  const hidden = (d: Destination): d is Sinkable => (d.kind === "terminal" || d.kind === "shell" || d.kind === "archive") && hides(d, words);
  const plain: Destination[] = rest.filter((d) => !hidden(d));
  const kinds = new Set<Destination["kind"]>(plain.map((d) => d.kind));
  const seen = new Set(plain.flatMap((d) => (d.kind === "terminal" ? [d.group] : [])));
  const sinks = (d: Destination): d is Sinkable => hidden(d) && kinds.has(d.kind) && !(d.kind === "terminal" && seen.has(d.group));
  return [...rest.filter((d) => !sinks(d)), ...rest.filter(sinks).map((d) => ({ ...d, loose: true }))];
}

export function search(all: Destination[], query: string, { found = [], project, state }: Narrow = {}): Destination[] {
  const words = typed(query);
  if (words.length === 0) return all.filter((d) => d.kind !== "card" && d.kind !== "setting" && d.kind !== "archive" && !(d.kind === "settled" && d.gate));
  const local = all.filter((d) => kept(d, project, state) && words.every((word) => matches(d, word)));
  const { cards, github } = workedOn(found, all, local, project, state);
  const of = (kind: Destination["kind"]) => local.filter((d) => d.kind === kind);
  const named = (d: Destination) => words.every((word) => d.title.toLowerCase().includes(word));
  const settings = local.flatMap((d) => (d.kind === "setting" ? [d] : []));
  const loose = settings.filter((d) => !named(d)).map((d) => ({ ...d, loose: true }));
  const ranked = (rest: Destination[]) => [...of("command"), ...settings.filter(named), ...sunk(rest, words), ...loose];
  const rest = [...local.filter((d) => d.kind !== "command" && d.kind !== "setting"), ...cards];
  if (words.some((word) => NUMBER.test(word))) return [...of("card"), ...cards, ...github, ...ranked(rest.filter((d) => d.kind !== "card"))];
  return [...ranked(rest), ...github];
}

export function nest(list: Destination[]): Destination[] {
  const leads = new Map<string, Live>();
  for (const d of list) if (d.kind === "terminal" && !leads.has(d.group)) leads.set(d.group, d);
  const led = (d: Destination): d is CardRow => d.kind === "card" && d.group !== undefined && leads.has(d.group);
  if (!list.some(led)) return list;
  const placed = new Set<string>();
  return list.flatMap((d) => {
    const group = d.kind === "terminal" || led(d) ? d.group : undefined;
    if (group === undefined) return [d];
    if (placed.has(group)) return [];
    placed.add(group);
    const lead = leads.get(group)!;
    const cards = list.filter((c): c is CardRow => led(c) && c.group === group).map((c) => ({ ...c, standing: lead.standing, ...(lead.loose && { loose: true }) }));
    return [...list.filter((t) => t.kind === "terminal" && t.group === group), ...cards];
  });
}
