import { afterEach, describe, expect, it, vi } from "vitest";
import { json } from "./test-utils";
import { STEPS_EVERY, trailQuery } from "./trailRead";

afterEach(() => vi.unstubAllGlobals());

describe("the trail read", () => {
  it("keys a session's trail by the session", () => {
    expect(trailQuery("s1").queryKey).toEqual(["trail", "s1"]);
  });

  it("posts the session's trail path", async () => {
    const sent: { url: string; method?: string }[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init: RequestInit = {}) => {
        sent.push({ url, method: init.method });
        return json(200, { steps: [] });
      }),
    );
    expect(await trailQuery("s1").queryFn()).toEqual([]);
    expect(sent).toEqual([{ url: "/api/sessions/s1/trail", method: "POST" }]);
  });

  it("reads the trail every 2000 ms", () => {
    expect(STEPS_EVERY).toBe(2000);
  });
});
