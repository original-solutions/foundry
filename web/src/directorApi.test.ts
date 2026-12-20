import { afterEach, describe, expect, it, vi } from "vitest";
import { addLearning, directorCountsKey, directorLearningsKey } from "./directorApi";
import { json } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("adding a director learning", () => {
  const answering = (reply: Response) => {
    const sent: unknown[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init: RequestInit = {}) => {
        sent.push(init.body ? JSON.parse(String(init.body)) : undefined);
        return reply;
      }),
    );
    return sent;
  };

  it("posts the project, the text and the id, and gives back the learning's number", async () => {
    const sent = answering(json(200, { number: 12 }));
    expect(await addLearning("p0", "Seed data is its own issue", "id-1")).toBe(12);
    expect(sent).toEqual([{ project: "p0", text: "Seed data is its own issue", id: "id-1" }]);
  });

  it("gives back no number when the daemon names none", async () => {
    answering(json(200, {}));
    expect(await addLearning("p0", "Seed data is its own issue", "id-1")).toBeUndefined();
  });

  it("names the query keys that the learnings list and the counts are read under", () => {
    expect(directorLearningsKey).toEqual(["director-learnings"]);
    expect(directorCountsKey).toEqual(["director-counts"]);
  });
});
