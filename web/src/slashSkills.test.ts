import { act, renderHook } from "@testing-library/react";
import type { KeyboardEvent } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MachineHeld } from "./api";
import type { HubSkill } from "./generated/wire";
import { hubOf, hubSkills, namedSkill, skillCommand, skillMatches, useSkillSuggest } from "./slashSkills";

function skill(name: string, description = `${name} does its job`): HubSkill {
  return { name, description };
}

function held(hub?: HubSkill[]): MachineHeld {
  return { logins: [], skill: false, default: null, gateway: null, vims: null, hub };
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

  it("offers nothing for the old plugin form", () => {
    expect(names("/foundry:dep")).toEqual([]);
    expect(names("/foundry:")).toEqual([]);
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

  it("lists a name held by two hub skills once, as the first one", () => {
    expect(skillMatches("/wee", [skill("weekly-deps", "old"), skill("weekly-deps", "new")])).toEqual([skill("weekly-deps", "old")]);
  });
});

describe("hubSkills", () => {
  it("is the union of every machine's hub names, a name on both once, the first non-empty description in machine order", () => {
    const all = hubSkills({
      m2: held([skill("weekly-deps", "from m2"), skill("only-m2")]),
      m1: held([skill("weekly-deps", ""), skill("shared", "m1 shared")]),
      m3: held([skill("shared", "m3 shared")]),
    });
    expect(all.map((s) => s.name).sort()).toEqual(["only-m2", "shared", "weekly-deps"]);
    expect(all.find((s) => s.name === "weekly-deps")?.description).toBe("from m2");
    expect(all.find((s) => s.name === "shared")?.description).toBe("m1 shared");
  });

  it("adds nothing for a machine with no hub", () => {
    expect(hubSkills({ m1: held(), m2: held([]), m3: held([skill("a")]) }).map((s) => s.name)).toEqual(["a"]);
    expect(hubSkills({})).toEqual([]);
  });
});

describe("skillCommand", () => {
  it("names the skill bare, then a space for its arguments", () => {
    expect(skillCommand("weekly-deps")).toBe("/weekly-deps ");
  });
});

describe("useSkillSuggest", () => {
  const pair = [skill("weekly-deps"), skill("weed")];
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
    const view = renderHook((props: { task: string }) => useSkillSuggest({ id: "task", task: props.task, setTask, hub: pair, box }), { initialProps: { task } });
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

describe("skills by machine", () => {
  const loop = skill("bold-ux-loop");
  const both = [loop, skill("x")];

  describe("namedSkill", () => {
    it("names the skill a prompt starts with when a hub holds it", () => {
      expect(namedSkill("/bold-ux-loop --rounds 25", both)).toBe("bold-ux-loop");
      expect(namedSkill("/bold-ux-loop", both)).toBe("bold-ux-loop");
      expect(namedSkill("/bold-ux-loop\n--rounds 25", both)).toBe("bold-ux-loop");
      expect(namedSkill("/x", both)).toBe("x");
    });

    it("names nothing for a command no hub holds, a path, a plugin command, a leading space or a later word", () => {
      for (const prompt of ["/code-review", "/loop", "/Users/x", "/foundry:x", " /bold-ux-loop", "do /bold-ux-loop", "/bold-ux-loopy", "/Bold-ux-loop", "/bold-ux-loop/x", "/", "", "Fix the login page."]) {
        expect(namedSkill(prompt, both), prompt).toBeUndefined();
      }
    });
  });

  describe("hubOf", () => {
    const fleet = { mac: held([loop, skill("weekly-deps")]), w3: held([skill("weekly-deps"), skill("deps-audit")]), old: held() };
    const names = (hub: HubSkill[] | undefined) => hub?.map((s) => s.name).sort();

    it("gives no single hub when Foundry chooses, so the box offers every machine's", () => {
      expect(hubOf(fleet, "choose", "mac")).toBeUndefined();
    });

    it("gives a named machine's hub alone, and none for a machine that reported no hub", () => {
      expect(names(hubOf(fleet, "w3", "mac"))).toEqual(["deps-audit", "weekly-deps"]);
      expect(hubOf(fleet, "old", "mac")).toEqual([]);
      expect(hubOf(fleet, "gone", "mac")).toEqual([]);
    });

    it("gives this machine's hub for this machine and for Vims", () => {
      expect(names(hubOf(fleet, undefined, "mac"))).toEqual(["bold-ux-loop", "weekly-deps"]);
      expect(names(hubOf(fleet, "vims", "mac"))).toEqual(["bold-ux-loop", "weekly-deps"]);
      expect(names(hubOf(fleet, undefined, "w3"))).toEqual(["deps-audit", "weekly-deps"]);
    });

    it("gives no single hub for this machine or Vims until this machine is known", () => {
      expect(hubOf(fleet, undefined, undefined)).toBeUndefined();
      expect(hubOf(fleet, "vims", undefined)).toBeUndefined();
    });
  });
});
