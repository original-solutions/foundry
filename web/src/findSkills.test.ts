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

  it("keeps the whole of a word's mark when another word sits inside it", () => {
    expect(marks("release notes", ["release", "le"])).toEqual([
      { text: "release", hit: true },
      { text: " notes", hit: false },
    ]);
  });

  it("gives the text as one unmarked part for no words or no place found", () => {
    expect(marks("release notes", [])).toEqual([{ text: "release notes", hit: false }]);
    expect(marks("release notes", ["wcag"])).toEqual([{ text: "release notes", hit: false }]);
    expect(marks("", ["a"])).toEqual([]);
  });

  it("marks every letter of matches of one word that overlap", () => {
    expect(marks("aaaa", ["aaa"])).toEqual([{ text: "aaaa", hit: true }]);
    expect(marks("xABABAx", ["aba"])).toEqual([
      { text: "x", hit: false },
      { text: "ABABA", hit: true },
      { text: "x", hit: false },
    ]);
  });

  it("marks a word's characters as text, not as a pattern", () => {
    expect(marks("a.b axb (a.b)", ["a.b"])).toEqual([
      { text: "a.b", hit: true },
      { text: " axb (", hit: false },
      { text: "a.b", hit: true },
      { text: ")", hit: false },
    ]);
  });

  it("keeps a character written as two units whole, before a match or in one", () => {
    expect(marks("🚀 Ship 🚀🚀🚀", ["ship", "🚀🚀"])).toEqual([
      { text: "🚀 ", hit: false },
      { text: "Ship", hit: true },
      { text: " ", hit: false },
      { text: "🚀🚀🚀", hit: true },
    ]);
    expect(marks("a🚀b", ["\ud83d"])).toEqual([{ text: "a🚀b", hit: false }]);
  });

  it("passes over an empty word", () => {
    expect(marks("notes", [""])).toEqual([{ text: "notes", hit: false }]);
    expect(marks("notes", ["", "note"])).toEqual([
      { text: "note", hit: true },
      { text: "s", hit: false },
    ]);
    expect(marks("", [""])).toEqual([]);
  });
});
