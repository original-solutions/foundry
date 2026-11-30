import type { Changes, Shipping } from "./api";

export type Stage = "here" | "pushed" | "review" | "merged";

export const stages: { stage: Stage; name: string; hint: string }[] = [
  { stage: "here", name: "Only here", hint: "Edits or commits GitHub does not have yet" },
  { stage: "pushed", name: "Pushed", hint: "The branch is on GitHub, with no open pull request" },
  { stage: "review", name: "In review", hint: "A pull request is open" },
  { stage: "merged", name: "Merged", hint: "Its pull request merged" },
];

export function stageOf(changes: Changes, shipping?: Shipping): Stage | "none" {
  const pr = shipping?.pr;
  if (pr?.state === "merged") return "merged";
  if (pr?.state === "open") return "review";
  if (pr?.state === "closed") return "pushed";
  if (shipping?.pushed && changes.commits.length > 0) return "pushed";
  if (changes.commits.length > 0 || changes.files.length > 0) return "here";
  return "none";
}

export const stageIndex = (stage: Stage) => stages.findIndex((s) => s.stage === stage);
