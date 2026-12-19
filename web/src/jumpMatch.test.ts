import { describe, expect, it } from "vitest";
import { fleet, withFactory } from "./fleet";
import { destinations, search, type Destination } from "./jump";
import { because, clip, marks, typed } from "./jumpMatch";
import { factoryStatus, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";

const machines = () =>
  fleet(
    [
      sample(ME, 1),
      sample(OTHER, 1),
      workspace(ME, "w1", "fix login", { project: "billing" }),
      terminal(ME, "t1", "w1", "running"),
      session(ME, "s1", "w1", "t1", "waiting_for_you", { model: "sonnet" }),
      workspace(OTHER, "w2", "tidy readme"),
      terminal(OTHER, "t2", "w2", "running"),
    ],
    settings({ machines: [{ id: ME, name: "studio", address: "a", key: "" }, { id: OTHER, name: "mini", address: "b", key: "" }] }),
  );

const find = (all: Destination[], key: string) => all.find((d) => d.key === key)!;

describe("what was typed", () => {
  it("splits the query into lower-case words at spaces and slashes, as search does", () => {
    expect(typed("  Fix/LOGIN  opus ")).toEqual(["fix", "login", "opus"]);
    expect(typed("")).toEqual([]);
  });
});

describe("marks", () => {
  it("marks every place a typed word sits in the text, whatever its case", () => {
    expect(marks("Fix login / fix", ["fix"])).toEqual([
      { text: "Fix", hit: true },
      { text: " login / ", hit: false },
      { text: "fix", hit: true },
    ]);
  });

  it("joins words that overlap or touch into one mark", () => {
    expect(marks("billing-api", ["bill", "lling", "-api"])).toEqual([{ text: "billing-api", hit: true }]);
  });

  it("leaves the text whole when nothing typed is in it", () => {
    expect(marks("fix login", [])).toEqual([{ text: "fix login", hit: false }]);
    expect(marks("fix login", ["zzz"])).toEqual([{ text: "fix login", hit: false }]);
  });
});

describe("clip", () => {
  it("starts a long value near the first word it holds, so the word shows in a short tag", () => {
    const reason = "Stuck · The gate failed 3 times: tests/webhooks_test.rs::retries_after_503 timed out";
    expect(clip(reason, ["webhooks"])).toBe("…tests/webhooks_test.rs::retries_after_503 timed out");
    expect(clip(reason, ["gate"])).toBe(reason);
    expect(clip("billing-api", ["zzz"])).toBe("billing-api");
  });
});

describe("because", () => {
  it("names the project, branch or machine a row was found by when the row does not show the word", () => {
    const all = destinations(machines());
    expect(because(find(all, "t1"), typed("billing"))).toEqual([{ name: "project", value: "billing" }]);
    expect(because(find(all, "t1"), typed("mini"))).toEqual([]);
    expect(because(find(all, "t2"), typed("mini"))).toEqual([{ name: "machine", value: "mini" }]);
    expect(because(find(all, "new-shell:w1"), typed("billing studio"))).toEqual([
      { name: "project", value: "billing" },
      { name: "machine", value: "studio" },
    ]);
  });

  it("names nothing for a word the row shows", () => {
    const all = destinations(machines());
    expect(because(find(all, "t1"), typed("login sonnet needs"))).toEqual([]);
    expect(because(find(all, "new-shell:w1"), typed("fix"))).toEqual([]);
  });

  it("names a factory row's pull request and its whole stage when it was found by them", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/1027-2"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "finished")];
    const reason = "gate red: make check fails on main, see the gate log";
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", {}, { o__r__1027__2: { kind: "stuck", workspaces: ["w1"], reason } }));
    const row = find(destinations(run), "t1");
    expect(because(row, typed("gate log"))).toEqual([{ name: "state", value: `Stuck · ${reason}` }]);
  });
});

describe("what a factory row is found by", () => {
  it("finds a factory row by its own state and its stage, not by the note on who archives its workspace", () => {
    const records = [sample(ME, 1), workspace(ME, "w1", "fac/214-1"), terminal(ME, "t1", "w1"), session(ME, "s1", "w1", "t1", "idle"), terminal(ME, "t2", "w1")];
    const run = withFactory(fleet(records, settings()), factoryStatus("p1", { o__r__214__1: ["w1"] }));
    const all = destinations(run);
    expect(search(all, "archives").map((d) => d.key)).toEqual([]);
    expect(search(all, "session").map((d) => d.key)).toEqual([]);
    expect(search(all, "ready building").map((d) => d.key)).toEqual(["t1"]);
  });
});
