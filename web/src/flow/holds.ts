import type { IssueKey, Project } from "../api";
import { inRepo, issueUrl } from "../factory";
import type { IssueRef } from "../generated/wire";
import { githubRepo } from "../integrations";
import { blockerKeys, COLUMNS, type FlowBoard, type FlowCard, issueOf, upNextGroups } from "./place";

export type Where = "yours" | "underway" | "queue" | "off";

const WHERE: Where[] = ["yours", "underway", "queue", "off"];

export interface Behind {
  card: FlowCard;
  depth: number;
  also: string[];
}

export interface Hold {
  key: string;
  id: string;
  number: IssueKey;
  project?: string;
  url?: string;
  card?: FlowCard;
  place?: number;
  where: Where;
  behind: Behind[];
  atOnce: number;
}

type Link = { key: string; id: string; number: IssueKey; project?: string; url?: string };

function linkOf(card: FlowCard, ref: IssueRef, projects: Project[], known: Map<string, FlowCard>): Link {
  const keys = blockerKeys(card, ref, projects);
  const key = keys.find((k) => known.has(k)) ?? keys[0];
  const project = key?.slice(0, key.lastIndexOf("#"));
  const repo = ref.repo ? githubRepo(`https://github.com/${ref.repo}`) : githubRepo(projects.find((p) => p.id === project)?.repo ?? "");
  const url = repo && issueUrl({ ...repo, issue: ref.number });
  return {
    key: key ?? `${ref.repo?.toLowerCase()}#${ref.number}`,
    id: inRepo(key === undefined ? ref.repo : undefined, ref.number),
    number: ref.number,
    ...(project !== undefined && { project }),
    ...(url && { url }),
  };
}

function whereOf(card: FlowCard | undefined): Where {
  if (card === undefined) return "off";
  if (card.kind === "ready") return card.ready?.postponed === true ? "yours" : "queue";
  return card.column === "need" || card.column === "merge" ? "yours" : "underway";
}

function cardsByIssue(board: FlowBoard, projects: Project[]): Map<string, FlowCard> {
  const known = new Map<string, FlowCard>();
  const cards = COLUMNS.flatMap((id) => board.columns[id]);
  for (const card of [...cards.filter((c) => c.kind !== "manual"), ...cards.filter((c) => c.kind === "manual")]) {
    const issue = issueOf(card, projects)?.issue;
    if (issue === undefined || card.project === undefined) continue;
    const key = `${card.project}#${issue}`;
    if (!known.has(key)) known.set(key, card);
  }
  return known;
}

export function holdsOf(waiting: FlowCard[], board: FlowBoard, projects: Project[]): { holds: Hold[]; loop: Behind[]; other: Behind[] } {
  const known = cardsByIssue(board, projects);
  const links = new Map(waiting.map((card) => [card.key, (card.ready?.blocked_by ?? []).map((ref) => linkOf(card, ref, projects, known))]));
  const linksOf = (key: string) => links.get(key) ?? [];
  const freed = new Set<string>();
  for (let before = -1; before !== freed.size; ) {
    before = freed.size;
    for (const card of waiting) if (linksOf(card.key).every((link) => !links.has(link.key) || freed.has(link.key))) freed.add(card.key);
  }
  const moving = waiting.filter((card) => freed.has(card.key));
  const roots = new Map<string, Link>();
  for (const card of moving) for (const link of linksOf(card.key)) if (!links.has(link.key) && !roots.has(link.key)) roots.set(link.key, link);
  const claimable = upNextGroups(board.columns.next).claimable;
  const holds = [...roots.values()].map((root): Hold => {
    const depths = new Map([[root.key, 0]]);
    for (let before = 0; before !== depths.size; ) {
      before = depths.size;
      for (const card of moving) if (linksOf(card.key).some((link) => depths.has(link.key))) depths.set(card.key, 1);
    }
    for (let changed = true; changed; ) {
      changed = false;
      for (const card of moving) {
        if (!depths.has(card.key)) continue;
        const depth = 1 + Math.max(...linksOf(card.key).map((link) => depths.get(link.key) ?? -1));
        if (depth === depths.get(card.key)) continue;
        depths.set(card.key, depth);
        changed = true;
      }
    }
    const inside = moving.filter((card) => depths.has(card.key));
    const under = (card: FlowCard) => linksOf(card.key).find((link) => depths.get(link.key) === (depths.get(card.key) ?? 0) - 1)?.key;
    const branch = (key: string): Behind[] =>
      inside
        .filter((card) => under(card) === key)
        .flatMap((card) => [
          { card, depth: depths.get(card.key) ?? 1, also: linksOf(card.key).flatMap((link) => (depths.has(link.key) ? [] : [link.id])) },
          ...branch(card.key),
        ]);
    const card = known.get(root.key);
    const place = card === undefined ? -1 : claimable.indexOf(card);
    return {
      ...root,
      ...(card && { card }),
      ...(place >= 0 && { place: place + 1 }),
      where: whereOf(card),
      behind: branch(root.key),
      atOnce: inside.filter((one) => linksOf(one.key).every((link) => link.key === root.key)).length,
    };
  });
  return {
    holds: holds.map((hold, at) => ({ hold, at })).sort((a, b) => WHERE.indexOf(a.hold.where) - WHERE.indexOf(b.hold.where) || b.hold.behind.length - a.hold.behind.length || a.at - b.at).map(({ hold }) => hold),
    loop: waiting.filter((card) => !freed.has(card.key)).map((card) => ({ card, depth: 1, also: linksOf(card.key).map((link) => link.id) })),
    other: waiting.filter((card) => linksOf(card.key).length === 0).map((card) => ({ card, depth: 1, also: [] })),
  };
}

export function waitsFor(next: FlowCard[]): { reason: string; count: number }[] {
  const counts = new Map<string, number>();
  for (const { ready } of upNextGroups(next).claimable) if (ready) counts.set(ready.reason, (counts.get(ready.reason) ?? 0) + 1);
  return [...counts].map(([reason, count]) => ({ reason, count })).sort((a, b) => b.count - a.count);
}
