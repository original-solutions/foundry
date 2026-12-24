import { describe, expect, it } from "vitest";
import { modelName } from "./modelName";

describe("a session's model name", () => {
  it.each([
    ["claude-opus-5-6", "opus 5.6"],
    ["claude-fable-5", "fable 5"],
    ["claude-haiku-4-5-20251001", "haiku 4.5"],
    ["claude-sonnet-4-20250514", "sonnet 4"],
  ])("shows the Claude id %s as %s", (ran_model, shown) => {
    expect(modelName({ model: "opus", ran_model })).toBe(shown);
  });

  it.each(["gpt-5.5-codex", "opus", "claude-3-5-sonnet-20241022", "claude-opus-5-6[1m]", "us.anthropic.claude-opus-5-6"])("shows %s, which is no plain Claude id, as it is", (ran_model) => {
    expect(modelName({ model: "sonnet", ran_model })).toBe(ran_model);
  });

  it("shows the asked model as it was asked until a version is reported", () => {
    expect(modelName({ model: "opus" })).toBe("opus");
    expect(modelName({ model: "claude-opus-5-6" })).toBe("claude-opus-5-6");
  });
});
