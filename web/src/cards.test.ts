import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { cardKey, claimCard, comesBack, heldCard, itemCard, waitCard } from "./cards";

const daemon = (file: string) => readFileSync(join(import.meta.dirname, "../../crates/foundryd/src", file), "utf8");

describe("a card's key", () => {
  it("is its kind and subject, and the time it was raised when it has one", () => {
    expect(cardKey("factory_idle", "p1")).toBe("factory_idle:p1");
    expect(cardKey("run_stuck", "o__r__12__1", 5)).toBe("run_stuck:o__r__12__1@5");
    expect(cardKey("run_stuck", "o__r__12__1", 0)).toBe("run_stuck:o__r__12__1@0");
    expect(cardKey("session_stuck", "s1", null)).toBe("session_stuck:s1");
  });

  it("names a session's wait, a held run and a foreign claim", () => {
    expect(waitCard({ id: "s1", state: "waiting_for_you", since: 7 })).toBe("session_waiting:s1@7");
    expect(waitCard({ id: "s1", state: "failed" })).toBe("session_failed:s1");
    expect(heldCard({ run: "r1", kind: "needs_info", held_since: 9 })).toBe("run_needs_info:r1@9");
    expect(claimCard("p1", 33)).toBe("foreign_claim:p1__33");
  });

  it("is the one the daemon sent, or the item's id when it sent none", () => {
    expect(itemCard({ id: "run_stuck:r1", card: "run_stuck:r1@5" })).toBe("run_stuck:r1@5");
    expect(itemCard({ id: "factory_idle:p1" })).toBe("factory_idle:p1");
  });

  it("covers one occurrence only when it names a time", () => {
    expect(comesBack("run_stuck:r1@5")).toBe(true);
    expect(comesBack("factory_idle:p1")).toBe(false);
    expect(comesBack("setting_overwritten:x@1.a")).toBe(false);
  });
});

describe("the daemon's own keys", () => {
  it("have the shape the web builds", () => {
    const raise = daemon("raise.rs").replaceAll(/\s+/g, " ");
    expect(raise).toContain('pub fn item_id(kind: Kind, about: impl fmt::Display) -> String { format!("{kind}:{about}") }');
    expect(raise).toContain('pub fn occurrence(id: &str, at: EpochMs) -> String { format!("{id}@{}", at.0) }');
    expect(raise).toContain("id: item_id(kind, about),");
    expect(daemon("attention.rs")).toContain("item.card = item.raised_at.map(|at| occurrence(&item.id, at));");
  });

  it("name a foreign claim by its project and issue", () => {
    const source = daemon("attention.rs").replaceAll(/\s+/g, " ");
    expect(source).toContain('Kind::ForeignClaim, format!("{}__{}", project.id, claim.issue)');
  });

  it("take a session's time from its state and a run's from when it was held", () => {
    const source = daemon("attention.rs");
    expect(source).toContain("item.raised_at = session.since.map(EpochMs);");
    expect(source).toContain("item.raised_at = held.held_since.map(EpochMs);");
  });
});
