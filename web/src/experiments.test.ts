import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { experiments, forgetExperiments, setExperiment, useEnabledExperiments, useExperiment } from "./experiments";

const KEY = "foundry.labs";

const unlocks = () => renderHook(() => useExperiment("unlocks")).result.current;

afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
  forgetExperiments();
});

describe("experiments", () => {
  it("knows two experiments, What this unlocks and then Click away to close", () => {
    expect(experiments.map(({ key, title }) => [key, title])).toEqual([
      ["unlocks", "What this unlocks"],
      ["clickAway", "Click away to close"],
    ]);
  });

  it("is off in a browser that never chose", () => {
    expect(unlocks()).toBe(false);
  });

  it.each(["", "{", "null", "true", '"unlocks"', "[]", '["unlocks"]', "{}", '{"unlocks":"true"}', '{"unlocks":1}', '{"unlocks":null}', '{"unlocks":false}', '{"other":true}'])("reads %s as off", (kept) => {
    localStorage.setItem(KEY, kept);
    expect(unlocks()).toBe(false);
  });

  it("ignores an unknown key beside a known one", () => {
    localStorage.setItem(KEY, '{"other":true,"unlocks":true}');
    const { result } = renderHook(() => useEnabledExperiments());
    expect(result.current).toEqual(["unlocks"]);
  });

  it("keeps the choice as {\"unlocks\":true} at once, and tells everyone who reads it", () => {
    const { result } = renderHook(() => useExperiment("unlocks"));
    act(() => setExperiment("unlocks", true));
    expect(localStorage.getItem(KEY)).toBe('{"unlocks":true}');
    expect(result.current).toBe(true);
    act(() => setExperiment("unlocks", false));
    expect(result.current).toBe(false);
    expect(unlocks()).toBe(false);
  });

  it("keeps each choice beside the other", () => {
    const { result } = renderHook(() => useEnabledExperiments());
    act(() => setExperiment("clickAway", true));
    expect(localStorage.getItem("foundry.labs")).toBe('{"clickAway":true}');
    act(() => setExperiment("unlocks", true));
    expect(localStorage.getItem("foundry.labs")).toBe('{"unlocks":true,"clickAway":true}');
    act(() => setExperiment("unlocks", false));
    expect(result.current).toEqual(["clickAway"]);
  });

  it("holds the choice until a reload when the browser refuses storage", () => {
    const refused = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("refused", "QuotaExceededError");
    });
    const { result } = renderHook(() => useExperiment("unlocks"));
    act(() => setExperiment("unlocks", true));
    expect(result.current).toBe(true);
    act(() => setExperiment("unlocks", false));
    expect(result.current).toBe(false);
    act(() => setExperiment("unlocks", true));
    forgetExperiments();
    expect(unlocks()).toBe(false);
    refused.mockRestore();
    act(() => setExperiment("unlocks", true));
    expect(localStorage.getItem(KEY)).toBe('{"unlocks":true}');
  });

  it("follows a choice another tab of this browser makes", () => {
    const { result } = renderHook(() => useExperiment("unlocks"));
    act(() => {
      localStorage.setItem(KEY, '{"unlocks":true}');
      window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
    });
    expect(result.current).toBe(true);
  });
});
