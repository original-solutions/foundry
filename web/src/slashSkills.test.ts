import { describe, expect, it } from "vitest";
import type { SharedSettings, Skill } from "./api";
import { skillCommand, skillMatches } from "./slashSkills";

function skill(name: string, description = `${name} does its job`, id = name): Skill {
  return { id, name, description, digest: "a".repeat(64), size: 10, files: 1 };
}

const library = [skill("weekly-deps"), skill("release-notes"), skill("triage-bugs"), skill("deps-audit")];
const names = (task: string, skills = library) => skillMatches(task, skills).map((s) => s.name);

describe("skillMatches", () => {
  it("lists every skill by name for a lone slash", () => {
    expect(names("/")).toEqual(["deps-audit", "release-notes", "triage-bugs", "weekly-deps"]);
  });

  it("narrows as the name is typed, names that start with it first", () => {
    expect(names("/dep")).toEqual(["deps-audit", "weekly-deps"]);
    expect(names("/wee")).toEqual(["weekly-deps"]);
    expect(names("/notes")).toEqual(["release-notes"]);
  });

  it("ignores case", () => {
    expect(names("/WEE")).toEqual(["weekly-deps"]);
  });

  it("reads the plugin form the same as the bare one", () => {
    expect(names("/foundry:dep")).toEqual(["deps-audit", "weekly-deps"]);
    expect(names("/foundry:")).toEqual(names("/"));
  });

  it("offers nothing once the command is followed by anything", () => {
    expect(names("/weekly-deps ")).toEqual([]);
    expect(names("/weekly-deps\n")).toEqual([]);
    expect(names("/wee now")).toEqual([]);
  });

  it("offers nothing for a task that is not a slash command, a path or another plugin's command", () => {
    expect(names("")).toEqual([]);
    expect(names("fix /dep")).toEqual([]);
    expect(names(" /dep")).toEqual([]);
    expect(names("/Users/tom")).toEqual([]);
    expect(names("/other:dep")).toEqual([]);
    expect(names("/zzz")).toEqual([]);
  });

  it("lists a name held by two skills once, as the one with the newer stamp", () => {
    const twins = [skill("weekly-deps", "old", "a"), skill("weekly-deps", "new", "b"), skill("weekly-deps", "tied", "c")];
    const described = (stamps: SharedSettings["stamps"]) => skillMatches("/wee", twins, stamps).map((s) => s.description);
    expect(described({})).toEqual(["old"]);
    expect(described({ "skill:a": { seq: 3, by: "m1" }, "skill:b": { seq: 5, by: "m2" } })).toEqual(["new"]);
    expect(described({ "skill:a": { seq: 5, by: "m1" }, "skill:b": { seq: 3, by: "m2" } })).toEqual(["old"]);
    expect(described({ "skill:a": { seq: 5, by: "m2" }, "skill:c": { seq: 5, by: "m1" } })).toEqual(["tied"]);
  });
});

describe("skillCommand", () => {
  it("names the skill by Foundry's plugin, then a space for its arguments", () => {
    expect(skillCommand("weekly-deps")).toBe("/foundry:weekly-deps ");
  });
});
