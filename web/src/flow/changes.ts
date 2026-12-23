import { useSyncExternalStore } from "react";
import type { FactoryStatus } from "../api";
import { runParts } from "../factory";
import { readStoredJson, storeJson } from "../storage";
import { type Column, COLUMN_NAMES, COLUMNS, type FlowBoard, type FlowCard, fromFactory } from "./place";

export const LOOK_KEY = "foundry.flow.look";
const KEEP_EVERY = 30_000;

export type Place = Column | "blocked" | "dead" | "conflict";
export type Outcome = Place | "merged" | "closed" | "gone";

interface Spot {
  key: string;
  place: Place;
  title: string;
  project?: string;
  issue?: number;
  factory?: true;
}

type Spots = Record<string, Spot>;

export interface Scene {
  cards: Spots;
  ended: Record<string, "merged" | "closed">;
  quiet: string[];
  unheard?: string[];
}

interface Look {
  at: number;
  cards: Spots;
  unheard?: string[];
}

export interface Change {
  id: string;
  key?: string;
  title: string;
  project?: string;
  issue?: number;
  from?: Place;
  to: Outcome;
  tag: string;
}

export interface Changes {
  since: number;
  changes: Change[];
}

export const OUTCOMES: Outcome[] = ["need", "conflict", "dead", "merge", "gate", "merged", "closed", "building", "next", "blocked", "gone"];

const COLUMN: Record<Place, Column> = { need: "need", next: "next", blocked: "next", building: "building", dead: "building", gate: "gate", merge: "merge", conflict: "merge" };

const IN_PLACE: Record<Place, string> = {
  need: "",
  next: "unblocked",
  blocked: "now blocked",
  building: "running again",
  dead: "session died",
  gate: "",
  merge: "conflict cleared",
  conflict: "now conflicts",
};

export const idOf = (card: FlowCard): string => (card.issue !== undefined && card.project !== undefined ? `${card.project}#${card.issue}` : card.key);

export function followed(board: FlowBoard, key: string, id: string | undefined): FlowCard | undefined {
  const cards = COLUMNS.flatMap((column) => board.columns[column]);
  return cards.find((card) => card.key === key) ?? (id === undefined ? undefined : cards.find((card) => idOf(card) === id));
}

function placeOf(card: FlowCard): Place {
  if (card.column === "next" && card.blocked) return "blocked";
  if (card.column === "building" && card.dead) return "dead";
  if (card.column === "merge" && card.run?.held === undefined && card.run?.item.conflict === true) return "conflict";
  return card.column;
}

export function sceneOf(board: FlowBoard, statuses: Record<string, FactoryStatus> | undefined, titleOf: (card: FlowCard) => string, quiet: (card: FlowCard) => boolean = () => false, unheard: string[] = []): Scene {
  const cards: Spots = {};
  const all = COLUMNS.flatMap((id) => board.columns[id]);
  for (const card of all) {
    cards[idOf(card)] ??= { key: card.key, place: placeOf(card), title: titleOf(card), ...(card.project !== undefined && { project: card.project }), ...(card.issue !== undefined && { issue: card.issue }), ...(fromFactory(card) && { factory: true as const }) };
  }
  const ended: Scene["ended"] = {};
  for (const status of Object.values(statuses ?? {})) {
    for (const run of status.finished) {
      const parts = runParts(run);
      if (parts && run.pr_end) ended[`${status.project}#${parts.issue}`] ??= run.pr_end;
    }
  }
  return { cards, ended, quiet: all.filter(quiet).map(idOf), ...(unheard.length > 0 && { unheard }) };
}

function tagOf(from: Place | undefined, to: Outcome): string {
  if (from === undefined) return "new";
  const stayed = to in COLUMN && COLUMN[to as Place] === COLUMN[from];
  return stayed ? IN_PLACE[to as Place] : `from ${COLUMN_NAMES[COLUMN[from]]}`;
}

export function compare(was: Spots, scene: Scene): Change[] {
  const change = (id: string, spot: Spot, from: Place | undefined, to: Outcome, key?: string): Change => ({
    id,
    ...(key !== undefined && { key }),
    title: spot.title,
    ...(spot.project !== undefined && { project: spot.project }),
    ...(spot.issue !== undefined && { issue: spot.issue }),
    ...(from !== undefined && { from }),
    to,
    tag: tagOf(from, to),
  });
  const moved = Object.entries(scene.cards).flatMap(([id, spot]) => {
    const from = Object.hasOwn(was, id) ? was[id].place : undefined;
    return from === spot.place ? [] : [change(id, spot, from, spot.place, spot.key)];
  });
  const left = Object.entries(was).flatMap(([id, spot]) => (Object.hasOwn(scene.cards, id) ? [] : [change(id, spot, spot.place, scene.ended[id] ?? "gone")]));
  const all = [...moved, ...left];
  return OUTCOMES.flatMap((to) => all.filter((one) => one.to === to));
}

const NONE: Changes = { since: 0, changes: [] };

let scene: Scene | undefined;
let unkept: Look | undefined;
let snapshot: Changes = NONE;
let seen: Change | undefined;
const listeners = new Set<() => void>();

function parse(value: unknown): Look | undefined {
  if (typeof value !== "object" || value === null) return undefined;
  const { at, cards, unheard } = value as Partial<Look>;
  if (typeof at !== "number" || typeof cards !== "object" || cards === null) return undefined;
  return Object.values(cards).every((spot) => typeof spot === "object" && spot !== null && spot.place in COLUMN && typeof spot.title === "string") ? { at, cards, ...(Array.isArray(unheard) && { unheard }) } : undefined;
}

const kept = (): Look | undefined => unkept ?? parse(readStoredJson(LOOK_KEY));

function keep(look: Look) {
  unkept = storeJson(LOOK_KEY, look) ? undefined : look;
}

function publish(next: Changes) {
  if (next.since === snapshot.since && JSON.stringify(next.changes) === JSON.stringify(snapshot.changes)) return;
  snapshot = next;
  for (const listener of listeners) listener();
}

function tell(look: Look, now: Scene) {
  const changes = compare(look.cards, now);
  publish(changes.length === 0 ? NONE : { since: look.at, changes });
}

const ofFactory = (spots: Spots, projects: string[], inside: boolean): Spots => Object.fromEntries(Object.entries(spots).filter(([, { factory, project }]) => (factory === true && project !== undefined && projects.includes(project)) === inside));

function lastHeard(now: Scene, was: Spots): Scene {
  if (now.unheard === undefined) return now;
  const cards = { ...ofFactory(now.cards, now.unheard, false), ...ofFactory(was, now.unheard, true) };
  return { ...now, cards, quiet: now.quiet.filter((id) => Object.hasOwn(cards, id)) };
}

function firstHeard(look: Look, now: Scene): Look {
  const { unheard = [], ...rest } = look;
  const still = unheard.filter((project) => now.unheard?.includes(project));
  if (still.length === unheard.length) return look;
  const next = { ...rest, cards: { ...look.cards, ...ofFactory(now.cards, unheard.filter((project) => !still.includes(project)), true) }, ...(still.length > 0 && { unheard: still }) };
  keep(next);
  return next;
}

function lastPlaces(next: Scene, was: Spots): Scene {
  const same = next.quiet.filter((id) => Object.hasOwn(was, id) && COLUMN[was[id].place] === COLUMN[next.cards[id].place]);
  return same.length === 0 ? next : { ...next, cards: { ...next.cards, ...Object.fromEntries(same.map((id) => [id, { ...next.cards[id], place: was[id].place }])) } };
}

export function observe(now: Scene, at: number) {
  const was = kept();
  const look = was && firstHeard(was, now);
  const next = look === undefined ? lastHeard(now, {}) : lastPlaces(lastHeard(now, look.cards), look.cards);
  scene = next;
  if (look === undefined) keep({ at, cards: next.cards, ...(now.unheard && { unheard: now.unheard }) });
  else if (compare(look.cards, next).length === 0 && at - look.at >= KEEP_EVERY) keep({ ...look, at, cards: next.cards });
  tell(kept() ?? { at, cards: next.cards }, next);
}

export function lookAt(ids: string[], at = Date.now(), all = false) {
  const look = kept();
  if (scene === undefined || look === undefined || !ids.some((id) => snapshot.changes.some((one) => one.id === id))) return;
  seen = ids.length === 1 && !all ? snapshot.changes.find((one) => one.id === ids[0]) : undefined;
  const cards = { ...look.cards };
  for (const id of ids) {
    if (Object.hasOwn(scene.cards, id)) cards[id] = scene.cards[id];
    else delete cards[id];
  }
  const next = { ...look, at: compare(cards, scene).length === 0 ? at : look.at, cards };
  keep(next);
  tell(next, scene);
}

export const lookAtAll = (at = Date.now()) =>
  lookAt(
    snapshot.changes.map((one) => one.id),
    at,
    true,
  );

function elsewhere(event: StorageEvent) {
  if (event.key !== LOOK_KEY || scene === undefined) return;
  const look = kept();
  if (look !== undefined) tell(look, scene);
}

function subscribe(listener: () => void) {
  if (listeners.size === 0) window.addEventListener("storage", elsewhere);
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) window.removeEventListener("storage", elsewhere);
  };
}

export const justSeen = (): Change | undefined => seen;

export const changesNow = (): Changes => snapshot;

export const useChanges = (): Changes => useSyncExternalStore(subscribe, changesNow);

export function useCardChange(card: FlowCard): { change: Change; seen: boolean } | undefined {
  const id = idOf(card);
  const fresh = useSyncExternalStore(subscribe, () => snapshot.changes.find((one) => one.id === id));
  const last = useSyncExternalStore(subscribe, () => (seen?.id === id ? seen : undefined));
  if (fresh) return { change: fresh, seen: false };
  return last && { change: last, seen: true };
}
