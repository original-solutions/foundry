import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { clearComposerDraft, leaveComposer, resetComposerDrafts, setComposerProject, useComposerDraft } from "./composerDraft";

afterEach(() => resetComposerDrafts());

describe("composerDraft", () => {
  it("starts from the defaults and keeps a change across mounts", () => {
    const first = renderHook(() => useComposerDraft("task"));
    expect(first.result.current[0]).toEqual({ task: "", name: "", base: "main", model: "opus", projectId: "", machine: "" });
    act(() => first.result.current[1]({ task: "Fix it", model: "sonnet" }));
    expect(first.result.current[0].task).toBe("Fix it");
    first.unmount();

    const again = renderHook(() => useComposerDraft("task"));
    expect(again.result.current[0]).toMatchObject({ task: "Fix it", model: "sonnet", base: "main" });
  });

  it("keeps a draft per id", () => {
    const a = renderHook(() => useComposerDraft("a"));
    const b = renderHook(() => useComposerDraft("b"));
    act(() => a.result.current[1]({ task: "one" }));
    expect(b.result.current[0].task).toBe("");
  });

  it("gives the same object until the draft changes", () => {
    const { result, rerender } = renderHook(() => useComposerDraft("task"));
    const before = result.current[0];
    rerender();
    expect(result.current[0]).toBe(before);
  });

  it("applies what it is opened with once, over nothing kept", () => {
    const { result } = renderHook(() => useComposerDraft("task", { task: "typed", machine: "m2" }));
    expect(result.current[0]).toMatchObject({ task: "typed", machine: "m2" });
  });

  it("leaves a kept draft alone when opened with nothing given", () => {
    const first = renderHook(() => useComposerDraft("task"));
    act(() => first.result.current[1]({ task: "kept", machine: "m3" }));
    first.unmount();
    const again = renderHook(() => useComposerDraft("task", { task: "", machine: "" }));
    expect(again.result.current[0]).toMatchObject({ task: "kept", machine: "m3" });
  });

  it("sets the project on every kept draft", () => {
    const a = renderHook(() => useComposerDraft("a"));
    const b = renderHook(() => useComposerDraft("b"));
    act(() => setComposerProject("p9"));
    expect(a.result.current[0].projectId).toBe("p9");
    expect(b.result.current[0].projectId).toBe("p9");
  });

  it("forgets a cleared draft", () => {
    const { result } = renderHook(() => useComposerDraft("task"));
    act(() => result.current[1]({ task: "x", projectId: "p1" }));
    act(() => clearComposerDraft("task"));
    expect(result.current[0]).toMatchObject({ task: "", projectId: "" });
  });

  it("applies what a box is opened with over a kept draft, keeping the rest of it", () => {
    const first = renderHook(() => useComposerDraft("task"));
    act(() => first.result.current[1]({ task: "old", machine: "m1" }));
    first.unmount();
    const again = renderHook(() => useComposerDraft("task", { task: "new" }));
    expect(again.result.current[0]).toMatchObject({ task: "new", machine: "m1" });
  });

  describe("a box that keeps its draft only across a leave", () => {
    const leave = "leave" as const;

    it("starts fresh with what it is given, empty values included, when it did not leave", () => {
      const first = renderHook(() => useComposerDraft("task", {}, leave));
      act(() => first.result.current[1]({ task: "abandoned", machine: "m1", base: "dev" }));
      first.unmount();
      const again = renderHook(() => useComposerDraft("task", { task: "", machine: "" }, leave));
      expect(again.result.current[0]).toEqual({ task: "", name: "", base: "main", model: "opus", projectId: "", machine: "" });
      again.unmount();
      const given = renderHook(() => useComposerDraft("task", { task: "new", machine: "m2" }, leave));
      expect(given.result.current[0]).toMatchObject({ task: "new", machine: "m2", base: "main" });
    });

    it("keeps its draft once it left, applies non-empty values over it, and forgets the leave after", () => {
      const first = renderHook(() => useComposerDraft("task", {}, leave));
      act(() => first.result.current[1]({ task: "old", machine: "m1" }));
      act(() => leaveComposer("task"));
      first.unmount();
      const back = renderHook(() => useComposerDraft("task", { task: "", machine: "m2" }, leave));
      expect(back.result.current[0]).toMatchObject({ task: "old", machine: "m2" });
      back.unmount();
      const next = renderHook(() => useComposerDraft("task", {}, leave));
      expect(next.result.current[0].task).toBe("");
    });
  });
});
