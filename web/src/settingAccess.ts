import type { MachineView } from "./fleet";
import { ACCOUNTS_SINCE, AWAY_SINCE, BUILDER_SINCE, COUNCIL_FIRST_SINCE, COUNCIL_GATE_SINCE, COUNCIL_MEMBERS_SINCE, COUNCIL_SETTINGS_SINCE, DETAILED_SESSIONS_SINCE, DIRECTOR_SETTINGS_SINCE, FLEET_LIMITS_SINCE, LEARNINGS_SINCE, LESSONS_SINCE, MACHINE_PAUSE_SINCE, MIN_PROTOCOL, PROJECT_DEFAULTS_SINCE, PROJECT_MODEL_SINCE, REVIEW_PERSONAS_SINCE } from "./generated/limits";

export type Family = "factory" | "host" | "schedule" | "skill" | "lesson" | "account" | "director" | "learning" | "pause" | "council" | "council_members" | "council_gate" | "council_first" | "away" | "project_model" | "project_defaults" | "fleet_limits" | "review_gate" | "project_builder" | "detailed_sessions";

export type Access = { editable: true } | { editable: false; reason: string };

export interface Acting {
  machine: string;
  here: boolean;
}

const families: Record<Family, { since: number; noun: string }> = {
  factory: { since: MIN_PROTOCOL, noun: "A factory setting" },
  host: { since: MIN_PROTOCOL, noun: "A host setting" },
  schedule: { since: MIN_PROTOCOL, noun: "A schedule" },
  skill: { since: MIN_PROTOCOL, noun: "A skill" },
  lesson: { since: LESSONS_SINCE, noun: "A lesson" },
  account: { since: ACCOUNTS_SINCE, noun: "An account setting" },
  director: { since: DIRECTOR_SETTINGS_SINCE, noun: "A Director setting" },
  learning: { since: LEARNINGS_SINCE, noun: "A learning" },
  pause: { since: MACHINE_PAUSE_SINCE, noun: "A machine pause" },
  council: { since: COUNCIL_SETTINGS_SINCE, noun: "A council setting" },
  council_members: { since: COUNCIL_MEMBERS_SINCE, noun: "A council member" },
  council_gate: { since: COUNCIL_GATE_SINCE, noun: "The council's gate" },
  council_first: { since: COUNCIL_FIRST_SINCE, noun: "Ask Council before answering" },
  away: { since: AWAY_SINCE, noun: "A notification setting" },
  project_model: { since: PROJECT_MODEL_SINCE, noun: "A project's own model or effort" },
  project_defaults: { since: PROJECT_DEFAULTS_SINCE, noun: "A default for every project" },
  fleet_limits: { since: FLEET_LIMITS_SINCE, noun: "A limit for every machine" },
  review_gate: { since: REVIEW_PERSONAS_SINCE, noun: "A review gate setting" },
  project_builder: { since: BUILDER_SINCE, noun: "A project's build workflow" },
  detailed_sessions: { since: DETAILED_SESSIONS_SINCE, noun: "A detailed sessions setting" },
};

export const FAMILIES = Object.keys(families) as Family[];

export function settingAccess(family: Family, acting: Acting | undefined, protocols: Record<string, number> | undefined, protocol: number | undefined): Access {
  if (!acting) return { editable: true };
  const speaks = acting.here ? protocol : protocols?.[acting.machine];
  const { since, noun } = families[family];
  if (speaks === undefined || speaks >= since) return { editable: true };
  return { editable: false, reason: `${noun} can be edited once the acting coordinator speaks protocol ${since}` };
}

export function actingCoordinator(machines: MachineView[], here: string | undefined): Acting | undefined {
  const acting = machines.find((m) => m.acting);
  if (!acting || acting.status !== "online") return undefined;
  return { machine: acting.id, here: acting.id === here };
}
