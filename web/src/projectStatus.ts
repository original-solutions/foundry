import type { FactoryStatus, Project, ProjectFactory } from "./api";
import { issueShown, readyBlocked, runParts, upNext } from "./factory";
import { needsActionOnProject, type Problem, type Shown } from "./factoryReadout";
import { followed, followValue, keyVims, NOT_SET, settingKey, settingText, type Setting } from "./projectFields";
import { keyFollows, keyOn, type Values } from "./projectSavePlan";
import { rightNow } from "./slots";
import type { ProjectsDraft } from "./useProjectsDraft";

export type StatusTone = "busy" | "quiet" | "stopped";

export interface StatusWords {
  lead?: string;
  line: string;
  tone: StatusTone;
}

const IDLE = "Idle: ";

export const claimsWork = (saved: ProjectFactory, now: Values, id: string) => now[keyOn(id)] === true || (!saved.on && now[keyVims(id)] === true);

export const problemsOf = (shown: Shown | undefined): Problem[] => shown?.facts.problems.filter((problem) => needsActionOnProject(shown.entry, problem)) ?? [];

export const lacksConfig = (shown: Shown | undefined) => problemsOf(shown).some((problem) => problem.createConfig);

function workWords(status: FactoryStatus | undefined): StatusWords {
  if (!status) return { line: "no status yet", tone: "quiet" };
  const { building, gates, waiting, blocked } = rightNow([status]);
  const working = building + gates > 0;
  const held = upNext(status).filter(readyBlocked);
  if (!working && waiting === 0 && blocked > 0) {
    const [first] = held;
    const on = (first.blocked_by ?? []).map(({ repo = "", number }) => `${repo}${issueShown(number)}`).join(", ");
    return { line: blocked === 1 ? `idle · ${issueShown(first.issue)} waits on ${on}` : `idle · ${blocked} blocked`, tone: "quiet" };
  }
  const only = building === 1 && gates + waiting + blocked === 0 ? status.runs.find((run) => run.holds_slot === true) : undefined;
  if (only && runParts(only)?.attempt === 1) return { line: "1 building, first attempt", tone: "busy" };
  const counted: [number, string][] = [
    [building, "building"],
    [gates, "in the gate"],
    [waiting, "ready"],
    [blocked, "blocked"],
  ];
  const parts = counted.filter(([count]) => count > 0).map(([count, what]) => `${count} ${what}`);
  if (parts.length > 0) return { line: parts.join(" · "), tone: working ? "busy" : "quiet" };
  return status.idle ? { line: "idle", tone: "quiet" } : { lead: "done for now", line: "nothing ready", tone: "quiet" };
}

function problemWords(problem: Problem): StatusWords {
  if (problem.createConfig) return { lead: "stopped", line: ".dw/config.yml is missing", tone: "stopped" };
  const line = problem.line ?? "";
  return line.startsWith(IDLE) ? { lead: "stopped", line: line.slice(IDLE.length), tone: "stopped" } : { line, tone: "stopped" };
}

export function projectStatus({ project: p, saved, now, shown, status, unread }: { project: Project; saved: ProjectFactory | undefined; now: Values; shown: Shown | undefined; status: FactoryStatus | undefined; unread: string | undefined }): StatusWords | undefined {
  if (!saved) return undefined;
  const [problem] = problemsOf(shown);
  if (problem) return problemWords(problem);
  if (!claimsWork(saved, now, p.id)) return { line: "factory off", tone: "quiet" };
  return unread ? { line: unread, tone: "quiet" } : workWords(status);
}

export const statusLine = ({ lead, line }: StatusWords) => (lead ? `${lead} · ${line}` : line);

export function settingOn({ values, defaults, hasDefault, followsIn }: ProjectsDraft, id: string, setting: Setting) {
  const inherited = followsIn(id, setting, values);
  return {
    keys: [settingKey[setting](id), ...(followed(setting) ? [keyFollows(id, setting)] : [])],
    inherited,
    overridden: !inherited && hasDefault(setting),
    byDefault: hasDefault(setting) ? settingText(setting, followValue(setting, defaults), defaults) : NOT_SET,
  };
}

export const counted = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;
