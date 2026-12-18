import { describe, expect, it } from "vitest";
import { fleet } from "./fleet";
import { destinations, search, type Command } from "./jump";
import { familyOf, fold, kinOf, memberName } from "./jumpFamily";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

const records = [
  sample(ME, 1),
  ...[1, 2, 3].flatMap((n) => [workspace(ME, `w${n}`, `work ${n}`), terminal(ME, `t${n}`, `w${n}`), session(ME, `s${n}`, `w${n}`, `t${n}`, "idle")]),
];

const command = (key: string, title: string, family?: string, hint?: string): Command => ({ key, title, group: "Do", about: key, run: () => {}, ...(family && { family }), ...(hint && { hint }) });

const commands = [
  command("new-task", "New task"),
  command("filter-a", "Filter Flow: alpha", "Filter Flow:"),
  command("filter-b", "Filter Flow: beta", "Filter Flow:", "On"),
  command("clear", "Clear Flow filter"),
  command("page-a", "Settings: Factory", "Settings:"),
];

const all = () => search(destinations(fleet(records, settings()), commands), "");

describe("alike actions folded into one row", () => {
  it("puts one row for each family of two or more where its first member stood, naming every member, and leaves the rest as they were", () => {
    const rows = fold(all());
    expect(rows.map((d) => d.title)).toEqual(["work 1 / opus", "work 2 / opus", "work 3 / opus", "New task", "Filter Flow: …", "Clear Flow filter", "Settings: Factory", "New shell in …"]);
    expect(rows.find((d) => d.key === "family:Filter Flow:")).toMatchObject({ kind: "family", family: "Filter Flow:", names: ["alpha", "beta"], on: ["beta"] });
    expect(rows.find((d) => d.key === "family:New shell in")).toMatchObject({ kind: "family", names: ["work 1", "work 2", "work 3"], on: [] });
  });

  it("names a family's members by what follows its name, and finds them again from the whole list", () => {
    const rows = all();
    const shell = rows.find((d) => d.kind === "shell")!;
    expect(familyOf(shell)).toBe("New shell in");
    expect(memberName(shell, "New shell in")).toBe("work 1");
    expect(familyOf(rows.find((d) => d.title === "New task")!)).toBeUndefined();
    expect(kinOf(rows, "Filter Flow:").map((d) => d.title)).toEqual(["Filter Flow: alpha", "Filter Flow: beta"]);
  });

  it("leaves a list with no family of two as it was", () => {
    const one = search(destinations(fleet([sample(ME, 1), workspace(ME, "w1", "solo"), terminal(ME, "t1", "w1")], settings()), commands.slice(0, 2)), "");
    expect(fold(one)).toEqual(one);
  });
});
