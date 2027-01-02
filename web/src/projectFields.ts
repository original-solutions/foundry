import type { MachineHeld, Priority, Project, ProjectFactory, ProjectHost, UnendedRun } from "./api";
import type { MachineView } from "./fleet";
import type { MergeQueue } from "./generated/wire";
import { factoryReads, overflowReads, showLogins, type HostField } from "./projectApi";
import { FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY, FOLLOWED, keyFollows, keyLogins, keyOn, keyPriority, type Followed, type Values } from "./projectSavePlan";
import type { Change, Field, Refusal } from "./reviewDiff";

export const keyDirector = (id: string) => `${id}:director`;
export const keyMachines = (id: string) => `${id}:machines`;
export const keyModel = (id: string) => `${id}:model`;
export const keyEffort = (id: string) => `${id}:effort`;
export const keyBuilder = (id: string) => `${id}:builder`;
export const keyCouncilFirst = (id: string) => `${id}:council_first`;
export const keyCouncil = (id: string) => `${id}:council_gate`;
export const FLEET_MODEL = "fleet:model";
export const FLEET_EFFORT = "fleet:effort";
export const fleetKeys = [FLEET_MODEL, FLEET_EFFORT, FLEET_LOGIN, FLEET_ON, FLEET_PRIORITY];

export const SETTINGS = ["login", "on", "priority", "model", "effort"] as const;
export type Setting = (typeof SETTINGS)[number];
export const COLUMNS: Setting[] = ["on", "priority", "model", "effort"];
export interface Defaults {
  login: string;
  on: boolean;
  priority: Priority;
  model: string;
  effort: string;
}
export const followed = (setting: Setting): setting is Followed => setting === "login" || setting === "on" || setting === "priority";
export const settingKey: Record<Setting, (id: string) => string> = { login: keyLogins, on: keyOn, priority: keyPriority, model: keyModel, effort: keyEffort };
export const fleetKeyOf: Record<Setting, string> = { login: FLEET_LOGIN, on: FLEET_ON, priority: FLEET_PRIORITY, model: FLEET_MODEL, effort: FLEET_EFFORT };
export const SETTING_LABEL: Record<Setting, string> = { login: "GitHub login", on: "Factory", priority: "Priority", model: "Model", effort: "Effort" };
export const SETTING_HELP: Record<Setting, string> = {
  login: "Account for this repository.",
  on: "Allow the factory to claim new issues.",
  priority: "High gets about twice the share of Normal.",
  model: "Model used when a new run starts.",
  effort: "Reasoning effort for new runs.",
};
export const FACTORY_BUILD = "factory-build";
export const BUILDER_LABEL = "Build workflow";
export const BUILDER_HELP = "The skill a build session runs. A run keeps the one it was claimed with.";
export const FOLLOWING = "follows All projects";
export const NOT_SET = "Not set yet";
export const UNSEEDED = "The defaults for GitHub login, Factory and Priority are not set yet. The acting coordinator sets them within about a minute once there is a project and every machine in the fleet is online. Until then each project keeps its own. If a machine is gone for good, remove it in Settings → Machines.";

export const PRIORITIES: { value: Priority; label: string }[] = [
  { value: "high", label: "High" },
  { value: "normal", label: "Normal" },
  { value: "low", label: "Low" },
];

export const MERGE_QUEUES: { value: MergeQueue; label: string }[] = [
  { value: "off", label: "Off" },
  { value: "press", label: "When I press" },
  { value: "auto", label: "Automatic" },
];

export const joinIds = (ids: string[]) => [...ids].sort().join(" ");
export const splitIds = (value: boolean | string | undefined) => (typeof value === "string" ? value.split(" ").filter((id) => id !== "") : []);

export function followValue(setting: Setting, d: Defaults): string {
  if (setting === "model" || setting === "effort") return "";
  return String(d[setting]);
}

export function settingText(setting: Setting, value: string, d?: Defaults): string {
  if (setting === "on") return value === "true" ? "Enabled" : "Disabled";
  if (setting === "priority") return PRIORITIES.find((o) => o.value === value)?.label ?? value;
  if (value === "" && d) return String(d[setting]) || "None";
  return value || "None";
}

export const inWords = (setting: Setting) => (setting === "login" ? SETTING_LABEL.login : SETTING_LABEL[setting].toLowerCase());

export const keyMergeQueue = (id: string) => `${id}:merge_queue`;
export const keyReleaseManager = (id: string) => `${id}:release_manager`;
export const keyVims = (id: string) => `${id}:vims`;
export const keyTemplate = (id: string) => `${id}:template`;
export const keyGate = (id: string) => `${id}:gate`;

export const hostRefusalKey: Record<Exclude<HostField, "login">, (id: string) => string> = { gate: keyGate, template: keyTemplate, fleet: keyOn, vims: keyVims, paused: keyVims };

export interface ProjectRefusal extends Refusal {
  vimsLogin?: true;
  runs?: UnendedRun[];
}

export const queueKeys = (id: string) => [keyMergeQueue(id), keyReleaseManager(id)];
export const followKeys = (id: string) => FOLLOWED.map((setting) => keyFollows(id, setting));
export const factoryKeys = (id: string) => [keyOn(id), keyLogins(id), keyPriority(id), keyDirector(id), keyMachines(id), keyModel(id), keyEffort(id), keyBuilder(id), keyCouncil(id), keyCouncilFirst(id), ...followKeys(id), ...queueKeys(id)];
export const hostKeys = (id: string) => [keyVims(id), keyTemplate(id), keyGate(id)];

export function reviewLines(changes: Change[], projects: Project[], followers: (setting: Setting) => number): Change[] {
  const folded = new Map<string, Change>();
  for (const p of projects)
    for (const setting of FOLLOWED) {
      const follow = changes.find((c) => c.key === keyFollows(p.id, setting));
      if (follow && changes.some((c) => c.key === settingKey[setting](p.id))) folded.set(settingKey[setting](p.id), follow);
    }
  const dropped = new Set([...folded.values()].map((c) => c.key));
  return changes
    .filter((c) => !dropped.has(c.key))
    .map((c) => {
      const setting = SETTINGS.find((s) => fleetKeyOf[s] === c.key);
      if (setting) {
        const n = followers(setting);
        return { ...c, label: `${c.label} (${n === 1 ? "1 project follows" : `${n} projects follow`})` };
      }
      return folded.get(c.key)?.after === FOLLOWING ? { ...c, after: `${c.after} (All projects)` } : c;
    });
}

export interface HostView {
  on: boolean;
  paused: boolean;
  login: string;
  template: string;
  gate_template: string;
}
export const hostView = (h: ProjectHost | undefined): HostView => ({ on: h?.on === true, paused: h?.paused === true, login: h?.login ?? "", template: h?.template ?? "", gate_template: h?.gate_template ?? "" });

export type AllowedChoice = { id: string; label: string };

export function allowedChoices(machines: MachineView[], ids: string[], name: (id: string) => string): AllowedChoice[] {
  const listed = machines.filter((m) => m.listed);
  const left = [...new Set(ids)].filter((id) => !listed.some((m) => m.id === id));
  return [...listed.map((m) => ({ id: m.id, label: m.name })), ...left.map((id) => ({ id, label: `${name(id)} (no longer in the fleet)` }))];
}

export function allowedLine(machines: MachineView[], value: boolean | string | undefined, name: (id: string) => string): string {
  const ids = splitIds(value);
  if (ids.length === 0) return "Any machine";
  return allowedChoices(machines, ids, name)
    .filter((choice) => ids.includes(choice.id))
    .map((choice) => choice.label)
    .join(", ");
}

type Held = Record<string, MachineHeld>;

const buildMachines = (machines: MachineView[], allowed: string[]) => machines.filter((m) => m.listed && (allowed.length === 0 || allowed.includes(m.id)));

export function builderChoices(machines: MachineView[], allowed: string[], held: Held, values: string[]): { value: string; label: string }[] {
  const found = buildMachines(machines, allowed).flatMap((m) => (held[m.id]?.hub ?? []).map((skill) => skill.name));
  const names = [...new Set([...found, ...values])].filter((name) => name !== "" && name !== FACTORY_BUILD).sort();
  return [{ value: "", label: FACTORY_BUILD }, ...names.map((name) => ({ value: name, label: name }))];
}

export function machinesWithoutBuilder(machines: MachineView[], allowed: string[], held: Held, builder: string): string[] {
  const has = (h: MachineHeld) => (builder === "" ? h.skill : (h.hub ?? []).some((skill) => skill.name === builder));
  return buildMachines(machines, allowed)
    .filter((m) => held[m.id] !== undefined && !has(held[m.id]))
    .map((m) => m.id);
}

export function flat(id: string, f: ProjectFactory): Values {
  return {
    [keyOn(id)]: factoryReads(f),
    [keyLogins(id)]: showLogins(f.logins),
    [keyPriority(id)]: f.priority ?? "normal",
    [keyDirector(id)]: f.director ?? "",
    [keyMergeQueue(id)]: f.merge_queue ?? "off",
    [keyReleaseManager(id)]: f.release_manager ?? true,
    [keyMachines(id)]: joinIds(f.machines ?? []),
    [keyModel(id)]: f.model ?? "",
    [keyEffort(id)]: f.effort ?? "",
    [keyBuilder(id)]: f.builder ?? "",
    [keyCouncil(id)]: f.council_gate ?? "",
    [keyCouncilFirst(id)]: f.council_first ?? false,
    ...Object.fromEntries(FOLLOWED.map((setting) => [keyFollows(id, setting), f.follows?.[setting] === true])),
  };
}

export function flatHost(id: string, h: HostView): Values {
  return { [keyVims(id)]: overflowReads(h) || (h.on ? "paused" : false), [keyTemplate(id)]: h.template, [keyGate(id)]: h.gate_template };
}

export function fieldsOf(projects: Project[], vimsIds: Set<string>, allowed: (value: boolean | string) => string): Field<Values>[] {
  const onOff = (v: boolean | string) => (v ? "on" : "off");
  const orFleet = (v: boolean | string) => (v === "" ? "all projects' default" : String(v));
  return [
    { key: FLEET_MODEL, label: "All projects model" },
    { key: FLEET_EFFORT, label: "All projects effort" },
    { key: FLEET_LOGIN, label: "Default GitHub login", show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
    { key: FLEET_ON, label: "All projects factory", show: (v: boolean | string) => (v ? "Enabled" : "Disabled") },
    { key: FLEET_PRIORITY, label: "All projects priority", show: (v: boolean | string) => PRIORITIES.find((o) => o.value === v)?.label ?? String(v) },
    ...projects.flatMap((p) => [
      ...FOLLOWED.map((setting) => ({ key: keyFollows(p.id, setting), label: `${p.name} ${inWords(setting)}`, show: (v: boolean | string) => (v ? FOLLOWING : "its own") })),
      { key: keyModel(p.id), label: `${p.name} model`, show: orFleet },
      { key: keyEffort(p.id), label: `${p.name} effort`, show: orFleet },
      { key: keyCouncil(p.id), label: `${p.name} council review`, show: (v: boolean | string) => (v === "" ? "all projects' default" : councilGateLabel(String(v))) },
      { key: keyCouncilFirst(p.id), label: `${p.name} ask Council before answering`, show: onOff },
      { key: keyBuilder(p.id), label: `${p.name} build workflow`, show: (v: boolean | string) => String(v) || FACTORY_BUILD },
      { key: keyOn(p.id), label: `${p.name} factory`, show: (v: boolean | string) => (v ? "Enabled" : "Disabled") },
      { key: keyLogins(p.id), label: `${p.name} GitHub login`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
      { key: keyDirector(p.id), label: `${p.name} director`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
      { key: keyPriority(p.id), label: `${p.name} priority`, show: (v: boolean | string) => PRIORITIES.find((o) => o.value === v)?.label ?? String(v) },
      { key: keyMachines(p.id), label: `${p.name} allowed machines`, show: allowed },
      { key: keyMergeQueue(p.id), label: `${p.name} merge queue`, show: (v: boolean | string) => MERGE_QUEUES.find((o) => o.value === v)?.label ?? String(v) },
      { key: keyReleaseManager(p.id), label: `${p.name} Release Manager orders the queue`, show: onOff },
      ...(vimsIds.has(p.id)
        ? [
            { key: keyVims(p.id), label: `${p.name} overflow to vims`, show: (v: boolean | string) => (v === "paused" ? "paused" : onOff(v)) },
            { key: keyTemplate(p.id), label: `${p.name} vims template`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
            { key: keyGate(p.id), label: `${p.name} vims gate template`, show: (v: boolean | string) => (v === "" ? "(none)" : String(v)) },
          ]
        : []),
    ]),
  ];
}

export const COUNCIL_LABEL = "Council review";
export const COUNCIL_HELP = "Whether Council reviews pull requests alongside Review Gate.";
export const COUNCIL_FIRST_LABEL = "Ask Council before answering";
export const COUNCIL_FIRST_HELP = "Council checks the issue and this project’s files. If it can’t answer, the run waits for you.";
export const COUNCIL_GATES = [
  { value: "off", label: "Off" },
  { value: "advises", label: "Advises" },
];
export const councilGateLabel = (gate: string) => (gate === "decides" ? "Decides" : (COUNCIL_GATES.find((o) => o.value === gate)?.label ?? gate));

export const withoutMachine = (message: string) => message.replace(/: [0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12} /i, ": ");

export function heldLogins(held: Record<string, MachineHeld>, machines: MachineView[]): string[] {
  const listed = new Set(machines.map((m) => m.id));
  return [...new Set(Object.entries(held).flatMap(([id, h]) => (listed.has(id) ? h.logins : [])))].sort();
}
