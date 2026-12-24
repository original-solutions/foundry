import type { FactoryStatus, Project } from "../api";
import type { FlowFilter } from "./filter";

export type HeadLine = { project: string; name?: string; line?: string; again: boolean; seen: string };

export function queueLines(factory: Record<string, FactoryStatus> | undefined, projects: Pick<Project, "id" | "name">[], filter: FlowFilter): HeadLine[] {
  const onBoard = projects.filter((p) => filter.project === undefined || filter.project === p.id);
  return onBoard.flatMap(({ id, name }) => {
    const status = factory?.[id];
    const queue = status?.queue;
    if (!queue?.line && !queue?.try_again) return [];
    return [{ project: id, name: onBoard.length > 1 ? name : undefined, line: queue.line, again: queue.try_again === true, seen: JSON.stringify([status?.pass, queue]) }];
  });
}
