// @vitest-environment node
/// <reference types="node" />
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { dots, EFFORTS, tones, words } from "./accounts";

const daemonAccounts = join(import.meta.dirname, "..", "..", "crates", "foundryd", "src", "api", "accounts.rs");

function daemonEfforts(source: string): string[] | undefined {
  const list = /const EFFORTS: \[&str; \d+\] = \[([^\]]*)\];/.exec(source);
  return list?.[1].split(",").map((effort) => effort.trim().replace(/^"|"$/g, "")).filter((effort) => effort !== "");
}

describe("accounts efforts", () => {
  it("offers exactly the efforts the daemon's accounts route takes, in its order", () => {
    expect(daemonEfforts(readFileSync(daemonAccounts, "utf8"))).toEqual(EFFORTS);
  });

  it("reads the daemon's list however many efforts it has", () => {
    expect(daemonEfforts('const EFFORTS: [&str; 6] = ["min", "low", "medium", "high", "xhigh", "max"];')).toEqual(["min", "low", "medium", "high", "xhigh", "max"]);
    expect(daemonEfforts("const OTHER: [&str; 1] = [\"low\"];")).toBeUndefined();
  });
});

describe("account status maps", () => {
  it("name, dot and tone every status from the accounts module, for the Settings page and New session alike", () => {
    const statuses = ["ready", "at_limit", "signed_out", "failed", "unknown"];
    expect(Object.keys(words)).toEqual(statuses);
    expect(Object.keys(dots)).toEqual(statuses);
    expect(Object.keys(tones)).toEqual(statuses);
    expect(words.at_limit).toBe("At limit");
    expect(dots.ready).toBe("bg-(--set-ok)");
    expect(tones.signed_out).toBe("text-(--set-err)");
  });
});
