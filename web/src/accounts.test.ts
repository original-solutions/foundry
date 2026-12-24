// @vitest-environment node
/// <reference types="node" />
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { dots, EFFORTS, KNOWN_MODELS, startEffort, tones, words } from "./accounts";

const generatedLimits = join(import.meta.dirname, "generated", "limits.ts");

function generatedList(source: string, name: string): string[] | undefined {
  const list = new RegExp(`^export const ${name} = (\\[[^\\n]*\\]);$`, "m").exec(source);
  return list ? (JSON.parse(list[1]) as string[]) : undefined;
}

describe("accounts efforts and models", () => {
  it("offers exactly the efforts the daemon takes, from the generated list, in its order", () => {
    expect(generatedList(readFileSync(generatedLimits, "utf8"), "EFFORTS")).toEqual(EFFORTS);
    expect(EFFORTS).toEqual(["low", "medium", "high", "xhigh", "max"]);
  });

  it("offers exactly the known models, from the generated list, fable among them", () => {
    expect(generatedList(readFileSync(generatedLimits, "utf8"), "KNOWN_MODELS")).toEqual(KNOWN_MODELS);
    expect(KNOWN_MODELS).toEqual(["opus", "sonnet", "haiku", "fable", "claude-opus-5-6", "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5", "claude-haiku-4-5-20251001", "claude-fable-5-2", "claude-fable-5-1"]);
  });

  it("reads the generated list however many entries it has", () => {
    expect(generatedList('export const EFFORTS = ["min","low","medium","high","xhigh","max"];', "EFFORTS")).toEqual(["min", "low", "medium", "high", "xhigh", "max"]);
    expect(generatedList('export const OTHER = ["low"];', "EFFORTS")).toBeUndefined();
  });
});

describe("the effort a new session starts with", () => {
  it("is the stored effort when it is one of the list, and high when it is not", () => {
    for (const effort of EFFORTS) expect(startEffort(effort)).toBe(effort);
    expect(startEffort("hihg")).toBe("high");
    expect(startEffort("")).toBe("high");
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
