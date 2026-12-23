import { beforeEach, describe, expect, it } from "vitest";
import { forgetColumn, inView, lookAtColumn, nearest, opening, PHONE_ORDER, settleColumn } from "./columnInView";

beforeEach(forgetColumn);

describe("the column a phone opens on", () => {
  it("is Ready for merge, then Need you, then Building, then the first one shown", () => {
    expect(opening(PHONE_ORDER)).toBe("merge");
    expect(opening(["need", "next", "building", "gate"])).toBe("need");
    expect(opening(["next", "building", "gate"])).toBe("building");
    expect(opening(["next", "gate"])).toBe("next");
    expect(opening(["gate"])).toBe("gate");
    expect(opening([])).toBeUndefined();
  });
});

describe("the nearest column still shown", () => {
  it("is the column itself while it is shown", () => {
    expect(nearest("gate", PHONE_ORDER)).toBe("gate");
  });

  it("is the closest one in the phone's order, and the earlier of two as close", () => {
    expect(nearest("gate", ["need", "next", "building"])).toBe("building");
    expect(nearest("need", ["next", "building"])).toBe("next");
    expect(nearest("merge", ["need", "next"])).toBe("need");
    expect(nearest("next", ["need", "building"])).toBe("building");
    expect(nearest("merge", [])).toBeUndefined();
  });
});

describe("the column in view", () => {
  it("follows the opening rule until it is settled, then stays as columns come and go", () => {
    expect(inView(["building"])).toBe("building");
    expect(inView(["need", "building"])).toBe("need");
    settleColumn("need");
    expect(inView(PHONE_ORDER)).toBe("need");
  });

  it("does not let a late settle undo where the person went", () => {
    lookAtColumn("gate");
    settleColumn("merge");
    expect(inView(PHONE_ORDER)).toBe("gate");
  });

  it("shows the nearest column while the one looked at is gone, and that one again when it is back", () => {
    lookAtColumn("merge");
    expect(inView(["need", "next"])).toBe("need");
    expect(inView(PHONE_ORDER)).toBe("merge");
  });
});
