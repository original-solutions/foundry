import { act, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { createElement, StrictMode, type ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "./api";
import { withFleet } from "./test-utils";
import { emptyState } from "./fleet";
import { session } from "./test-fixtures";
import { ComposerDraftsContext, ComposerDraftsProvider, createComposerDrafts, useComposerDraft, useReplyDraft, type Draft } from "./composerDraft";

function boxes(strict = false) {
  const store = createComposerDrafts();
  const wrapper = ({ children }: { children: ReactNode }) => {
    const provided = createElement(ComposerDraftsContext.Provider, { value: store }, children);
    return strict ? createElement(StrictMode, null, provided) : provided;
  };
  const openBox = (id: string, initial?: Partial<Draft>, keep?: boolean) => renderHook(() => useComposerDraft(id, initial, keep), { wrapper });
  return { store, box: openBox, wrapper };
}

describe("composerDraft", () => {
  it("keeps the drafts of two separately provided stores apart, and a pending pick too", () => {
    const one = boxes();
    const two = boxes();
    const a = one.box("task");
    act(() => a.result.current[1]({ task: "one's" }));
    act(() => one.store.pickProject("p9"));
    expect(two.box("task").result.current[0]).toMatchObject({ task: "" });
    expect(one.box("other").result.current[0].projectId).toBe("p9");
  });

  it("keeps a draft typed under one ComposerDraftsProvider out of another", () => {
    const wrap = ({ children }: { children: ReactNode }) => createElement(ComposerDraftsProvider, null, children);
    const one = renderHook(() => useComposerDraft("task"), { wrapper: wrap });
    const two = renderHook(() => useComposerDraft("task"), { wrapper: wrap });
    act(() => one.result.current[1]({ task: "one's" }));
    expect(one.result.current[0].task).toBe("one's");
    expect(two.result.current[0].task).toBe("");
  });

  it("shows a project picked after a box with nothing typed mounted, and still reads an unopened id as nothing stored", () => {
    const { store, box } = boxes();
    const shown = box("task");
    act(() => store.pickProject("p9"));
    expect(shown.result.current[0].projectId).toBe("p9");
    const listener = vi.fn();
    store.subscribe(listener);
    expect(store.read("never-opened").projectId).toBeUndefined();
    expect(listener).not.toHaveBeenCalled();
    act(() => store.pickProject("p10"));
    expect(store.read("never-opened").projectId).toBeUndefined();
  });

  it("reads a box with no draft as one frozen default, writing nothing", () => {
    const { store } = boxes();
    const first = store.read("a");
    expect(Object.isFrozen(first)).toBe(true);
    expect(store.read("b")).toBe(first);
    const listener = vi.fn();
    store.subscribe(listener);
    store.read("c");
    expect(listener).not.toHaveBeenCalled();
    store.forgetSent("a", first);
    expect(store.read("a")).toBe(first);
  });

  it("writes nothing to the store while a box renders, only once it has mounted", () => {
    const { store, wrapper } = boxes();
    const writers = (["open", "change", "pickProject", "clear", "forgetSent"] as const).map((name) => vi.spyOn(store, name));
    const written = () => writers.reduce((sum, spy) => sum + spy.mock.calls.length, 0);
    const open = writers[0];
    const seen: number[] = [];
    const { result } = renderHook(
      () => {
        const drafted = useComposerDraft("task", { task: "typed" });
        seen.push(written());
        return drafted;
      },
      { wrapper },
    );
    expect(seen[0]).toBe(0);
    expect(open).toHaveBeenCalledTimes(1);
    expect(result.current[0].task).toBe("typed");
  });

  it("shows what a box opens with from its first render, before the store holds it", () => {
    const { store, box, wrapper } = boxes();
    const firstRender = (id: string, initial: Partial<Draft>, keep: boolean) => {
      const seen: Draft[] = [];
      renderHook(
        () => {
          const drafted = useComposerDraft(id, initial, keep);
          seen.push(drafted[0]);
          return drafted;
        },
        { wrapper },
      );
      return seen[0];
    };
    const dialog = box("new-task", {}, false);
    act(() => dialog.result.current[1]({ task: "abandoned", machine: "m1" }));
    dialog.unmount();
    expect(firstRender("new-task", { task: "given" }, false)).toStrictEqual({ task: "given", name: "", base: "", model: "opus" });
    act(() => store.pickProject("p9"));
    expect(firstRender("board-task", { task: "from the palette" }, true)).toMatchObject({ task: "from the palette", projectId: "p9" });
  });

  it("opens the same draft when mounted twice, as StrictMode does, and uses a pick once", () => {
    const { store, box } = boxes(true);
    act(() => store.pickProject("p9"));
    const kept = box("board-task", { task: "typed" });
    expect(kept.result.current[0]).toMatchObject({ task: "typed", projectId: "p9" });
    act(() => store.clear("board-task"));
    expect(kept.result.current[0].projectId).toBeUndefined();
    expect(box("second-task").result.current[0].projectId).toBeUndefined();
  });

  it("does not open a box again when it renders with a new initial", () => {
    const { wrapper } = boxes();
    const { result, rerender } = renderHook(({ initial }) => useComposerDraft("task", initial), { wrapper, initialProps: { initial: { task: "first" } } });
    act(() => result.current[1]({ task: "edited" }));
    rerender({ initial: { task: "second" } });
    expect(result.current[0].task).toBe("edited");
  });

  it("starts from the defaults and keeps a change across mounts", () => {
    const { box } = boxes();
    const first = box("task");
    expect(first.result.current[0]).toStrictEqual({ task: "", name: "", base: "", model: "opus" });
    act(() => first.result.current[1]({ task: "Fix it", model: "sonnet" }));
    expect(first.result.current[0].task).toBe("Fix it");
    first.unmount();

    const again = box("task");
    expect(again.result.current[0]).toMatchObject({ task: "Fix it", model: "sonnet", base: "" });
  });

  it("keeps a draft per id", () => {
    const { box } = boxes();
    const a = box("a");
    const b = box("b");
    act(() => a.result.current[1]({ task: "one" }));
    expect(b.result.current[0].task).toBe("");
  });

  it("gives the same object until the draft changes", () => {
    const { box } = boxes();
    const { result, rerender } = box("task");
    const before = result.current[0];
    rerender();
    expect(result.current[0]).toBe(before);
  });

  it("applies what it is opened with once, over nothing kept", () => {
    const { box } = boxes();
    const { result } = box("task", { task: "typed", machine: "m2" });
    expect(result.current[0]).toMatchObject({ task: "typed", machine: "m2" });
  });

  it("leaves a kept draft alone when opened with nothing given", () => {
    const { box } = boxes();
    const first = box("task");
    act(() => first.result.current[1]({ task: "kept", machine: "m3" }));
    first.unmount();
    const again = box("task", { task: "", machine: undefined });
    expect(again.result.current[0]).toMatchObject({ task: "kept", machine: "m3" });
  });

  it("sets the project on every kept draft", () => {
    const { store, box } = boxes();
    const a = box("a");
    const b = box("b");
    act(() => a.result.current[1]({ task: "one" }));
    act(() => b.result.current[1]({ task: "two" }));
    act(() => store.pickProject("p9"));
    expect(a.result.current[0].projectId).toBe("p9");
    expect(b.result.current[0].projectId).toBe("p9");
  });

  it("starts a draft made after a project was added on that project", () => {
    const { store, box } = boxes();
    act(() => store.pickProject("p9"));
    const { result } = box("board-task");
    expect(result.current[0].projectId).toBe("p9");
  });

  it("chooses an added project only in the first box shown after the add, not in a draft made after that box started a task", () => {
    const { store, box } = boxes();
    act(() => store.pickProject("p9"));
    const board = box("board-task");
    expect(board.result.current[0].projectId).toBe("p9");
    act(() => store.clear("board-task"));
    expect(board.result.current[0].projectId).toBeUndefined();
    board.unmount();
    expect(box("launch-task").result.current[0].projectId).toBeUndefined();
  });

  it("ends the pick once a box whose draft was kept is shown again, so its next draft is back on the first project", () => {
    const { store, box } = boxes();
    const first = box("board-task");
    act(() => first.result.current[1]({ task: "kept" }));
    first.unmount();
    act(() => store.pickProject("p9"));
    const back = box("board-task");
    expect(back.result.current[0]).toMatchObject({ task: "kept", projectId: "p9" });
    act(() => store.clear("board-task"));
    expect(back.result.current[0].projectId).toBeUndefined();
  });

  it("opens a box that keeps nothing on what it is given, not on a project just added, and leaves the pick for the next box", () => {
    const { store, box } = boxes();
    act(() => store.pickProject("p9"));
    const dialog = box("new-task", {}, false);
    expect(dialog.result.current[0].projectId).toBeUndefined();
    expect(box("board-task").result.current[0].projectId).toBe("p9");
  });

  it("forgets a cleared draft", () => {
    const { store, box } = boxes();
    const { result } = box("task");
    act(() => result.current[1]({ task: "x", projectId: "p1" }));
    act(() => store.clear("task"));
    expect(result.current[0]).toMatchObject({ task: "" });
  });

  it("applies what a box is opened with over a kept draft, keeping the rest of it", () => {
    const { box } = boxes();
    const first = box("task");
    act(() => first.result.current[1]({ task: "old", machine: "m1" }));
    first.unmount();
    const again = box("task", { task: "new" });
    expect(again.result.current[0]).toMatchObject({ task: "new", machine: "m1" });
  });

  it("starts a box that keeps nothing fresh with what it is given, empty values included, each time it mounts", () => {
    const { box } = boxes();
    const first = box("task", {}, false);
    act(() => first.result.current[1]({ task: "abandoned", machine: "m1", base: "dev" }));
    first.unmount();
    const again = box("task", { task: "", machine: undefined }, false);
    expect(again.result.current[0]).toStrictEqual({ task: "", name: "", base: "", model: "opus" });
    again.unmount();
    const given = box("task", { task: "new", machine: "m2" }, false);
    expect(given.result.current[0]).toMatchObject({ task: "new", machine: "m2", base: "" });
  });
});

describe("composerDraft effort", () => {
  it("keeps an effort picked per draft and forgets it when the draft is cleared", () => {
    const { store, box } = boxes();
    const shown = box("task");
    expect(shown.result.current[0].effort).toBeUndefined();
    act(() => shown.result.current[1]({ effort: "max" }));
    expect(shown.result.current[0].effort).toBe("max");
    expect(box("other").result.current[0].effort).toBeUndefined();
    act(() => store.clear("task"));
    expect(shown.result.current[0].effort).toBeUndefined();
  });
});

describe("composerDraft pull request from a card", () => {
  it("drops the pull request when the draft moves to another project, and keeps it on its own", () => {
    const store = createComposerDrafts();
    store.open("task", { projectId: "p2", pr: 77 }, false);
    store.change("task", { projectId: "p2" });
    expect(store.read("task").pr).toBe(77);
    store.change("task", { projectId: "p1" });
    expect(store.read("task").pr).toBeUndefined();
    store.open("task", { projectId: "p2", pr: 77 }, false);
    store.pickProject("p2");
    expect(store.read("task").pr).toBe(77);
    store.pickProject("p9");
    expect(store.read("task")).toMatchObject({ projectId: "p9" });
    expect(store.read("task").pr).toBeUndefined();
  });
});

describe("composerDraft shared default model", () => {
  it("starts drafts on the model the store was made with", () => {
    const store = createComposerDrafts("sonnet");
    const box = renderHook(() => useComposerDraft("task"), {
      wrapper: ({ children }: { children: ReactNode }) => createElement(ComposerDraftsContext.Provider, { value: store }, children),
    });
    expect(box.result.current[0].model).toBe("sonnet");
    expect(store.read("never-opened").model).toBe("sonnet");
    expect(store.read("a")).toBe(store.read("b"));
    expect(Object.isFrozen(store.read("a"))).toBe(true);
  });

  it("moves drafts whose model was not changed to a later default, and keeps one the person changed", () => {
    const store = createComposerDrafts();
    store.open("untouched", {}, true);
    store.open("changed", {}, true);
    store.change("changed", { model: "haiku" });
    store.change("typed", { task: "Fix it" });
    const listener = vi.fn();
    store.subscribe(listener);
    store.setDefaultModel("sonnet");
    expect(listener).toHaveBeenCalled();
    expect(store.read("untouched").model).toBe("sonnet");
    expect(store.read("typed").model).toBe("sonnet");
    expect(store.read("changed").model).toBe("haiku");
    expect(store.read("unopened").model).toBe("sonnet");
    store.clear("changed");
    store.open("changed", {}, true);
    store.setDefaultModel("opus");
    expect(store.read("changed").model).toBe("opus");
  });

  it("reads the model from the settings above it", () => {
    const fleet = { ...emptyState, synced: true, settings: { ...emptyState.settings, accounts: { defaults: { provider: "claude", model: "sonnet", effort: "low" } } } };
    const wrapper = ({ children }: { children: ReactNode }) => withFleet(createElement(ComposerDraftsProvider, null, children), { state: fleet });
    const box = renderHook(() => useComposerDraft("task"), { wrapper });
    expect(box.result.current[0].model).toBe("sonnet");
  });
});

describe("a reply's draft", () => {
  const replies = (store = createComposerDrafts()) => {
    const wrapper = ({ children }: { children: ReactNode }) => createElement(ComposerDraftsContext.Provider, { value: store }, children);
    return { store, box: (terminal: string) => renderHook(() => useReplyDraft(terminal), { wrapper }) };
  };

  it("belongs to its terminal and outlives its box", () => {
    const { box } = replies();
    const first = box("t1");
    act(() => first.result.current.setDraft("half"));
    first.unmount();
    expect(box("t2").result.current.draft).toBe("");
    expect(box("t1").result.current.draft).toBe("half");
  });

  it("leaves a project picked for the next task to the task box", () => {
    const { store, box } = replies();
    act(() => store.pickProject("p9"));
    const reply = box("t1");
    act(() => reply.result.current.setDraft("half"));
    expect(store.opened("task", {}, true).projectId).toBe("p9");
  });

  function Box({ terminal }: { terminal: string }) {
    const { draft, setDraft } = useReplyDraft(terminal);
    return <input aria-label="reply" value={draft} onChange={(event) => setDraft(event.target.value)} />;
  }
  const page = (records: AnyRecord[], box: boolean, synced = true) => withFleet(<ComposerDraftsProvider>{box && <Box terminal="t1" />}</ComposerDraftsProvider>, { sent: { ...emptyState, synced, records } });
  const box = () => screen.getByRole<HTMLInputElement>("textbox", { name: "reply" });
  const idle = session("m1", "s1", "w1", "t1");

  it.each([
    ["ended", [session("m1", "s1", "w1", "t1", "finished", { version: 2 })]],
    ["was deleted", [session("m1", "s1", "w1", "t1", "idle", { version: 2, deleted: true })]],
    ["left the fleet", []],
  ])("is dropped once its session %s", (_, after) => {
    const shown = render(page([idle], true));
    fireEvent.change(box(), { target: { value: "half" } });
    shown.rerender(page([idle], false));
    shown.rerender(page([idle], true));
    expect(box().value).toBe("half");
    shown.rerender(page(after, false));
    shown.rerender(page([idle], true));
    expect(box().value).toBe("");
  });

  it("stays while its session works, and while the fleet is not known", () => {
    const shown = render(page([idle], true));
    fireEvent.change(box(), { target: { value: "half" } });
    shown.rerender(page([session("m1", "s1", "w1", "t1", "working", { version: 2 })], false));
    shown.rerender(page([], false, false));
    shown.rerender(page([idle], true));
    expect(box().value).toBe("half");
  });
});
