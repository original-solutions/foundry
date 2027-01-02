import type { FactoryStatus, Project, ProjectFactory } from "./api";
import { IDLE_LEAD, inRepo, inReview, issueShown, readyBlocked, runParts, upNext } from "./factory";
import { needsActionOnProject, stopsFactory, type Problem, type Shown } from "./factoryReadout";
import { COUNCIL_LABEL, councilGateLabel, followed, followValue, keyCouncil, keyVims, NOT_SET, type Setting, SETTING_LABEL, settingKey, SETTINGS, settingText } from "./projectFields";
import { keyFollows, keyOn, type Values } from "./projectSavePlan";
import { rightNow } from "./slots";
import type { ProjectsDraft } from "./useProjectsDraft";

export type StatusTone = "busy" | "quiet" | "stopped" | "problem";

export interface StatusWords {
  lead?: string;
  line: string;
  detail?: string;
  more?: string[];
  tone: StatusTone;
}

export const claimsWork = (saved: ProjectFactory, now: Values, id: string) => now[keyOn(id)] === true || (!saved.on && now[keyVims(id)] === true);

export const problemsOf = (shown: Shown | undefined): Problem[] => shown?.facts.problems.filter((problem) => needsActionOnProject(shown.entry, problem)) ?? [];

export const lacksConfig = (shown: Shown | undefined) => problemsOf(shown).some((problem) => problem.createConfig);

function workWords(status: FactoryStatus | undefined): StatusWords {
  if (!status) return { line: "no status yet", tone: "quiet" };
  const { building, freeing, gates, waiting, blocked } = rightNow([status]);
  const working = building + freeing + gates > 0;
  const held = upNext(status).filter(readyBlocked);
  const review = status.runs.filter(inReview).length;
  const attention = status.held_up.length;
  const more = [...(review > 0 ? [`${review} in review`] : []), ...(attention > 0 ? [`${attention} ${attention === 1 ? "needs" : "need"} attention`] : [])];
  if (!working && waiting === 0 && blocked > 0) {
    const [first] = held;
    const on = (first.blocked_by ?? []).map(({ repo, number }) => inRepo(repo, number)).join(", ");
    return { line: blocked === 1 ? `idle · ${issueShown(first.issue)} waits on ${on}` : `idle · ${blocked} blocked`, more, tone: "quiet" };
  }
  const only = building === 1 && freeing + gates + waiting + blocked === 0 ? status.runs.find((run) => run.holds_slot === true) : undefined;
  if (only && runParts(only)?.attempt === 1) return { line: "1 building", detail: "first attempt", more, tone: "busy" };
  const counted: [number, string][] = [
    [building, "building"],
    [freeing, "freeing up"],
    [gates, "in the gate"],
    [waiting, "ready"],
    [blocked, "blocked"],
  ];
  const parts = counted.filter(([count]) => count > 0).map(([count, what]) => `${count} ${what}`);
  if (parts.length > 0) return { line: parts.join(" · "), more, tone: working ? "busy" : "quiet" };
  if (more.length > 0) return { line: more.join(" · "), tone: "quiet" };
  if (status.runs.length > 0) return { line: "nothing ready", tone: "quiet" };
  return status.idle ? { line: "idle", tone: "quiet" } : { lead: "done for now", line: "nothing ready", tone: "quiet" };
}

function problemWords(problem: Problem, stops: boolean): StatusWords {
  if (!stops) return { line: problem.line ?? "", tone: "problem" };
  if (problem.createConfig) return { lead: "stopped", line: ".dw/config.yml is missing", tone: "stopped" };
  const line = problem.line ?? "";
  return line.startsWith(IDLE_LEAD) ? { lead: "stopped", line: line.slice(IDLE_LEAD.length), tone: "stopped" } : { line, tone: "stopped" };
}

export function projectStatus({ project: p, saved, now, shown, status, unread }: { project: Project; saved: ProjectFactory | undefined; now: Values; shown: Shown | undefined; status: FactoryStatus | undefined; unread: string | undefined }): StatusWords | undefined {
  if (!saved) return undefined;
  const problems = problemsOf(shown);
  const stopping = shown && problems.find((problem) => stopsFactory(shown.entry, problem));
  const problem = stopping ?? problems[0];
  if (problem) return problemWords(problem, problem === stopping);
  if (!claimsWork(saved, now, p.id)) return { line: "factory off", tone: "quiet" };
  return unread ? { line: unread, tone: "quiet" } : workWords(status);
}

export const statusLine = ({ lead, line, detail, more = [] }: StatusWords) => [...(lead ? [lead] : []), detail ? `${line}, ${detail}` : line, ...more].join(" · ");

export const phoneStatusLine = ({ line, detail, more = [] }: StatusWords) => [`${line.charAt(0).toUpperCase()}${line.slice(1)}`, ...(detail ? [detail] : []), ...more].join(" · ");

export function settingOn({ values, defaults, hasDefault, followsIn }: ProjectsDraft, id: string, setting: Setting) {
  const inherited = followsIn(id, setting, values);
  return {
    keys: [settingKey[setting](id), ...(followed(setting) ? [keyFollows(id, setting)] : [])],
    inherited,
    overridden: !inherited && hasDefault(setting),
    byDefault: hasDefault(setting) ? settingText(setting, followValue(setting, defaults), defaults) : NOT_SET,
  };
}

export function rowSettings({ savedOf, shownOf, ownsCouncil, values }: ProjectsDraft, id: string) {
  const council = savedOf(id) && ownsCouncil(id, values) ? [`${COUNCIL_LABEL}: ${councilGateLabel(String(values[keyCouncil(id)]))}`] : [];
  return { council, described: [...SETTINGS.map((setting) => `${SETTING_LABEL[setting]}: ${shownOf(id, setting) || "uses default"}`), ...council].join(", ") };
}

export const counted = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;
