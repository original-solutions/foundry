import { describe, expect, it } from "vitest";
import type { Capabilities, MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { hostTokenAccess, machineAccess, takesStartChoices } from "./machineAccess";
import { integrationOf } from "./integrations";
import { ME, OTHER } from "./test-fixtures";

const taking = (machine_settings: boolean, hosts: boolean): Capabilities => ({ machine_settings, hosts });
const machine = (id: string): MachineView => ({ id, name: id, listed: true, status: "online", sample: null, workspaces: [] });

describe("machineAccess", () => {
  it("lets the shared settings be edited whatever the machine", () => {
    expect(machineAccess(machine(OTHER), {}, ME).shared).toEqual({ editable: true });
  });

  it("is editable for a machine whose link takes machine settings", () => {
    expect(machineAccess(machine(OTHER), { [OTHER]: taking(true, false) }, ME).kept).toEqual({ editable: true });
  });

  it("is offline for a machine with no capabilities entry", () => {
    expect(machineAccess(machine(OTHER), {}, ME).kept).toEqual({ editable: false, reason: "offline" });
  });

  it("is older for a machine whose link does not take machine settings", () => {
    expect(machineAccess(machine(OTHER), { [OTHER]: taking(false, false) }, ME).kept).toEqual({ editable: false, reason: "older" });
  });

  it("is editable for the machine serving the page with no entry", () => {
    expect(machineAccess(machine(ME), {}, ME).kept).toEqual({ editable: true });
  });

  it("is editable for the machine serving the page without the capability", () => {
    expect(machineAccess(machine(ME), { [ME]: taking(false, false) }, ME).kept).toEqual({ editable: true });
  });
});

describe("hostTokenAccess", () => {
  const access = (capabilities: Record<string, Capabilities>, here: string | undefined = ME, id = OTHER) => hostTokenAccess(machine(id), capabilities, here, integrationOf("vims")!, { logins: [], skill: false, default: null, gateway: null, vims: false });

  it("is editable on a machine whose link has the host's capability", () => {
    expect(access({ [OTHER]: taking(true, true) })).toEqual({ editable: true });
  });

  it("is older where the link lacks the host's capability, where the rest of the section is editable", () => {
    expect(access({ [OTHER]: taking(true, false) })).toEqual({ editable: false, reason: "older" });
    expect(machineAccess(machine(OTHER), { [OTHER]: taking(true, false) }, ME).kept.editable).toBe(true);
  });

  it("is locked where P3 locks the section, with P3's reason", () => {
    expect(access({})).toEqual({ editable: false, reason: "offline" });
    expect(access({ [OTHER]: taking(false, false) })).toEqual({ editable: false, reason: "older" });
  });

  it("is always editable on the machine serving the page", () => {
    expect(access({}, ME, ME)).toEqual({ editable: true });
    expect(access({ [ME]: taking(false, false) }, ME, ME)).toEqual({ editable: true });
  });
});

describe("hostTokenAccess and the held flag", () => {
  const vims = integrationOf("vims")!;
  const held = (extra: Partial<MachineHeld> = {}): MachineHeld => ({ logins: [], skill: false, default: null, gateway: null, vims: null, ...extra });
  const access = (h: ReturnType<typeof held> | undefined, here: string | undefined = ME, id = OTHER) => hostTokenAccess(machine(id), { [id]: taking(true, true) }, here, vims, h);

  it("locks as older a peer whose link has the capability but whose held record reports no flag for the host", () => {
    expect(access(held())).toEqual({ editable: false, reason: "older" });
    expect(access(held({ vims: null }))).toEqual({ editable: false, reason: "older" });
    expect(access(undefined)).toEqual({ editable: false, reason: "older" });
  });

  it("is editable where the held record reports the flag, set or not", () => {
    expect(access(held({ vims: false }))).toEqual({ editable: true });
    expect(access(held({ vims: true }))).toEqual({ editable: true });
  });

  it("is editable on the serving machine whatever its record holds", () => {
    expect(access(held(), ME, ME)).toEqual({ editable: true });
  });

  it("keeps the capabilities' reasons first", () => {
    expect(hostTokenAccess(machine(OTHER), {}, ME, vims, held({ vims: true }))).toEqual({ editable: false, reason: "offline" });
    expect(hostTokenAccess(machine(OTHER), { [OTHER]: taking(true, false) }, ME, vims, held({ vims: true }))).toEqual({ editable: false, reason: "older" });
  });
});

describe("takesStartChoices", () => {
  it("is true for the machine serving the page, whatever its capabilities say", () => {
    expect(takesStartChoices(machine(ME), {}, ME)).toBe(true);
    expect(takesStartChoices(machine(ME), { [ME]: taking(true, true) }, ME)).toBe(true);
  });

  it("is true for another machine whose link takes start choices", () => {
    expect(takesStartChoices(machine(OTHER), { [OTHER]: { ...taking(true, true), start_choices: true } }, ME)).toBe(true);
  });

  it("is false for another machine whose link does not say it takes them, or that has no capabilities entry", () => {
    expect(takesStartChoices(machine(OTHER), { [OTHER]: taking(true, true) }, ME)).toBe(false);
    expect(takesStartChoices(machine(OTHER), { [OTHER]: { ...taking(true, true), start_choices: false } }, ME)).toBe(false);
    expect(takesStartChoices(machine(OTHER), {}, ME)).toBe(false);
    expect(takesStartChoices(machine(OTHER), {}, undefined)).toBe(false);
  });
});
