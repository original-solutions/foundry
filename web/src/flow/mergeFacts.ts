import type { Project, PullFile, ReadyPull } from "../api";
import { inRepo } from "../factory";
import { plural } from "../labels";
import { heldBackBy } from "./asks";
import { attemptOf, blockerKeys, type FlowCard, liveOf } from "./place";

export type FactTone = "err" | "warn" | "unknown" | "wait" | "ok" | "quiet";

export interface Fact {
  tone: FactTone;
  text: string;
}

export type Read = ReadyPull | "reading" | { failed: string };

export interface Facts {
  card: FlowCard;
  pull: Read;
}

const ORDER: FactTone[] = ["err", "warn", "unknown", "wait", "ok", "quiet"];
const LISTED = 5;
const TEST = /(^|[/._-])(tests?|spec|__tests__)([/._-]|$)/i;

const sizeOf = (file: PullFile) => file.added + file.removed;

export const readOf = (read: Read): ReadyPull | undefined => (read === "reading" || "failed" in read ? undefined : read);

function pullFacts(pull: Read): Fact[] {
  if (pull === "reading") return [{ tone: "wait", text: "Reading its checks and files…" }];
  if ("failed" in pull) return [{ tone: "unknown", text: pull.failed }];
  const { pr, files, changed } = pull;
  const facts: Fact[] = [];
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
  if (files.length > 0 && files.length >= changed && !files.some((file) => TEST.test(file.path))) facts.push({ tone: "quiet", text: "No file named as a test changed" });
  return facts;
}

export const mergeUnknown = (pull: ReadyPull | undefined): boolean => pull?.pr.state === "open" && pull.mergeable === "unknown";

export function factsOf({ card, pull }: Facts): Fact[] {
  const live = liveOf(card);
  const read = readOf(pull);
  const base = read?.base ?? "its base branch";
  const conflict = live?.conflict === true || read?.mergeable === "conflicting";
  const facts: Fact[] = [
    ...(conflict ? [{ tone: "err" as const, text: `It conflicts with ${base}` }] : []),
    ...(!conflict && mergeUnknown(read) ? [{ tone: "unknown" as const, text: `GitHub is still working out whether it conflicts with ${base}` }] : []),
    ...(card.feedbackWaiting ? [{ tone: "warn" as const, text: "Comments on the pull request still wait for a feedback round" }] : []),
    ...(read?.gated === false ? [{ tone: "err" as const, text: "The gate has not passed on the newest commit" }] : live ? [{ tone: "ok" as const, text: attemptOf(live) > 1 ? `The gate passed on attempt ${attemptOf(live)}` : "The gate passed" }] : []),
    ...pullFacts(pull),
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

export function filesOf({ files, changed }: Pick<ReadyPull, "files" | "changed">): { shown: PullFile[]; more: number } {
  const sorted = files.map((file, at) => ({ file, at })).sort((a, b) => sizeOf(b.file) - sizeOf(a.file) || a.at - b.at).map(({ file }) => file);
  const shown = changed <= LISTED + 1 ? sorted : sorted.slice(0, LISTED);
  return { shown, more: changed - shown.length };
}

export interface Unlocked {
  card: FlowCard;
  also: string[];
}

export function unlockedBy(card: FlowCard, next: FlowCard[], projects: Project[]): Unlocked[] {
  const key = `${card.project}#${card.issue}`;
  const waiting = heldBackBy(card, next, projects)
    .filter((one) => one.ready?.postponed !== true)
    .map((one) => ({ card: one, also: (one.ready?.blocked_by ?? []).filter((ref) => !blockerKeys(one, ref, projects).includes(key)).map((ref) => inRepo(ref.repo, ref.number)) }));
  return [...waiting.filter(({ also }) => also.length === 0), ...waiting.filter(({ also }) => also.length > 0)];
}
