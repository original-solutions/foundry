import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { saveAway } from "./awayApi";
import type { AwaySettings } from "./generated/wire";
import { fakeDaemon, json } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("away", () => {
  const sent: AwaySettings = { digest_at: "08:15", zone: "Europe/London", notify: ["run_stuck"] };

  it("posts the whole value and gives back the settings as the daemon saved them", async () => {
    const saved: AwaySettings = { ...sent, notify: ["run_stuck", "session_failed"] };
    const { calls } = fakeDaemon({}, json(200, { settings: saved }));
    expect(await saveAway(sent)).toEqual(saved);
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ method: "POST", url: "/api/away/settings", body: sent });
  });

  it("throws a refusal with the field it names", async () => {
    const message = "the digest time is HH:MM, 00:00 to 23:59";
    fakeDaemon({}, json(422, { error: message, field: "digest_at" }));
    const failed = await saveAway(sent).catch((e: unknown) => e);
    expect(failed).toBeInstanceOf(ApiError);
    expect(failed).toMatchObject({ message, field: "digest_at" });
  });
});
