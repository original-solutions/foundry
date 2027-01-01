import { describe, expect, it } from "vitest";
import type { MachineHeld } from "./api";
import { coverage } from "./coverage";
import type { MachineView } from "./fleet";

const machine = (id: string, status: MachineView["status"] = "online"): MachineView => ({ id, name: id, listed: true, status, sample: null, workspaces: [] });
const held = (logins: string[], over: Partial<MachineHeld> = {}): MachineHeld => ({ logins, skill: true, default: "bot", gateway: { key: true, management: false }, vims: null, ...over });

describe("coverage", () => {
  it("lists a login held on every machine, in the order of the machines", () => {
    const machines = [machine("a"), machine("b")];
    expect(coverage("os-factory", { b: held(["os-factory"]), a: held(["os-factory"]) }, machines)).toEqual({ holding: ["a", "b"], missing: [], unknown: [], none: false });
  });

  it("splits the machines that hold it from those that do not", () => {
    const machines = [machine("a"), machine("b"), machine("c")];
    const found = coverage("os-factory", { a: held(["os-factory"]), b: held(["other"]), c: held(["os-factory", "x"]) }, machines);
    expect(found).toEqual({ holding: ["a", "c"], missing: ["b"], unknown: [], none: false });
  });

  it("says none when no online machine holds it, even when an offline one does", () => {
    const machines = [machine("a", "offline"), machine("b")];
    expect(coverage("os-factory", { a: held(["os-factory"]), b: held([]) }, machines)).toEqual({ holding: ["a"], missing: ["b"], unknown: [], none: true });
    expect(coverage("os-factory", {}, [])).toEqual({ holding: [], missing: [], unknown: [], none: true });
  });

  it("calls a machine with no held record unknown", () => {
    const machines = [machine("a"), machine("b")];
    expect(coverage("os-factory", { a: held(["os-factory"]) }, machines)).toEqual({ holding: ["a"], missing: [], unknown: ["b"], none: false });
  });

  it("calls a record with neither a default login nor a gateway, written by an older build, unknown rather than missing", () => {
    const machines = [machine("a"), machine("b"), machine("c")];
    const old = (logins: string[]): MachineHeld => ({ logins, skill: false, default: null, gateway: null, vims: null });
    const found = coverage("os-factory", { a: old([]), b: old(["os-factory"]), c: held([], { default: null, gateway: null }) }, machines);
    expect(found).toEqual({ holding: ["b"], missing: [], unknown: ["a", "c"], none: false });
  });

  it("gives nothing for a blank login", () => {
    const machines = [machine("a")];
    expect(coverage("", { a: held(["os-factory"]) }, machines)).toBeNull();
    expect(coverage("  ", { a: held(["os-factory"]) }, machines)).toBeNull();
  });

  it("matches a login whatever its letter case, as the daemon does", () => {
    const found = coverage("OS-Factory", { a: held(["os-factory"]) }, [machine("a")]);
    expect(found).toEqual({ holding: ["a"], missing: [], unknown: [], none: false });
  });

  it("matches a held login written in capitals", () => {
    const found = coverage("fm_bot", { a: held(["other", "FM_BOT"]) }, [machine("a")]);
    expect(found).toEqual({ holding: ["a"], missing: [], unknown: [], none: false });
  });

  it("calls a login that differs by more than letter case missing", () => {
    const found = coverage("OS-Factory", { a: held(["os_factory", "os-factory2", "os-factor"]) }, [machine("a")]);
    expect(found).toEqual({ holding: [], missing: ["a"], unknown: [], none: true });
  });
});
