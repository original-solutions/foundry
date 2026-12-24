import { providerLabel } from "./accounts";
import { MAX_CARRIED_FILE, type Project, type When } from "./api";
import { safeBranch, sameBranch } from "./branch";
import type { Draft } from "./composerDraft";
import { promptOf } from "./FirstPrompt";
import type { WorkspaceView } from "./fleet";
import type { CreateInput } from "./launch";
import { limitChange, limitInRange, limitOf, scheduleStem, type Limit, type NewSchedule } from "./scheduleApi";
import type { HubSkill } from "./generated/wire";
import { namedSkill } from "./slashSkills";
import type { Planned } from "./SplitTasks";
import { ITEM, listOf } from "./tasks";

export const filesNeedTask = (agent: string) => `Say what ${agent} should do with the files`;
export const filesNeedMachine = "Pick a machine to send files with the task";
export const noSkill = (machine: string, skill: string) => `${machine} has no ${skill} skill. Pick a machine that has it, or let Foundry choose.`;
export const filesTooBig = (name: string) => `${name} is over ${MAX_CARRIED_FILE >> 20} MB, the most sent to another machine`;

const NAME_WORDS = 5;
const NAME_AT_MOST = 40;

const githubLink = /^https?:\/\/(?:www\.)?github\.com\/[^/]+\/[^/]+\/(pull|issues)\/(\d+)(?:[/?#]\S*)?$/;
const reference = /^(pr|issue)#(\d+)$/;
const number = /^#(\d+)$/;

const bare = (word: string) => word.replace(/^[(<[]+/, "").replace(/[)>\].!?,;:…]+$/u, "");

function nameWords(line: string): string[] {
  const words = line.trim().toLowerCase().split(/\s+/);
  if (words[0]?.startsWith("/")) words[0] = words[0].slice(1);
  const kept: string[] = [];
  for (let i = 0; i < words.length; i++) {
    const word = bare(words[i]);
    const link = githubLink.exec(word);
    const ref = reference.exec(word);
    const next = number.exec(bare(words[i + 1] ?? ""));
    if (link) kept.push(link[1] === "pull" ? "pr" : "issue", link[2]);
    else if (ref) kept.push(ref[1], ref[2]);
    else if ((word === "pr" || word === "issue") && next) {
      kept.push(word, next[1]);
      i++;
    } else if (!/^https?:\/\//.test(word) && words[i]) kept.push(words[i]);
  }
  return kept;
}

export function taskName(task: string): string {
  const line = task.split("\n").find((l) => l.trim() !== "") ?? "";
  let name = "";
  for (const word of nameWords(line.trim().replace(ITEM, "")).slice(0, NAME_WORDS)) {
    const next = name ? `${name} ${word}` : word;
    if (next.length > NAME_AT_MOST) break;
    name = next;
  }
  return name.replace(/[.!?,;:…]+$/u, "");
}

function holder(name: string, project: Project | undefined, workspaces: WorkspaceView[]) {
  const branch = safeBranch(name);
  return project ? workspaces.find((w) => w.project === project.name && w.branch !== null && sameBranch(w.branch, branch)) : undefined;
}

const NAME_TRIES = 20;

function freeNames(name: string, project: Project | undefined, workspaces: WorkspaceView[]): string[] {
  if (!name) return [];
  const names: string[] = [];
  const branches: string[] = [];
  for (let n = 1; n <= NAME_TRIES + workspaces.length && names.length < NAME_TRIES; n++) {
    const next = n === 1 ? name : `${name} ${n}`;
    const branch = safeBranch(next);
    if (branches.some((b) => sameBranch(b, branch))) continue;
    branches.push(branch);
    if (!holder(next, project, workspaces)) names.push(next);
  }
  return names;
}

function planOf(items: string[], project: Project | undefined, workspaces: WorkspaceView[]): Planned[] {
  const plan: Planned[] = [];
  for (const prompt of items) {
    const before = plan.map((p) => safeBranch(p.name));
    const [name = "", ...then] = freeNames(taskName(prompt), project, workspaces).filter((next) => !before.some((b) => sameBranch(b, safeBranch(next))));
    plan.push({ name, then, prompt });
  }
  return plan;
}

export function machineOf(drafted: string | undefined, vims: boolean): string | undefined {
  return drafted === "vims" && !vims ? undefined : drafted;
}

export function scheduleOf({
  project,
  base,
  name,
  model,
  prompt,
  when,
  zone,
  effort,
  limit = limitOf({}),
}: {
  project: Project | undefined;
  base: string;
  name: string;
  model: string;
  prompt: string | undefined;
  when: When | undefined;
  zone: string;
  effort?: string;
  limit?: Limit;
}): NewSchedule | undefined {
  if (!(project && prompt && name && model.trim() && when && limitInRange(limit))) return undefined;
  return { project: project.id, base: base.trim(), name, model: model.trim(), prompt, when, zone, ...(effort === undefined ? {} : { effort }), ...limitChange(limitOf({}), limit) };
}

export interface PlanInput {
  draft: Pick<Draft, "task" | "name" | "model">;
  machine: string | undefined;
  repeating: boolean;
  split: boolean;
  attaching: boolean;
  busy: boolean;
  made: boolean;
  scheduled: boolean;
  tooBig: { name: string } | undefined;
  sending: NewSchedule | undefined;
  limitOff?: string;
  sent: CreateInput[] | undefined;
  project: Project | undefined;
  workspaces: WorkspaceView[];
  launch: { pending: boolean; name: string | undefined };
  agent?: string;
  skills?: { all: HubSkill[]; there: { name: string; hub: HubSkill[] } | undefined };
}

function lacking(prompts: (string | undefined)[], repeating: boolean, skills: PlanInput["skills"]): string | undefined {
  const there = repeating ? undefined : skills?.there;
  if (!there) return undefined;
  for (const prompt of prompts) {
    const skill = prompt ? namedSkill(prompt, skills?.all ?? []) : undefined;
    if (skill && !there.hub.some((s) => s.name === skill)) return noSkill(there.name, skill);
  }
  return undefined;
}

export function composerPlan({ draft, machine, repeating, split, attaching, busy, made, scheduled, tooBig, sending, limitOff, sent, project, workspaces, launch, agent = providerLabel("claude"), skills }: PlanInput) {
  const { task, name, model } = draft;
  const prompt = promptOf(task);
  const suggestions = repeating ? [scheduleStem(taskName(task))].filter(Boolean) : freeNames(taskName(task), project, workspaces);
  const suggested = suggestions[0] ?? "";
  const chosen = name.trim() || suggested;
  const unfree = !suggested && taskName(task) ? taskName(task) : "";
  const taken = repeating ? undefined : name.trim() ? holder(name.trim(), project, workspaces) : unfree ? holder(unfree, project, workspaces) : undefined;
  const shown = (launch.pending || made) && launch.name ? launch.name : chosen;
  const branch = repeating ? `${safeBranch(shown)}-YYMMDD-HHMM` : safeBranch(shown);
  const items = listOf(task);
  const plan: Planned[] | undefined = sent ? sent.map((input) => ({ name: input.name, then: input.then, prompt: input.prompt ?? "" })) : split && items && !attaching ? planOf(items, project, workspaces) : undefined;
  const missing = lacking(plan ? plan.map((p) => p.prompt) : [prompt], repeating, skills);
  const ready = repeating
    ? sending !== undefined && !busy && !scheduled
    : plan
      ? Boolean(project && model.trim()) && plan.every((p) => p.name) && !busy && !missing
      : Boolean(project && chosen && model.trim()) && !taken && !busy && !made && !missing && (!attaching || (Boolean(prompt) && machine !== "choose" && machine !== "vims" && !tooBig));
  const startOff =
    ready || busy || made || !project || scheduled
      ? undefined
      : repeating
        ? !prompt
          ? "Write the task to schedule"
          : !chosen
            ? "Name the workspace to schedule it"
            : !model.trim()
              ? "Name the model to run"
              : !sending
                ? (limitOff ?? "Set the time it runs at")
                : undefined
        : missing
          ? missing
          : attaching && !prompt
            ? filesNeedTask(agent)
            : attaching && (machine === "choose" || machine === "vims")
              ? filesNeedMachine
              : tooBig
                ? filesTooBig(tooBig.name)
                : !plan && !chosen
                  ? "Write a task, or name the workspace, to start"
                  : !model.trim()
                    ? "Name the model to run"
                    : undefined;
  return { prompt, suggestions, suggested, chosen, unfree, taken, shown, branch, items, plan, ready, startOff, noSkill: missing };
}
