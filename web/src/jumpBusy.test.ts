import { describe, expect, it } from "vitest";
import { busyOf, underWay } from "./jumpBusy";
import type { Destination } from "./jump";

const settled = { kind: "settled", key: "settled:s5", ended: { id: "s5" } } as Destination;
const shell = { kind: "shell", key: "new-shell:w1", workspace: "w1" } as Destination;
const other = { kind: "settled", key: "settled:s6", ended: { id: "s6" } } as Destination;

describe("busyOf", () => {
  it("reads Resuming… on an ended session being resumed and Starting… on the New shell row being started", () => {
    const resuming = new Map([["s5", "auth spike"]]);
    expect(busyOf(settled, resuming, "w1")).toBe("Resuming…");
    expect(busyOf(shell, resuming, "w1")).toBe("Starting…");
    expect(busyOf(other, resuming, "w1")).toBeUndefined();
    expect(busyOf(shell, resuming, "w2")).toBeUndefined();
  });
});

describe("underWay", () => {
  it("names each resume and the shell under way, and nothing when none is", () => {
    expect(underWay(new Map([["s5", "auth spike"]]), "fix login")).toBe("Resuming auth spike… Starting a shell in fix login…");
    expect(underWay(new Map([["s5", "auth spike"], ["s6", "review pass"]]))).toBe("Resuming auth spike… Resuming review pass…");
    expect(underWay(new Map())).toBeUndefined();
  });
});
