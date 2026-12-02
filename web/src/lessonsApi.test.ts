import { afterEach, describe, expect, it, vi } from "vitest";
import { exportLessons, EXPORT_BATCH, heldBySkill, listLessons, removeLesson } from "./lessonsApi";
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

describe("heldBySkill", () => {
  it("splits each held skill's lessons into new and written, in order, and leaves out skills not held", () => {
    const of = (id: string, skill: string, exported: boolean) => ({ id, skill, exported });
    const by = heldBySkill([of("1", "review", false), of("2", "review", true), of("3", "gone", false), of("4", "lint", true), of("5", "review", false)], new Set(["review", "lint", "docs"]));
    expect([...by.keys()]).toEqual(["review", "lint"]);
    expect(by.get("review")).toEqual({ fresh: [of("1", "review", false), of("5", "review", false)], written: [of("2", "review", true)] });
    expect(by.get("lint")).toEqual({ fresh: [], written: [of("4", "lint", true)] });
  });
});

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

  it("exports in batches of at most 500", async () => {
    expect(EXPORT_BATCH).toBe(500);
    const ids = Array.from({ length: 1201 }, (_, n) => n.toString(16).padStart(32, "0"));
    const sent = answer(new Response(null, { status: 204 }), new Response(null, { status: 204 }), new Response(null, { status: 204 }));
    await exportLessons(ids);
    expect(sent.map((s) => s.url)).toEqual(["/api/lessons/exported", "/api/lessons/exported", "/api/lessons/exported"]);
    expect(sent.map((s) => s.method)).toEqual(["POST", "POST", "POST"]);
    expect(sent.map((s) => (s.body as { ids: string[] }).ids)).toEqual([ids.slice(0, 500), ids.slice(500, 1000), ids.slice(1000)]);
  });

  it("sends nothing for no ids", async () => {
    const sent = answer();
    await exportLessons([]);
    expect(sent).toEqual([]);
  });

  it("stops at a refused batch with the daemon's message", async () => {
    const ids = Array.from({ length: 501 }, (_, n) => n.toString(16).padStart(32, "0"));
    const sent = answer(json(409, { error: "the coordinator is away" }));
    await expect(exportLessons(ids)).rejects.toThrow("the coordinator is away");
    expect(sent).toHaveLength(1);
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
