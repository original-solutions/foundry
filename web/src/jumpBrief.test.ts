import { describe, expect, it } from "vitest";
import { fleet } from "./fleet";
import { destinations, search, type Command } from "./jump";
import { brief, section, tally } from "./jumpBrief";
import { fold } from "./jumpFamily";
import { ME, sample, session, settings, terminal, workspace } from "./test-fixtures";

const idle = (n: number) => [workspace(ME, `w${n}`, `idle ${n}`), terminal(ME, `t${n}`, `w${n}`), session(ME, `s${n}`, `w${n}`, `t${n}`, "idle")];

const records = [
  sample(ME, 1),
  ...[1, 2, 3, 4, 5, 6].flatMap(idle),
  terminal(ME, "t1b", "w1", "running", { version: 2 }),
  ...[7, 8, 9, 10].flatMap((n) => [workspace(ME, `w${n}`, `asking ${n}`), terminal(ME, `t${n}`, `w${n}`), session(ME, `s${n}`, `w${n}`, `t${n}`, "waiting_for_you")]),
];

const commands: Command[] = ["one", "two", "three", "four", "five"].map((key) => ({ key, title: `Do ${key}`, group: "Do", about: key, run: () => {} }));

const all = () => search(destinations(fleet(records, settings()), commands), "");

describe("the palette's short list before anything is typed", () => {
  it("keeps everything that needs you, and three pieces of work of each other part, with a row that shows the rest, the New shell rows folded into one", () => {
    const rows = brief(fold(all()), new Set());
    expect(rows.map((d) => [section(d), d.title])).toEqual([
      ["Needs you", "asking 7 / opus"],
      ["Needs you", "asking 8 / opus"],
      ["Needs you", "asking 9 / opus"],
      ["Needs you", "asking 10 / opus"],
      ["Idle", "idle 1 / opus"],
      ["Idle", "idle 1 / shell"],
      ["Idle", "idle 2 / opus"],
      ["Idle", "idle 3 / opus"],
      ["Idle", "Show 3 more"],
      ["Do", "Do one"],
      ["Do", "Do two"],
      ["Do", "Do three"],
      ["Do", "Show 2 more"],
      ["New shell", "New shell in …"],
    ]);
    expect(rows.find((d) => d.kind === "more" && d.section === "Idle")).toMatchObject({ key: "more:Idle", hidden: 3, names: ["idle 4", "idle 5", "idle 6"] });
    expect(rows.find((d) => d.kind === "more" && d.section === "Do")).toMatchObject({ names: ["Do four", "Do five"] });
    expect(rows.find((d) => d.kind === "family")).toMatchObject({ names: ["idle 1", "idle 2", "idle 3", "idle 4", "idle 5", "idle 6", "asking 7", "asking 8", "asking 9", "asking 10"] });
  });

  it("shows a part whole when it opened, or when only one piece of work would be left out", () => {
    const opened = brief(all(), new Set(["Idle", "New shell"]));
    expect(opened.filter((d) => section(d) === "Idle").map((d) => d.title)).toEqual(["idle 1 / opus", "idle 1 / shell", "idle 2 / opus", "idle 3 / opus", "idle 4 / opus", "idle 5 / opus", "idle 6 / opus"]);
    expect(opened.filter((d) => section(d) === "New shell")).toHaveLength(10);
    expect(opened.some((d) => d.kind === "more" && d.section === "Do")).toBe(true);

    const four = search(destinations(fleet(records, settings()), commands.slice(0, 4)), "");
    expect(brief(four, new Set()).filter((d) => section(d) === "Do").map((d) => d.title)).toEqual(["Do one", "Do two", "Do three", "Do four"]);
  });

  it("counts each part's pieces of work in the whole list, a workspace's terminals once", () => {
    const counts = tally(all());
    expect(counts.get("Needs you")).toBe(4);
    expect(counts.get("Idle")).toBe(6);
    expect(counts.get("Do")).toBe(5);
    expect(counts.get("New shell")).toBe(10);
  });
});
