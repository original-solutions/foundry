import { describe, expect, it } from "vitest";
import type { MachineView } from "./fleet";
import { machineAccess } from "./machineAccess";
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
