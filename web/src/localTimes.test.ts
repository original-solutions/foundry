import { describe, expect, it } from "vitest";
import { localTimes } from "./localTimes";

const SPENT = "GitHub's REST limit for softfac-bot is spent until 2026-12-17T03:00:00.000Z";

describe("localTimes", () => {
  it("shows a full UTC instant in the given zone", () => {
    expect(localTimes(SPENT, "Australia/Brisbane")).toBe("GitHub's REST limit for softfac-bot is spent until Thu 17 Dec, 13:00");
  });

  it("shows the same instant in UTC when the zone is UTC", () => {
    expect(localTimes(SPENT, "UTC")).toBe("GitHub's REST limit for softfac-bot is spent until Thu 17 Dec, 03:00");
  });

  it("reads an instant with no fraction of a second the same way", () => {
    expect(localTimes("spent until 2026-12-17T03:00:00Z", "Australia/Brisbane")).toBe("spent until Thu 17 Dec, 13:00");
  });

  it("formats every instant in one text", () => {
    expect(localTimes("from 2026-12-17T03:00:00.000Z to 2026-12-17T04:30:00Z.", "UTC")).toBe("from Thu 17 Dec, 03:00 to Thu 17 Dec, 04:30.");
  });

  it("leaves a text with no instant as it is", () => {
    expect(localTimes("Vims sign-in failed", "UTC")).toBe("Vims sign-in failed");
  });

  it("leaves a date that is not a full UTC instant as it is", () => {
    expect(localTimes("spent until 2026-12-17", "UTC")).toBe("spent until 2026-12-17");
    expect(localTimes("spent until 2026-12-17T03:00:00+10:00", "UTC")).toBe("spent until 2026-12-17T03:00:00+10:00");
  });
});
