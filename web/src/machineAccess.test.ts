import { describe, expect, it } from "vitest";
import type { MachineHeld } from "./api";
import type { MachineView } from "./fleet";
import { hostTokenAccess, machineAccess } from "./machineAccess";
import { integrationOf } from "./integrations";
import { ME, OTHER } from "./test-fixtures";

const machine = (id: string): MachineView => ({ id, name: id, listed: true, status: "online", sample: null, workspaces: [] });

describe("machineAccess", () => {
  it("lets the shared settings be edited whatever the machine", () => {
    expect(machineAccess(machine(OTHER), {}, ME).shared).toEqual({ editable: true });
  });

  it("is editable for a machine online on protocol 7", () => {
    expect(machineAccess(machine(OTHER), { [OTHER]: 7 }, ME).kept).toEqual({ editable: true });
  });

  it("is offline for a machine with no protocol entry", () => {
    expect(machineAccess(machine(OTHER), {}, ME).kept).toEqual({ editable: false, reason: "offline" });
  });

  it("is older for a machine on protocol 6", () => {
    expect(machineAccess(machine(OTHER), { [OTHER]: 6 }, ME).kept).toEqual({ editable: false, reason: "older" });
  });

  it("is editable for the machine serving the page with no entry", () => {
    expect(machineAccess(machine(ME), {}, ME).kept).toEqual({ editable: true });
  });

  it("is editable for the machine serving the page on protocol 6", () => {
    expect(machineAccess(machine(ME), { [ME]: 6 }, ME).kept).toEqual({ editable: true });
  });
});

describe("hostTokenAccess", () => {
  const access = (protocols: Record<string, number>, here: string | undefined = ME, id = OTHER) => hostTokenAccess(machine(id), protocols, here, integrationOf("vims")!, { logins: [], skill: false, default: null, gateway: null, vims: false });

  it("is editable on a machine whose link speaks the host's protocol", () => {
    expect(access({ [OTHER]: 8 })).toEqual({ editable: true });
    expect(access({ [OTHER]: 9 })).toEqual({ editable: true });
  });

  it("is older on protocol 7, where the rest of the section is editable", () => {
    expect(access({ [OTHER]: 7 })).toEqual({ editable: false, reason: "older" });
    expect(machineAccess(machine(OTHER), { [OTHER]: 7 }, ME).kept.editable).toBe(true);
  });

  it("is locked where P3 locks the section, with P3's reason", () => {
    expect(access({})).toEqual({ editable: false, reason: "offline" });
    expect(access({ [OTHER]: 6 })).toEqual({ editable: false, reason: "older" });
  });

  it("is always editable on the machine serving the page", () => {
    expect(access({}, ME, ME)).toEqual({ editable: true });
    expect(access({ [ME]: 7 }, ME, ME)).toEqual({ editable: true });
  });
});

describe("hostTokenAccess and the held flag", () => {
  const vims = integrationOf("vims")!;
  const held = (extra: Partial<MachineHeld> = {}): MachineHeld => ({ logins: [], skill: false, default: null, gateway: null, vims: null, ...extra });
  const access = (h: ReturnType<typeof held> | undefined, here: string | undefined = ME, id = OTHER) => hostTokenAccess(machine(id), { [id]: 8 }, here, vims, h);

  it("locks as older a peer on protocol 8 whose held record reports no flag for the host", () => {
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

  it("keeps the protocol's reasons first", () => {
    expect(hostTokenAccess(machine(OTHER), {}, ME, vims, held({ vims: true }))).toEqual({ editable: false, reason: "offline" });
    expect(hostTokenAccess(machine(OTHER), { [OTHER]: 7 }, ME, vims, held({ vims: true }))).toEqual({ editable: false, reason: "older" });
  });
});
