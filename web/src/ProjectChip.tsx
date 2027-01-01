import { useContext } from "react";
import { faceOf, Faces } from "./face";

const LOOK: Record<number, string> = {
  130: "text-(--set-chip-green) bg-(--set-chip-green)/(--set-chip-wash)",
  330: "text-(--set-chip-violet) bg-(--set-chip-violet)/(--set-chip-wash)",
  195: "text-(--set-chip-teal) bg-(--set-chip-teal)/(--set-chip-wash)",
  265: "text-(--set-chip-blue) bg-(--set-chip-blue)/(--set-chip-wash)",
  100: "text-(--set-chip-amber) bg-(--set-chip-amber)/(--set-chip-wash)",
  355: "text-(--set-chip-rose) bg-(--set-chip-rose)/(--set-chip-wash)",
};

export function ProjectChip({ project }: { project: string }) {
  const { letters, hue } = faceOf(project, useContext(Faces));
  return (
    <span data-testid="project-chip" aria-hidden="true" title={project} className={`inline-flex shrink-0 rounded-[4px] px-[5px] py-0.5 font-flow-hint text-[10px] leading-[normal] font-semibold ${LOOK[hue]}`}>
      {letters}
    </span>
  );
}
