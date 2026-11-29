import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { clearComposerDraft, setComposerProject, useComposerDraft } from "./composerDraft";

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

  it("starts a draft made after a project was added on that project", () => {
    act(() => setComposerProject("p9"));
    const { result } = renderHook(() => useComposerDraft("board-task"));
    expect(result.current[0].projectId).toBe("p9");
  });

  it("chooses an added project only in the first box shown after the add, not in a draft made after that box started a task", () => {
    act(() => setComposerProject("p9"));
    const board = renderHook(() => useComposerDraft("board-task"));
    expect(board.result.current[0].projectId).toBe("p9");
    act(() => clearComposerDraft("board-task"));
    expect(board.result.current[0].projectId).toBe("");
    board.unmount();
    expect(renderHook(() => useComposerDraft("launch-task")).result.current[0].projectId).toBe("");
  });

  it("ends the pick once a box whose draft was kept is shown again, so its next draft is back on the first project", () => {
    const first = renderHook(() => useComposerDraft("board-task"));
    act(() => first.result.current[1]({ task: "kept" }));
    first.unmount();
    act(() => setComposerProject("p9"));
    const back = renderHook(() => useComposerDraft("board-task"));
    expect(back.result.current[0]).toMatchObject({ task: "kept", projectId: "p9" });
    act(() => clearComposerDraft("board-task"));
    expect(back.result.current[0].projectId).toBe("");
  });

  it("opens a box that keeps nothing on what it is given, not on a project just added, and leaves the pick for the next box", () => {
    act(() => setComposerProject("p9"));
    const dialog = renderHook(() => useComposerDraft("new-task", {}, false));
    expect(dialog.result.current[0].projectId).toBe("");
    expect(renderHook(() => useComposerDraft("board-task")).result.current[0].projectId).toBe("p9");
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

  it("starts a box that keeps nothing fresh with what it is given, empty values included, each time it mounts", () => {
    const first = renderHook(() => useComposerDraft("task", {}, false));
    act(() => first.result.current[1]({ task: "abandoned", machine: "m1", base: "dev" }));
    first.unmount();
    const again = renderHook(() => useComposerDraft("task", { task: "", machine: "" }, false));
    expect(again.result.current[0]).toEqual({ task: "", name: "", base: "main", model: "opus", projectId: "", machine: "" });
    again.unmount();
    const given = renderHook(() => useComposerDraft("task", { task: "new", machine: "m2" }, false));
    expect(given.result.current[0]).toMatchObject({ task: "new", machine: "m2", base: "main" });
  });
});
