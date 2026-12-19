import { boardCards, type Destination, type Narrow } from "./jump";

export type Scope = "all" | "sessions" | "ended" | "issues" | "actions";

export type Part = Exclude<Scope, "all">;

export const SCOPES: { id: Scope; name: string; about: string }[] = [
  { id: "all", name: "All", about: "Show everything" },
  { id: "sessions", name: "Sessions", about: "Show only live sessions and shells" },
  { id: "ended", name: "Ended", about: "Show only ended sessions" },
  { id: "issues", name: "Issues", about: "Show only issues and pull requests, with their project and state filters" },
  { id: "actions", name: "Actions", about: "Show only views, actions, settings and new shells" },
];

const PARTS: Record<Part, Destination["kind"][]> = {
  sessions: ["terminal"],
  ended: ["settled"],
  issues: ["card", "found"],
  actions: ["command", "setting", "shell", "archive"],
};

export function inScope(found: Destination[], all: Destination[], scope: Scope, query: string, narrow: Narrow = {}): Destination[] {
  if (scope === "all") return found;
  if (scope === "issues" && query.trim() === "") return boardCards(all, narrow);
  return found.filter((d) => PARTS[scope].includes(d.kind));
}

export function scopeCounts(found: Destination[], all: Destination[], query: string, narrow: Narrow = {}): Record<Part, number> {
  const count = (part: Part) => inScope(found, all, part, query, narrow).length;
  return { sessions: count("sessions"), ended: count("ended"), issues: count("issues"), actions: count("actions") };
}
