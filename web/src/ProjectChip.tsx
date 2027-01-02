import { letters } from "./face";
import { chipShape, chipStyle, projectTone } from "./projectTone";

export function ProjectChip({ id, projects }: { id: string; projects: { id: string; name: string }[] }) {
  const name = projects.find((p) => p.id === id)?.name;
  return (
    <span data-testid="project-chip" aria-hidden title={name} className={`inline-flex shrink-0 ${chipShape}`} style={chipStyle(projectTone(id, projects))}>
      {name === undefined ? "?" : letters(name)}
    </span>
  );
}
