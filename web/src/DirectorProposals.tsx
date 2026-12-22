import type { Stamp } from "./generated/wire";

export type SummaryEntry = {
  kind: "summary";
  stamp: Stamp;
  text: string;
  learnings: { project: string; project_name: string; text: string; events: string[]; saved: boolean }[];
};

export function DirectorProposals({ summary }: { summary: SummaryEntry }) {
  return summary.learnings.length === 0 ? null : <section />;
}
