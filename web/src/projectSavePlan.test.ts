import { describe, expect, it } from "vitest";
import { followsSent, planSave, type Values } from "./projectSavePlan";

const values = (over: Values): Values => ({
  "fleet:login": "bot",
  "fleet:on": true,
  "fleet:priority": "high",
  "p:logins": "bot",
  "p:on": true,
  "p:priority": "high",
  "p:follows_login": true,
  "p:follows_on": true,
  "p:follows_priority": true,
  ...over,
});

const order = (over: Values, changed: string[]) => {
  const { beforeDefaults, afterDefaults, defaultsRefused } = planSave(values(over), changed);
  return { before: beforeDefaults, after: afterDefaults, refused: defaultsRefused };
};

describe("planSave", () => {
  it("sends an override of another value than the new default before the defaults, and only then", () => {
    expect(order({ "p:follows_priority": false, "p:priority": "low" }, ["fleet:priority", "p:follows_priority", "p:priority"])).toEqual({ before: ["p"], after: [], refused: [] });
  });

  it("sends an override that equals the new default after the defaults", () => {
    expect(order({ "p:follows_priority": false }, ["fleet:priority", "p:follows_priority"])).toEqual({ before: [], after: ["p"], refused: ["p"] });
  });

  it("reads a login that differs from the new default only in case as the new default", () => {
    expect(order({ "fleet:login": "docs-bot", "p:follows_login": false, "p:logins": "Docs-bot" }, ["fleet:login", "p:follows_login", "p:logins"])).toEqual({ before: [], after: ["p"], refused: ["p"] });
  });

  it("sends a project with an override of each kind both before and after", () => {
    const over = { "p:follows_priority": false, "p:priority": "low", "p:follows_login": false };
    const changed = ["fleet:priority", "fleet:login", "p:follows_priority", "p:priority", "p:follows_login"];
    expect(order(over, changed)).toEqual({ before: ["p"], after: ["p"], refused: [] });
    expect(planSave(values(over), changed).of.p).toMatchObject({ overridesTheNew: ["priority"], overridesWithTheNew: ["login"], taking: [] });
  });

  it("holds a project that only goes back on a changed default until the defaults are saved", () => {
    const changed = ["fleet:priority", "p:follows_priority", "p:priority"];
    expect(order({}, changed)).toEqual({ before: [], after: ["p"], refused: [] });
    expect(planSave(values({}), changed).of.p.taking).toEqual(["priority"]);
    expect(order({}, [...changed, "p:director"])).toEqual({ before: [], after: ["p"], refused: ["p"] });
  });

  it("sends a project that overrides one default and goes back on another before the defaults, and again after them", () => {
    const over = { "p:follows_priority": false, "p:priority": "low" };
    expect(order(over, ["fleet:priority", "fleet:login", "p:follows_priority", "p:priority", "p:follows_login", "p:logins"])).toEqual({ before: ["p"], after: ["p"], refused: [] });
  });

  it("does not wait for a default that did not change", () => {
    expect(order({ "p:follows_priority": false, "p:priority": "low" }, ["fleet:login", "p:follows_priority", "p:priority"])).toEqual({ before: [], after: ["p"], refused: ["p"] });
    expect(planSave(values({}), ["p:follows_login"]).of.p.taking).toEqual([]);
  });

  it("plans nothing for a save of the defaults alone", () => {
    expect(planSave(values({}), ["fleet:login", "fleet:model"])).toEqual({ of: {}, beforeDefaults: [], afterDefaults: [], defaultsRefused: [] });
  });
});

describe("followsSent", () => {
  it("names each flag that changed or was on, and none that waits", () => {
    const now = values({ "p:follows_login": true, "p:follows_on": false, "p:follows_priority": false });
    const next = { ...now, "p:follows_priority": true };
    expect(followsSent("p", now, next, ["p:follows_priority"], [])).toEqual({ login: true, priority: true });
    expect(followsSent("p", now, next, ["p:follows_priority"], ["priority"])).toEqual({ login: true });
  });
});
