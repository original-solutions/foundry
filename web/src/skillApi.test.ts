import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "./api";
import { removeSkill, uploadSkill } from "./skillApi";
import { json } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

function answer(response: Response) {
  const fetch = vi.fn(async (...args: [string, RequestInit?]) => (args.length > 0 ? response : response));
  vi.stubGlobal("fetch", fetch);
  return fetch;
}

describe("uploadSkill", () => {
  it("posts the archive as a raw application/x-tar body, not JSON", async () => {
    const fetch = answer(json(201, { id: "k1", name: "review", replaced: false }));
    const tar = new Uint8Array([1, 2, 3]);
    expect(await uploadSkill(tar)).toEqual({ id: "k1", name: "review", replaced: false });
    const [url, init] = fetch.mock.calls[0]!;
    expect(url).toBe("/api/skills");
    expect(init!.method).toBe("POST");
    expect(init!.headers).toEqual({ "content-type": "application/x-tar" });
    expect(init!.body).toBe(tar);
  });

  it("says the daemon could not be reached when the upload never gets there, in place of the browser's own words", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await expect(uploadSkill(new Uint8Array(1))).rejects.toThrow(`Can't reach the daemon at ${location.host}. Check your connection, then try again.`);
  });

  it("throws the daemon's message and status when it does not answer 201", async () => {
    answer(json(422, { error: "SKILL.md's frontmatter has no name" }));
    const error = await uploadSkill(new Uint8Array(1)).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).message).toBe("SKILL.md's frontmatter has no name");
    expect((error as ApiError).status).toBe(422);
  });

  it("gives up after two minutes with no answer, saying the skill may still have been added and to import it again", async () => {
    vi.useFakeTimers();
    try {
      let signal: AbortSignal | undefined;
      vi.stubGlobal(
        "fetch",
        vi.fn(
          (_url: string, init: RequestInit = {}) =>
            new Promise<Response>((_, reject) => {
              signal = init.signal ?? undefined;
              signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
            }),
        ),
      );
      const upload = uploadSkill(new Uint8Array(1)).catch((e: unknown) => e);
      await vi.advanceTimersByTimeAsync(119_000);
      expect(signal?.aborted).toBe(false);
      await vi.advanceTimersByTimeAsync(1_000);
      const error = await upload;
      expect(signal?.aborted).toBe(true);
      expect((error as Error).message).toBe("The machine did not answer within 2 minutes. The skill may still have been added, but this browser did not keep its folder: import it again.");
    } finally {
      vi.useRealTimers();
    }
  });

  it("says the status in a sentence when the answer carries no message", async () => {
    answer(new Response("too big", { status: 413 }));
    await expect(uploadSkill(new Uint8Array(1))).rejects.toThrow("The daemon answered 413 and gave no reason. Try again.");
  });
});

describe("removeSkill", () => {
  it("posts to the remove route and expects 204", async () => {
    const fetch = answer(new Response(null, { status: 204 }));
    await removeSkill("k 1");
    const [url, init] = fetch.mock.calls[0]!;
    expect(url).toBe("/api/skills/k%201/remove");
    expect(init!.method).toBe("POST");
  });

  it("throws the daemon's message for an unknown id", async () => {
    answer(json(404, { error: "no such skill" }));
    await expect(removeSkill("x")).rejects.toThrow("no such skill");
  });
});
