import type { Project } from "./api";
import type { Destination } from "./jump";
import type { Act, NewTaskFrom } from "./TerminalMenu";

export type Chosen = "named" | "here" | "filter" | "first";

export type NewTask = Extract<Destination, { kind: "workspace" }>;

export interface Where {
  here?: string;
  filter?: string;
}

const PLUS = "M8 3v10M3 8h10";

export const chosenText: Record<Chosen, string> = {
  named: "You typed it first.",
  here: "The project of the terminal you have open.",
  filter: "Flow shows only its cards.",
  first: "The first project, since nothing typed or open names one.",
};

function chosen(projects: Project[], named: Project | undefined, { here, filter }: Where): { project?: Project; chosen?: Chosen } {
  if (projects.length < 2) return {};
  const by = (id: string | undefined) => projects.find((p) => p.id === id);
  if (named) return { project: named, chosen: "named" };
  const open = by(here);
  if (open) return { project: open, chosen: "here" };
  const shown = by(filter);
  if (shown) return { project: shown, chosen: "filter" };
  return { project: projects[0], chosen: "first" };
}

export function newTask(query: string, projects: Project[], where: Where = {}): NewTask {
  const said = query.trim().replace(/\s+/g, " ");
  const [first = "", ...rest] = said.split(" ");
  const lead = first.replace(/:$/, "").toLowerCase();
  const named = projects.length > 1 && rest.length > 0 ? projects.find((p) => p.name.toLowerCase() === lead) : undefined;
  const name = named ? rest.join(" ") : said;
  const { project, chosen: why } = chosen(projects, named, where);
  return { kind: "workspace", key: "new-workspace", name, title: `New task “${name}”${project ? ` in ${project.name}` : ""}`, machine: "", words: "", project, chosen: why };
}

export function taskActs(d: NewTask, projects: Project[], onNewTask: ((from: NewTaskFrom) => void) | undefined): Act[] {
  const own = d.project;
  if (!onNewTask || !own) return [];
  return [own, ...projects.filter((p) => p.id !== own.id)].map((p) => ({
    key: `task-in-${p.id}`,
    label: `New task in ${p.name}`,
    icon: PLUS,
    run: () => onNewTask({ project: p.id, task: d.name, name: "" }),
    group: "new",
  }));
}
