import { describe, expect, it } from "vitest";
import type { MachineView } from "./fleet";
import { ACCOUNTS_SINCE, AWAY_SINCE, BUILDER_SINCE, COUNCIL_FIRST_SINCE, COUNCIL_GATE_SINCE, COUNCIL_MEMBERS_SINCE, COUNCIL_SETTINGS_SINCE, DETAILED_SESSIONS_SINCE, DIRECTOR_SETTINGS_SINCE, FLEET_LIMITS_SINCE, LEARNINGS_SINCE, LESSONS_SINCE, MACHINE_PAUSE_SINCE, MIN_PROTOCOL, PROJECT_DEFAULTS_SINCE, PROJECT_MODEL_SINCE, REVIEW_PERSONAS_SINCE } from "./generated/limits";
import { actingCoordinator, FAMILIES, settingAccess, type Family } from "./settingAccess";

const PEER = "machine-2";
const HERE = "machine-1";

const since: Record<Family, number> = {
  factory: MIN_PROTOCOL,
  host: MIN_PROTOCOL,
  schedule: MIN_PROTOCOL,
  skill: MIN_PROTOCOL,
  lesson: LESSONS_SINCE,
  account: ACCOUNTS_SINCE,
  director: DIRECTOR_SETTINGS_SINCE,
  learning: LEARNINGS_SINCE,
  pause: MACHINE_PAUSE_SINCE,
  council: COUNCIL_SETTINGS_SINCE,
  council_members: COUNCIL_MEMBERS_SINCE,
  council_gate: COUNCIL_GATE_SINCE,
  council_first: COUNCIL_FIRST_SINCE,
  away: AWAY_SINCE,
  project_model: PROJECT_MODEL_SINCE,
  project_defaults: PROJECT_DEFAULTS_SINCE,
  fleet_limits: FLEET_LIMITS_SINCE,
  review_gate: REVIEW_PERSONAS_SINCE,
  project_builder: BUILDER_SINCE,
  detailed_sessions: DETAILED_SESSIONS_SINCE,
};

const reason: Record<Family, string> = {
  factory: `A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`,
  host: `A host setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`,
  schedule: `A schedule can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`,
  skill: `A skill can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`,
  lesson: `A lesson can be edited once the acting coordinator speaks protocol ${LESSONS_SINCE}`,
  account: `An account setting can be edited once the acting coordinator speaks protocol ${ACCOUNTS_SINCE}`,
  director: `A Director setting can be edited once the acting coordinator speaks protocol ${DIRECTOR_SETTINGS_SINCE}`,
  learning: `A learning can be edited once the acting coordinator speaks protocol ${LEARNINGS_SINCE}`,
  pause: `A machine pause can be edited once the acting coordinator speaks protocol ${MACHINE_PAUSE_SINCE}`,
  council: `A council setting can be edited once the acting coordinator speaks protocol ${COUNCIL_SETTINGS_SINCE}`,
  council_members: `A council member can be edited once the acting coordinator speaks protocol ${COUNCIL_MEMBERS_SINCE}`,
  council_gate: `The council's gate can be edited once the acting coordinator speaks protocol ${COUNCIL_GATE_SINCE}`,
  council_first: `Ask Council before answering can be edited once the acting coordinator speaks protocol ${COUNCIL_FIRST_SINCE}`,
  away: `A notification setting can be edited once the acting coordinator speaks protocol ${AWAY_SINCE}`,
  project_model: `A project's own model or effort can be edited once the acting coordinator speaks protocol ${PROJECT_MODEL_SINCE}`,
  project_defaults: `A default for every project can be edited once the acting coordinator speaks protocol ${PROJECT_DEFAULTS_SINCE}`,
  fleet_limits: `A limit for every machine can be edited once the acting coordinator speaks protocol ${FLEET_LIMITS_SINCE}`,
  review_gate: `A review gate setting can be edited once the acting coordinator speaks protocol ${REVIEW_PERSONAS_SINCE}`,
  project_builder: `A project's build workflow can be edited once the acting coordinator speaks protocol ${BUILDER_SINCE}`,
  detailed_sessions: `A detailed sessions setting can be edited once the acting coordinator speaks protocol ${DETAILED_SESSIONS_SINCE}`,
};

const peer = { machine: PEER, here: false };

describe("settingAccess", () => {
  it("lists each family the daemon gates", () => {
    expect([...FAMILIES].sort()).toEqual(["account", "away", "council", "council_first", "council_gate", "council_members", "detailed_sessions", "director", "factory", "fleet_limits", "host", "learning", "lesson", "pause", "project_builder", "project_defaults", "project_model", "review_gate", "schedule", "skill"]);
  });

  describe.each(FAMILIES)("the %s family", (family) => {
    it("is editable when the acting coordinator speaks its protocol", () => {
      expect(settingAccess(family, peer, { [PEER]: since[family] }, 33)).toEqual({ editable: true });
    });

    it("is editable when the acting coordinator speaks a later protocol", () => {
      expect(settingAccess(family, peer, { [PEER]: since[family] + 1 }, 33)).toEqual({ editable: true });
    });

    it("is not editable when the acting coordinator is too old, and says why in the daemon's words", () => {
      expect(settingAccess(family, peer, { [PEER]: since[family] - 1 }, 33)).toEqual({ editable: false, reason: reason[family] });
    });

    it("reads the serving machine's own protocol when the serving machine acts", () => {
      expect(settingAccess(family, { machine: HERE, here: true }, { [PEER]: 1 }, since[family])).toEqual({ editable: true });
      expect(settingAccess(family, { machine: HERE, here: true }, { [PEER]: 99 }, since[family] - 1)).toEqual({ editable: false, reason: reason[family] });
    });

    it("is editable with no coordinator online", () => {
      expect(settingAccess(family, undefined, { [PEER]: 1 }, 1)).toEqual({ editable: true });
    });

    it("is editable when the acting coordinator's protocol is unknown", () => {
      expect(settingAccess(family, peer, {}, 1)).toEqual({ editable: true });
      expect(settingAccess(family, peer, undefined, 1)).toEqual({ editable: true });
      expect(settingAccess(family, { machine: HERE, here: true }, {}, undefined)).toEqual({ editable: true });
    });
  });

  it("never disables a factory setting, whose family the oldest protocol a peer may speak carries", () => {
    expect(settingAccess("factory", peer, { [PEER]: MIN_PROTOCOL }, 33)).toEqual({ editable: true });
  });
});

describe("settingAccess leaves value-dependent gates to the refusal at Save", () => {
  const at = (family: Family) => settingAccess(family, peer, { [PEER]: since[family] }, 33);

  it.each([
    ["POOL_SINCE, a factory pool the coordinator cannot carry", "factory"],
    ["RELAY_TURNS_SINCE, a host relay the coordinator cannot carry", "host"],
    ["the Director login, changes_director and held_back_for_director", "factory"],
    ["the schedule-change gate", "schedule"],
    ["the re-add gate", "account"],
  ] as [string, Family][])("does not cover %s", (_gate, family) => {
    expect(at(family)).toEqual({ editable: true });
  });
});

describe("actingCoordinator", () => {
  const machine = (id: string, over: Partial<MachineView> = {}): MachineView => ({
    id,
    name: id,
    listed: true,
    status: "online",
    sample: { update_refused: null, version: null, update_ready: null },
    workspaces: [],
    ...over,
  });

  it("is the machine the Machines page marks coordinator", () => {
    expect(actingCoordinator([machine(HERE), machine(PEER, { acting: true })], HERE)).toEqual({ machine: PEER, here: false });
  });

  it("knows when the serving machine is the one acting", () => {
    expect(actingCoordinator([machine(HERE, { acting: true }), machine(PEER)], HERE)).toEqual({ machine: HERE, here: true });
  });

  it("is none when no machine acts, or the one marked acting is not online", () => {
    expect(actingCoordinator([machine(HERE), machine(PEER)], HERE)).toBeUndefined();
    expect(actingCoordinator([machine(HERE), machine(PEER, { acting: true, status: "offline" })], HERE)).toBeUndefined();
    expect(actingCoordinator([machine(HERE), machine(PEER, { acting: true, status: "unknown" })], HERE)).toBeUndefined();
  });
});
