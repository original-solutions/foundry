import { afterEach, describe, expect, it, vi } from "vitest";
import { listLessons, removeLesson } from "./lessonsApi";
import { json } from "./test-utils";

type Sent = { url: string; method: string; body: unknown };

function answer(...answers: Response[]): Sent[] {
  const sent: Sent[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      sent.push({ url, method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : undefined });
      const next = answers.shift();
      if (!next) throw new Error("unexpected request");
      return next;
    }),
  );
  return sent;
}

const lesson = (id: string) => ({ id, skill: "review", text: "- t", session: "s", project: null, project_name: null, at: 1, exported: false });

afterEach(() => vi.unstubAllGlobals());

describe("lessonsApi", () => {
  it("lists the held lessons", async () => {
    const sent = answer(json(200, { lessons: [lesson("a".repeat(32))] }));
    expect(await listLessons()).toEqual([lesson("a".repeat(32))]);
    expect(sent).toEqual([{ url: "/api/lessons", method: "GET", body: undefined }]);
  });

  it("reads a list without lessons as none", async () => {
    answer(json(200, {}));
    expect(await listLessons()).toEqual([]);
  });

  it("removes one lesson", async () => {
    const id = "b".repeat(32);
    const sent = answer(new Response(null, { status: 204 }));
    await removeLesson(id);
    expect(sent).toEqual([{ url: `/api/lessons/${id}/remove`, method: "POST", body: undefined }]);
  });

  it("throws the daemon's message when a remove is refused", async () => {
    answer(json(404, { error: "no such lesson" }));
    await expect(removeLesson("c".repeat(32))).rejects.toThrow("no such lesson");
  });
});
