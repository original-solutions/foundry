import { describe, expect, it } from "vitest";
import { allSeats, diversityOf, draftsOf, isBuiltIn, nextSeat, seatChanges, seatsSent, type SeatDraft } from "./gateSeats";
import type { AddedLens, CouncilSeat } from "./generated/wire";
import type { SeatRow } from "./settingSpots";

const lenses: AddedLens[] = [{ id: "l-1", name: "Accessibility", question: "Can it be used with a keyboard?" }];
const row = (lens: string, seat: CouncilSeat = {}): SeatRow => ({ id: lens, lens, label: lens, seat }) as unknown as SeatRow;
const rows = [row("correctness", { model: "opus" }), row("intent", { codex: { model: "gpt-5.4", effort: "high" } })];
const on = (provider: SeatDraft["texts"]["provider"], lens: string): SeatDraft => ({ lens: lens as SeatDraft["lens"], texts: { provider, model: "", effort: "" } });

describe("the council's review seats", () => {
  it("sends an unchanged seat as it is stored", () => {
    expect(seatsSent(draftsOf(rows), rows)).toEqual([
      { model: "opus", lens: "correctness" },
      { codex: { model: "gpt-5.4", effort: "high" }, lens: "intent" },
    ]);
  });

  it("sends a seat that only changed its lens with everything else it stores", () => {
    const agent = { provider: "later", model: "m-1" } as unknown as CouncilSeat["agent"];
    const held = [row("correctness", { agent })];
    const moved = [{ ...draftsOf(held)[0]!, lens: "intent" as const }];
    expect(seatsSent(moved, held)).toEqual([{ agent, lens: "intent" }]);
  });

  it("sends a seat moved back to Claude without the agent it left", () => {
    const [first, second] = draftsOf(rows);
    const back = { ...second!, texts: { provider: "claude" as const, model: "", effort: "" } };
    expect(seatsSent([first!, back], rows)[1]).toEqual({ lens: "intent" });
  });

  it("says each change once: the seats removed, then the ones changed and added", () => {
    const three = [...rows, row("shipping_risk")];
    const [, second, third] = draftsOf(three);
    const added: SeatDraft = { lens: "l-1", texts: { provider: "codex", model: "gpt-5.4", effort: "high" } };
    const plain = on("claude", "correctness");
    expect(seatChanges([{ ...second!, lens: "correctness" }, third!, added, plain], three, lenses)).toEqual([
      "Removed seat 01 (Correctness).",
      "Changed seat 01 (Correctness).",
      "Added an Accessibility seat using Codex and gpt-5.4.",
      "Added a Correctness seat using Claude and the factory’s model.",
    ]);
  });

  it("finds nothing to save in a list nobody changed", () => {
    expect(seatChanges(draftsOf(rows), rows, lenses)).toEqual([]);
  });

  it("tells seats on one provider from seats on several, and says nothing of one seat alone", () => {
    expect(diversityOf([on("claude", "correctness")], lenses)).toBeUndefined();
    expect(diversityOf([on("claude", "correctness"), on("claude", "intent")], lenses)).toMatchObject({ one: true, title: "All seats use Claude" });
    expect(diversityOf([on("claude", "correctness"), on("codex", "intent")], lenses)).toEqual({ one: false, title: "2 providers across 2 seats", text: "Each provider checks a different question." });
    expect(diversityOf([on("claude", "correctness"), on("claude", "intent"), on("codex", "l-1"), on("claude", "l-1")], lenses)?.text).toBe("Codex and Claude review accessibility independently.");
  });

  it.each([
    [1, "The seat", "A second seat"],
    [2, "Both seats", "A third seat"],
    [4, "All four seats", "A fifth seat"],
    [7, "All seven seats", "An eighth seat"],
    [12, "All 12 seats", "Another seat"],
  ])("counts %i seats in words", (count, all, next) => {
    expect(allSeats(count)).toBe(all);
    expect(nextSeat(count)).toBe(next);
  });

  it("knows the three lenses Council comes with", () => {
    expect(["correctness", "shipping_risk", "intent", "l-1"].map((l) => isBuiltIn(l as SeatDraft["lens"]))).toEqual([true, true, true, false]);
  });
});
