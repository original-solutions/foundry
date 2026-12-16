import { act, renderHook } from "@testing-library/react";
import type { KeyboardEvent } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SharedSettings, Skill } from "./api";
import { skillCommand, skillMatches, useSkillSuggest } from "./slashSkills";

function skill(name: string, description = `${name} does its job`, id = name): Skill {
  return { id, name, description, digest: "a".repeat(64), size: 10, files: 1 };
}

const library = [skill("weekly-deps"), skill("release-notes"), skill("triage-bugs"), skill("deps-audit")];
const names = (task: string, skills = library) => skillMatches(task, skills).map((s) => s.name);

describe("skillMatches", () => {
  it("lists every skill by name for a lone slash", () => {
    expect(names("/")).toEqual(["deps-audit", "release-notes", "triage-bugs", "weekly-deps"]);
  });

  it("narrows as the name is typed, names that start with it first", () => {
    expect(names("/dep")).toEqual(["deps-audit", "weekly-deps"]);
    expect(names("/wee")).toEqual(["weekly-deps"]);
    expect(names("/notes")).toEqual(["release-notes"]);
  });

  it("ignores case", () => {
    expect(names("/WEE")).toEqual(["weekly-deps"]);
  });

  it("reads the plugin form the same as the bare one", () => {
    expect(names("/foundry:dep")).toEqual(["deps-audit", "weekly-deps"]);
    expect(names("/foundry:")).toEqual(names("/"));
  });

  it("offers nothing once the command is followed by anything", () => {
    expect(names("/weekly-deps ")).toEqual([]);
    expect(names("/weekly-deps\n")).toEqual([]);
    expect(names("/wee now")).toEqual([]);
  });

  it("offers nothing for a task that is not a slash command, a path or another plugin's command", () => {
    expect(names("")).toEqual([]);
    expect(names("fix /dep")).toEqual([]);
    expect(names(" /dep")).toEqual([]);
    expect(names("/Users/tom")).toEqual([]);
    expect(names("/other:dep")).toEqual([]);
    expect(names("/zzz")).toEqual([]);
  });

  it("lists a name held by two skills once, as the one with the newer stamp", () => {
    const twins = [skill("weekly-deps", "old", "a"), skill("weekly-deps", "new", "b"), skill("weekly-deps", "tied", "c")];
    const described = (stamps: SharedSettings["stamps"]) => skillMatches("/wee", twins, stamps).map((s) => s.description);
    expect(described({})).toEqual(["old"]);
    expect(described({ "skill:a": { seq: 3, by: "m1" }, "skill:b": { seq: 5, by: "m2" } })).toEqual(["new"]);
    expect(described({ "skill:a": { seq: 5, by: "m1" }, "skill:b": { seq: 3, by: "m2" } })).toEqual(["old"]);
    expect(described({ "skill:a": { seq: 5, by: "m2" }, "skill:c": { seq: 5, by: "m1" } })).toEqual(["tied"]);
  });
});

describe("skillCommand", () => {
  it("names the skill by Foundry's plugin, then a space for its arguments", () => {
    expect(skillCommand("weekly-deps")).toBe("/foundry:weekly-deps ");
  });
});

describe("useSkillSuggest", () => {
  const pair = [skill("weekly-deps"), skill("weed")];
  const shared: SharedSettings = {
    seq: 0,
    machines: [],
    priority: [],
    projects: [],
    limits: {},
    stamps: {},
    seen: {},
    overwritten: {},
    numbered: {},
    skills: Object.fromEntries(pair.map((s) => [s.id, s])),
  };

  function key(name: string, held: { metaKey?: boolean; ctrlKey?: boolean; shiftKey?: boolean; isComposing?: boolean } = {}) {
    const preventDefault = vi.fn();
    const event = {
      key: name,
      shiftKey: held.shiftKey ?? false,
      altKey: false,
      metaKey: held.metaKey ?? false,
      ctrlKey: held.ctrlKey ?? false,
      nativeEvent: { isComposing: held.isComposing ?? false },
      preventDefault,
    } as unknown as KeyboardEvent<HTMLTextAreaElement>;
    return { event, preventDefault };
  }

  function suggest(task = "/wee") {
    const setTask = vi.fn();
    const focus = vi.fn();
    const box = { current: { focus } as unknown as HTMLTextAreaElement };
    const view = renderHook((props: { task: string }) => useSkillSuggest({ id: "task", task: props.task, setTask, settings: shared, box }), { initialProps: { task } });
    const press = (name: string, held?: Parameters<typeof key>[1]) => {
      const { event, preventDefault } = key(name, held);
      let handled = false;
      act(() => {
        handled = view.result.current.suggesting(event);
      });
      return { handled, prevented: preventDefault.mock.calls.length > 0 };
    };
    return { view, setTask, focus, press };
  }

  const shown = (view: ReturnType<typeof suggest>["view"]) => view.result.current.matches.map((s) => s.name);

  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("lists the matches in skillMatches' order with the first one active", () => {
    const { view } = suggest();
    expect(shown(view)).toEqual(skillMatches("/wee", pair).map((s) => s.name));
    expect(shown(view)).toEqual(["weed", "weekly-deps"]);
    expect(view.result.current.at).toBe(0);
    expect(view.result.current.active).toBe("task-skill-0");
    expect(view.result.current.optionId(1)).toBe("task-skill-1");
  });

  it("moves the choice down with ArrowDown and wraps to the first", () => {
    const { view, press } = suggest();
    expect(press("ArrowDown")).toEqual({ handled: true, prevented: true });
    expect(view.result.current.at).toBe(1);
    expect(view.result.current.active).toBe("task-skill-1");
    press("ArrowDown");
    expect(view.result.current.at).toBe(0);
  });

  it("wraps ArrowUp from the first option to the last", () => {
    const { view, press } = suggest();
    expect(press("ArrowUp")).toEqual({ handled: true, prevented: true });
    expect(view.result.current.at).toBe(1);
  });

  it("completes the active option on Tab or a plain Enter and focuses the box", () => {
    const tab = suggest();
    expect(tab.press("Tab")).toEqual({ handled: true, prevented: true });
    expect(tab.setTask).toHaveBeenCalledWith(skillCommand("weed"));
    expect(tab.focus).toHaveBeenCalled();
    const enter = suggest();
    enter.press("ArrowDown");
    expect(enter.press("Enter")).toEqual({ handled: true, prevented: true });
    expect(enter.setTask).toHaveBeenCalledWith(skillCommand("weekly-deps"));
  });

  it("leaves Enter with Cmd or Ctrl held to the caller", () => {
    const { press, setTask } = suggest();
    expect(press("Enter", { metaKey: true })).toEqual({ handled: false, prevented: false });
    expect(press("Enter", { ctrlKey: true })).toEqual({ handled: false, prevented: false });
    expect(setTask).not.toHaveBeenCalled();
  });

  it("completes the option it is given", () => {
    const { view, setTask, focus } = suggest();
    act(() => view.result.current.complete("weekly-deps"));
    expect(setTask).toHaveBeenCalledWith(skillCommand("weekly-deps"));
    expect(focus).toHaveBeenCalled();
  });

  it("hides the list on dismiss while the task stays, and says when there is nothing to hide", () => {
    const { view, setTask } = suggest();
    let hid: boolean | undefined;
    act(() => {
      hid = view.result.current.dismiss();
    });
    expect(hid).toBe(true);
    expect(shown(view)).toEqual([]);
    expect(view.result.current.active).toBeUndefined();
    expect(setTask).not.toHaveBeenCalled();
    act(() => {
      hid = view.result.current.dismiss();
    });
    expect(hid).toBe(false);
    expect(suggest("plain words").view.result.current.dismiss()).toBe(false);
  });

  it("hides the list on Escape", () => {
    const { view, press } = suggest();
    expect(press("Escape")).toEqual({ handled: true, prevented: true });
    expect(shown(view)).toEqual([]);
    expect(press("Escape")).toEqual({ handled: false, prevented: false });
  });

  it("shows the list again from the first option once the task changes", () => {
    const { view, press } = suggest();
    press("ArrowDown");
    view.rerender({ task: "/we" });
    expect(view.result.current.at).toBe(0);
    press("ArrowDown");
    act(() => {
      view.result.current.dismiss();
    });
    view.rerender({ task: "/wee" });
    expect(shown(view)).toEqual(["weed", "weekly-deps"]);
    expect(view.result.current.at).toBe(0);
  });

  it("does not handle a key while text is being composed", () => {
    const { view, press, setTask } = suggest();
    expect(press("ArrowDown", { isComposing: true })).toEqual({ handled: false, prevented: false });
    expect(press("Enter", { isComposing: true })).toEqual({ handled: false, prevented: false });
    expect(view.result.current.at).toBe(0);
    expect(setTask).not.toHaveBeenCalled();
  });

  it("scrolls the active option into view", () => {
    const option = document.createElement("li");
    option.id = "task-skill-1";
    const scrollIntoView = vi.fn();
    option.scrollIntoView = scrollIntoView;
    document.body.append(option);
    const { press } = suggest();
    press("ArrowDown");
    expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });
  });
});
