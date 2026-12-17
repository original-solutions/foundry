import { describe, expect, it } from "vitest";
import { finds, marks, wordsOf } from "./findSkills";

const skill = (name: string, description: string) => ({ name, description });

describe("findSkills", () => {
  it("splits a query into its words, dropping the blanks", () => {
    expect(wordsOf("  release   NOTES ")).toEqual(["release", "NOTES"]);
    expect(wordsOf("   ")).toEqual([]);
  });

  it("keeps every skill for no words", () => {
    expect(finds(skill("a", "b"), [])).toBe(true);
  });

  it("keeps a skill when every word is in its name or its description, in any case", () => {
    const notes = skill("release-notes", "Write release notes from the merged pull requests\nsince the last TAG.");
    expect(finds(notes, ["RELEASE"])).toBe(true);
    expect(finds(notes, ["notes", "tag"])).toBe(true);
    expect(finds(notes, ["pull", "since"])).toBe(true);
    expect(finds(notes, ["notes", "wcag"])).toBe(false);
  });

  it("reads a word's characters as text, not as a pattern", () => {
    expect(finds(skill("a", "costs (est.) $5"), ["(est.)", "$5"])).toBe(true);
    expect(finds(skill("a", "costs nothing"), [".*"])).toBe(false);
  });

  it("marks each place a word is found, joining places that overlap or touch", () => {
    expect(marks("release notes", ["note", "release"])).toEqual([
      { text: "release", hit: true },
      { text: " ", hit: false },
      { text: "note", hit: true },
      { text: "s", hit: false },
    ]);
    expect(marks("abcd", ["abc", "bcd"])).toEqual([{ text: "abcd", hit: true }]);
    expect(marks("Notes and NOTES", ["notes"])).toEqual([
      { text: "Notes", hit: true },
      { text: " and ", hit: false },
      { text: "NOTES", hit: true },
    ]);
  });

  it("gives the text as one unmarked part for no words or no place found", () => {
    expect(marks("release notes", [])).toEqual([{ text: "release notes", hit: false }]);
    expect(marks("release notes", ["wcag"])).toEqual([{ text: "release notes", hit: false }]);
    expect(marks("", ["a"])).toEqual([]);
  });
});
