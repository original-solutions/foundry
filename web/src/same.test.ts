import { describe, expect, it } from "vitest";
import { equal, sameBy, sameMachineHead, sameRow } from "./same";
import type { MachineView, Row, SettledSession } from "./fleet";

const row: Required<Row> = {
  terminal: "t1",
  session: "s1",
  name: "opus",
  title: "Fix login",
  now: { kind: "tool", text: "Reading login.ts", tool: "Read" },
  said: "Done",
  label: "Working",
  since: 1,
  fullLabel: "Working",
  glyph: "working",
};

describe("same", () => {
  it("compares plain data by value, arrays and nested objects included", () => {
    expect(equal({ a: [1, { b: "x" }] }, { a: [1, { b: "x" }] })).toBe(true);
    expect(equal({ a: [1, { b: "x" }] }, { a: [1, { b: "y" }] })).toBe(false);
    expect(equal({ a: 1 }, { a: 1, b: undefined })).toBe(false);
    expect(equal([1], { 0: 1 })).toBe(false);
  });

  it("tells two rows apart by every field a row has", () => {
    expect(sameRow(row, { ...row, now: { ...row.now } })).toBe(true);
    for (const key of Object.keys(row) as (keyof Row)[]) {
      expect(sameRow(row, { ...row, [key]: undefined }), key).toBe(false);
    }
  });

  it("skips a field its table marks false and asks a field's own comparison when it has one", () => {
    const same = sameBy<{ shown: string; skipped: string[]; id: { value: number } }>({ shown: true, skipped: false, id: (a, b) => a.value === b.value });
    expect(same({ shown: "a", skipped: ["x"], id: { value: 1 } }, { shown: "a", skipped: ["y"], id: { value: 1 } })).toBe(true);
    expect(same({ shown: "a", skipped: [], id: { value: 1 } }, { shown: "b", skipped: [], id: { value: 1 } })).toBe(false);
    expect(same({ shown: "a", skipped: [], id: { value: 1 } }, { shown: "a", skipped: [], id: { value: 2 } })).toBe(false);
  });
});

describe("sameMachineHead and settled sessions", () => {
  it("tells two machines apart by their settled sessions", () => {
    const head = { id: "m1", name: "studio", listed: true, workspaces: [], settled: [] } as unknown as MachineView;
    const ended: SettledSession = { id: "s1", terminal: "t1", model: "opus", name: "fix login", workspace: "fix login", state: "finished", since: 1 };
    expect(sameMachineHead(head, { ...head, settled: [] })).toBe(true);
    expect(sameMachineHead(head, { ...head, settled: [ended] })).toBe(false);
  });
});
