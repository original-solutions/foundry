import { issueShown } from "./factory";
import { joined, standingHeading, type Destination } from "./jump";

const AT_MOST = 3;

export const OTHER_MATCHES = "Other matches";

const ROOM: Record<string, number> = { [standingHeading.need]: Infinity };

export function section(d: Destination | undefined): string | undefined {
  if (!d) return undefined;
  if (d.kind === "more") return d.section;
  if (d.kind === "family") return section(d.members[0]);
  if (d.kind === "command") return d.command.group;
  if ((d.kind === "terminal" || d.kind === "shell" || d.kind === "archive" || d.kind === "card") && d.loose) return OTHER_MATCHES;
  if (d.kind === "terminal") return standingHeading[d.standing];
  if (d.kind === "card" && d.standing) return standingHeading[d.standing];
  if (d.kind === "settled") return "Ended sessions";
  if (d.kind === "shell") return "New shell";
  if (d.kind === "archive") return "Archive";
  if (d.kind === "card") return "Issues and pull requests";
  if (d.kind === "found") return "On GitHub";
  if (d.kind === "setting") return d.loose ? "More settings" : "Settings";
  return undefined;
}

function nameOf(d: Destination): string {
  if (d.kind === "terminal") return d.work ? issueShown(d.work.issue) : d.place;
  if (d.kind === "shell") return d.title.replace(/^New shell in /, "");
  return d.title;
}

export function tally(shown: Destination[]): Map<string, number> {
  const counts = new Map<string, number>();
  shown.forEach((d, i) => {
    const head = section(d);
    if (head !== undefined && !joined(shown, i)) counts.set(head, (counts.get(head) ?? 0) + 1);
  });
  return counts;
}

export function brief(shown: Destination[], opened: ReadonlySet<string>): Destination[] {
  const counts = tally(shown);
  const seen = new Map<string, number>();
  const left = new Map<string, string[]>();
  return shown.flatMap((d, i) => {
    const head = section(d);
    if (head === undefined || opened.has(head)) return [d];
    const total = counts.get(head) ?? 0;
    const room = ROOM[head] ?? AT_MOST;
    if (total <= room + 1) return [d];
    const nth = (seen.get(head) ?? 0) + (joined(shown, i) ? 0 : 1);
    seen.set(head, nth);
    const kept = nth <= room ? [d] : [];
    if (nth > room && !joined(shown, i)) left.set(head, [...(left.get(head) ?? []), nameOf(d)]);
    if (section(shown[i + 1]) === head) return kept;
    const hidden = total - room;
    const names = left.get(head) ?? [];
    return [...kept, { kind: "more" as const, key: `more:${head}`, section: head, hidden, names, title: hidden === total ? `Show all ${hidden}` : `Show ${hidden} more`, machine: "", words: "" }];
  });
}
