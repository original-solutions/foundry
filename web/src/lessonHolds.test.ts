import { describe, expect, it } from "vitest";
import { addition } from "./lessonWrite";
import shared from "./lesson_holds_cases.json?raw";

describe("addition on the daemon's holds cases", () => {
  const { cases } = JSON.parse(shared) as { cases: { file: string; lesson: string; holds: boolean }[] };

  it("has the daemon's cases to run", () => {
    expect(cases.length).toBeGreaterThan(0);
  });

  it.each(cases)("finds $lesson in $file held: $holds", ({ file, lesson, holds }) => {
    expect(addition(file, [{ id: "1", text: lesson }]).suffix === "").toBe(holds);
  });
});
