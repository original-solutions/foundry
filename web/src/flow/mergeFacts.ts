import type { Changes, FileChange, Project, Shipping } from "../api";
import { splitPath } from "../changes";
import { gateWorkspace, prNumber } from "../factory";
import { listed, plural } from "../labels";
import { heldBackBy } from "./asks";
import { attemptOf, blockerKeys, type FlowCard, liveOf, relayed } from "./place";

export type FactTone = "err" | "warn" | "unknown" | "wait" | "ok" | "quiet";

export interface Fact {
  tone: FactTone;
  text: string;
}

export interface Overlap {
  path: string;
  cards: FlowCard[];
}

export type Read<T> = T | "reading" | { failed: string } | undefined;

export interface Facts {
  card: FlowCard;
  shipping: Read<Shipping>;
  changes: Read<Changes>;
  overlaps: Overlap[];
  comparing?: boolean;
  unread?: FlowCard[];
  away?: string;
}

const ORDER: FactTone[] = ["err", "warn", "unknown", "wait", "ok", "quiet"];
const LISTED = 5;
const TEST = /(^|[/._-])(tests?|spec|__tests__)([/._-]|$)/i;

const sizeOf = (file: FileChange) => (file.added ?? 0) + (file.removed ?? 0);

export const readOf = <T extends object>(read: Read<T>): T | undefined => (read === undefined || read === "reading" || "failed" in read ? undefined : read);

export const nameOf = (card: FlowCard): string => {
  const pr = prNumber(card.prUrl);
  return pr === undefined ? `#${card.issue}` : `PR #${pr}`;
};

export function buildAt(card: FlowCard): { workspace: string; away?: undefined } | { workspace?: undefined; away: string } {
  const at = card.workspaces.find(({ workspace }) => gateWorkspace(workspace.name) === undefined);
  if (at === undefined) return { away: "Its workspace is gone, so its checks and files show only on GitHub" };
  if (relayed(card, at.workspace.id)) return { away: "Its workspace is on Vims, so its checks and files show only on GitHub" };
  if (at.machine?.status === "unknown") return { away: `Waiting to hear from ${at.machine.name} again, so its checks and files cannot be read yet` };
  if (at.machine?.status !== "online") return { away: `${at.machine?.name ?? "Its machine"} is offline, so its checks and files cannot be read here` };
  return { workspace: at.workspace.id };
}

function pullFacts(shipping: Read<Shipping>): Fact[] {
  if (shipping === undefined) return [];
  if (shipping === "reading") return [{ tone: "wait", text: "Reading GitHub's checks…" }];
  if ("failed" in shipping) return [{ tone: "unknown", text: shipping.failed }];
  const { pr, unpushed, unreachable } = shipping;
  const facts: Fact[] = [];
  if (pr === null) facts.push({ tone: "unknown", text: unreachable ? "GitHub could not be reached for the checks" : "GitHub shows no pull request for this branch" });
  else {
    if (pr.state === "closed") facts.push({ tone: "err", text: "The pull request is closed" });
    if (pr.state === "merged") facts.push({ tone: "warn", text: "The pull request is merged already" });
    if (pr.state === "open" && pr.draft) facts.push({ tone: "warn", text: "The pull request is a draft" });
    if (pr.checks === "failing") facts.push({ tone: "err", text: "GitHub's checks are failing" });
    if (pr.checks === "pending") facts.push({ tone: "warn", text: "GitHub's checks are still running" });
    if (pr.checks === "passing") facts.push({ tone: "ok", text: "GitHub's checks pass" });
    if (pr.checks === "none") facts.push({ tone: "quiet", text: "The pull request has no GitHub checks" });
    if (pr.review === "changes_requested") facts.push({ tone: "warn", text: "A reviewer asked for changes" });
    if (pr.review === "required") facts.push({ tone: "warn", text: "GitHub asks for a review first" });
    if (pr.review === "approved") facts.push({ tone: "ok", text: "A reviewer approved it" });
  }
  if (unpushed > 0) facts.push({ tone: "warn", text: `${plural(unpushed, "commit")} in the workspace ${unpushed === 1 ? "is" : "are"} not pushed, so the merge leaves ${unpushed === 1 ? "it" : "them"} out` });
  return facts;
}

function changeFacts(changes: Read<Changes>): Fact[] {
  if (changes === undefined) return [];
  if (changes === "reading") return [{ tone: "wait", text: "Reading what it changes…" }];
  if ("failed" in changes) return [{ tone: "unknown", text: changes.failed }];
  const loose = changes.files.filter((file) => file.uncommitted).length;
  const facts: Fact[] = [];
  if (loose > 0) facts.push({ tone: "warn", text: `${plural(loose, "file")} in the workspace ${loose === 1 ? "has" : "have"} changes that are not committed, so the merge leaves them out` });
  if (changes.files.length > 0 && !changes.files.some((file) => TEST.test(file.path))) facts.push({ tone: "quiet", text: "No file named as a test changed" });
  return facts;
}

function compareFacts(comparing: boolean, unread: FlowCard[]): Fact[] {
  return [
    ...(comparing ? [{ tone: "wait" as const, text: "Comparing its files with the other pull requests…" }] : []),
    ...(unread.length > 0 ? [{ tone: "unknown" as const, text: `The files of ${listed(unread.map(nameOf))} could not be read, so they are not compared` }] : []),
  ];
}

function overlapFacts(overlaps: Overlap[]): Fact[] {
  if (overlaps.length === 0) return [];
  const others = [...new Map(overlaps.flatMap(({ cards }) => cards).map((card) => [card.key, card])).values()].map(nameOf);
  const verb = others.length === 1 ? "changes" : "change";
  const what = overlaps.length === 1 ? `${splitPath(overlaps[0].path).name} too` : `${overlaps.length} of the same files`;
  return [{ tone: "warn", text: `${listed(others)} ${verb} ${what}, so the one that merges second may conflict` }];
}

export function factsOf({ card, shipping, changes, overlaps, comparing = false, unread = [], away }: Facts): Fact[] {
  const live = liveOf(card);
  const base = readOf(changes)?.base ?? "its base branch";
  const facts: Fact[] = [
    ...(live?.conflict === true ? [{ tone: "err" as const, text: `It conflicts with ${base}` }] : []),
    ...(card.feedbackWaiting ? [{ tone: "warn" as const, text: "Comments on the pull request still wait for a feedback round" }] : []),
    ...(live ? [{ tone: "ok" as const, text: attemptOf(live) > 1 ? `The gate passed on attempt ${attemptOf(live)}` : "The gate passed" }] : []),
    ...(away === undefined ? [] : [{ tone: "unknown" as const, text: away }]),
    ...pullFacts(shipping),
    ...changeFacts(changes),
    ...overlapFacts(overlaps),
    ...compareFacts(comparing, unread),
  ];
  return ORDER.flatMap((tone) => facts.filter((fact) => fact.tone === tone));
}

export function verdictOf(facts: Fact[]): Fact {
  const against = facts.filter(({ tone }) => tone === "err" || tone === "warn");
  if (against.length > 0) return { tone: against[0].tone, text: `${plural(against.length, "thing")} to look at first` };
  if (facts.some(({ tone }) => tone === "wait")) return { tone: "wait", text: "Reading the pull request…" };
  if (facts.some(({ tone }) => tone === "unknown")) return { tone: "unknown", text: "Not everything could be checked" };
  return { tone: "ok", text: "Nothing here stands in the way" };
}

export function filesOf(files: FileChange[]): { shown: FileChange[]; more: number } {
  const sorted = files.map((file, at) => ({ file, at })).sort((a, b) => sizeOf(b.file) - sizeOf(a.file) || a.at - b.at).map(({ file }) => file);
  const shown = sorted.length <= LISTED + 1 ? sorted : sorted.slice(0, LISTED);
  return { shown, more: files.length - shown.length };
}

export function overlapsOf(mine: FileChange[], others: { card: FlowCard; files: FileChange[] }[]): Overlap[] {
  const pathsOf = (file: FileChange) => [file.path, ...(file.from === null ? [] : [file.from])];
  const theirs = others.map(({ card, files }) => ({ card, paths: new Set(files.flatMap(pathsOf)) }));
  return mine.flatMap((file) => {
    const cards = theirs.filter(({ paths }) => pathsOf(file).some((path) => paths.has(path))).map(({ card }) => card);
    return cards.length === 0 ? [] : [{ path: file.path, cards }];
  });
}

export interface Unlocked {
  card: FlowCard;
  also: string[];
}

export function unlockedBy(card: FlowCard, next: FlowCard[], projects: Project[]): Unlocked[] {
  const key = `${card.project}#${card.issue}`;
  const waiting = heldBackBy(card, next, projects)
    .filter((one) => one.ready?.postponed !== true)
    .map((one) => ({ card: one, also: (one.ready?.blocked_by ?? []).filter((ref) => !blockerKeys(one, ref, projects).includes(key)).map((ref) => `${ref.repo ?? ""}#${ref.number}`) }));
  return [...waiting.filter(({ also }) => also.length === 0), ...waiting.filter(({ also }) => also.length > 0)];
}
