import { describe, expect, it } from "vitest";
import { safeBranch, sameBranch } from "./branch";
import shared from "./branch_cases.json?raw";

describe("safeBranch", () => {
  const { cases } = JSON.parse(shared) as { cases: { name: string; branch: string }[] };

  it("has the daemon's cases to run", () => {
    expect(cases.length).toBeGreaterThan(0);
  });

  it.each(cases.map((c) => [c.name, c.branch]))("makes %j into %j", (name, branch) => {
    expect(safeBranch(name)).toBe(branch);
  });
});

describe("sameBranch", () => {
  it("compares as a disk that ignores case does", () => {
    expect(sameBranch("Fix-Login", "fix-login")).toBe(true);
    expect(sameBranch("fix-login", "fix-logout")).toBe(false);
  });
});
