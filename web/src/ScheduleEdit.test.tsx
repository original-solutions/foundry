import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { Schedule } from "./api";
import { ScheduleEdit } from "./ScheduleEdit";

const nightly: Schedule = {
  id: "s1",
  project: "p1",
  base: "",
  name: "nightly-deps",
  model: "opus",
  prompt: "Bump the deps",
  when: { every: "day", hour: 9, minute: 0 },
  zone: "UTC",
  paused: false,
  armed: 1,
  fired: null,
};
const same = { model: "opus", prompt: "Bump the deps", when: nightly.when };
const locked = "A notification setting can be edited once the acting coordinator speaks protocol 42";

function edit(over: Partial<Schedule> = {}, limitLocked?: string) {
  const onSave = vi.fn();
  const form = (limit: Partial<Schedule> = {}) => <ScheduleEdit schedule={{ ...nightly, ...over, ...limit }} pending={false} limitLocked={limitLocked} defaultEffort="high" onSave={onSave} onCancel={() => {}} />;
  const { rerender } = render(form());
  const again = (limit: Partial<Schedule>) => rerender(form(limit));
  const field = (label: string) => screen.getByLabelText(label) as HTMLInputElement;
  const change = (label: string, value: string) => fireEvent.change(field(label), { target: { value } });
  const save = () => screen.getByRole("button", { name: "Save" }) as HTMLButtonElement;
  return { onSave, field, change, save, again };
}

describe("unattended work", () => {
  it.each([
    ["none, as 120 minutes and End it", {}, "120", "stop"],
    ["its own", { limit_minutes: 45, on_limit: "notify" as const }, "45", "notify"],
  ])("starts from the limit the schedule has: %s", (_, limit, minutes, then) => {
    const { field } = edit(limit);
    expect(field("Stop after").value).toBe(minutes);
    expect(field("Then").value).toBe(then);
  });

  it("sends no limit fields when they are left alone", () => {
    const { onSave, change, save } = edit({ limit_minutes: 45, on_limit: "notify" });
    expect(save().disabled).toBe(true);
    change("Task", "Bump every dep");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...same, prompt: "Bump every dep" }]]);
  });

  it("sends no limit fields when they are left alone and the limit changes elsewhere meanwhile", () => {
    const { onSave, field, change, save, again } = edit({ limit_minutes: 45, on_limit: "notify" });
    again({ limit_minutes: 600, on_limit: "stop" });
    expect(field("Stop after").value).toBe("45");
    expect(save().disabled).toBe(true);
    change("Task", "Bump every dep");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...same, prompt: "Bump every dep" }]]);
  });

  it("sends a changed limit, a changed action, or both", () => {
    const { onSave, change, save } = edit();
    change("Stop after", "30");
    fireEvent.click(save());
    change("Then", "notify");
    fireEvent.click(save());
    change("Stop after", "120");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...same, limit_minutes: 30 }], [{ ...same, limit_minutes: 30, on_limit: "notify" }], [{ ...same, on_limit: "notify" }]]);
  });

  it("can put a changed limit back to the defaults", () => {
    const { onSave, change, save } = edit({ limit_minutes: 45, on_limit: "notify" });
    change("Stop after", "120");
    change("Then", "stop");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...same, limit_minutes: 120, on_limit: "stop" }]]);
  });

  it("does not save a limit out of range, and says the range", () => {
    const { change, save } = edit();
    change("Stop after", "1441");
    expect(save().disabled).toBe(true);
    expect(screen.getByRole("alert").textContent).toBe("Stop after is 1 to 1440 minutes.");
  });

  it("locks only the limit while the acting coordinator is too old for it", () => {
    const { onSave, field, change, save } = edit({}, locked);
    expect(field("Stop after").disabled).toBe(true);
    expect(field("Then").disabled).toBe(true);
    expect(screen.getByText(locked)).toBeTruthy();
    expect(field("Task").disabled).toBe(false);
    change("Task", "Bump every dep");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...same, prompt: "Bump every dep" }]]);
  });
});

describe("a schedule that changes elsewhere while its form is open", () => {
  const later = { every: "week", day: "fri", hour: 11, minute: 30 } as const;
  const theirs = { prompt: "Bump every dep", when: later, model: "sonnet" };

  it("shows the new task, repeat, time and model in fields not touched, with nothing to save", () => {
    const { field, save, again } = edit();
    again(theirs);
    expect([field("Task").value, field("Repeat").value, field("Day").value, field("Time").value]).toEqual(["Bump every dep", "week", "fri", "11:30"]);
    expect(screen.getByRole("button", { name: "Model sonnet" })).toBeTruthy();
    expect(save().disabled).toBe(true);
  });

  it.each([
    ["Task", "My task", { ...theirs, prompt: "My task" }],
    ["Repeat", "weekday", { ...theirs, when: { every: "weekday", hour: 11, minute: 30 } }],
    ["Day", "tue", { ...theirs, when: { ...later, day: "tue" } }],
    ["Time", "10:15", { ...theirs, when: { ...later, hour: 10, minute: 15 } }],
  ])("saves a typed %s over the change and keeps the rest of it", (label, value, sent) => {
    const { onSave, field, change, save, again } = edit({ when: { every: "week", day: "mon", hour: 9, minute: 0 } });
    change(label, value);
    again(theirs);
    expect(field(label).value).toBe(value);
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[sent]]);
  });

  const pick = (value: string) => {
    fireEvent.click(screen.getByRole("button", { name: /^Model / }));
    const popover = within(screen.getByTestId("model-picker-popover"));
    fireEvent.click(within(popover.getByRole("group", { name: "Models" })).getByRole("button", { name: value }));
  };

  it("saves a picked model over the change and keeps the rest of it", () => {
    const { onSave, save, again } = edit();
    pick("haiku");
    again(theirs);
    expect(screen.getByRole("button", { name: "Model haiku" })).toBeTruthy();
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...theirs, model: "haiku" }]]);
  });

  it.each([
    ["Task", "My task", "Bump the deps"],
    ["Day", "tue", "mon"],
    ["Time", "10:15", "09:00"],
  ])("takes the change in a %s that was typed in and put back", (label, value, original) => {
    const { field, change, save, again } = edit({ when: { every: "week", day: "mon", hour: 9, minute: 0 } });
    change(label, value);
    change(label, original);
    again(theirs);
    expect([field("Task").value, field("Repeat").value, field("Day").value, field("Time").value]).toEqual(["Bump every dep", "week", "fri", "11:30"]);
    expect(save().disabled).toBe(true);
  });

  it("takes the change in a repeat that was picked and put back", () => {
    const { field, change, save, again } = edit();
    change("Repeat", "weekday");
    change("Repeat", "day");
    again(theirs);
    expect(field("Repeat").value).toBe("week");
    expect(save().disabled).toBe(true);
  });

  it("takes the change in a model that was picked and put back", () => {
    const { save, again } = edit();
    pick("haiku");
    pick("opus");
    again(theirs);
    expect(screen.getByRole("button", { name: "Model sonnet" })).toBeTruthy();
    expect(save().disabled).toBe(true);
  });

  it("forgets a day picked for Every week once the repeat is put back", () => {
    const { field, change, save, again } = edit();
    change("Repeat", "week");
    change("Day", "tue");
    change("Repeat", "day");
    again(theirs);
    expect(field("Day").value).toBe("fri");
    expect(save().disabled).toBe(true);
  });

  it("keeps the day picked when the repeat goes to another and back to Every week", () => {
    const { field, change } = edit();
    change("Repeat", "week");
    change("Day", "tue");
    change("Repeat", "weekday");
    change("Repeat", "week");
    expect(field("Day").value).toBe("tue");
  });

  const weekly = { when: { every: "week", day: "mon", hour: 9, minute: 0 } } as const;
  const shown = (field: (label: string) => HTMLInputElement) => [field("Task").value, field("Repeat").value, field("Day").value, field("Time").value];

  it.each([
    ["Task", "My task", "Bump the deps"],
    ["Repeat", "weekday", "week"],
    ["Day", "tue", "mon"],
    ["Time", "10:15", "09:00"],
  ])("takes the change in a %s that is put back after it", (label, value, original) => {
    const { onSave, field, change, save, again } = edit(weekly);
    change(label, value);
    again({ ...theirs, when: label === "Repeat" ? { every: "day", hour: 11, minute: 30 } : later });
    change(label, original);
    if (label === "Repeat") expect(field("Repeat").value).toBe("day");
    else expect(shown(field)).toEqual(["Bump every dep", "week", "fri", "11:30"]);
    expect(save().disabled).toBe(true);
    fireEvent.click(save());
    expect(onSave).not.toHaveBeenCalled();
  });

  it("takes the change in a model that is put back after it", () => {
    const { save, again } = edit();
    pick("haiku");
    again(theirs);
    pick("opus");
    expect(screen.getByRole("button", { name: "Model sonnet" })).toBeTruthy();
    expect(save().disabled).toBe(true);
  });

  it("puts a field back to the value it had when first changed, through more typing and a second change", () => {
    const { onSave, change, save, again } = edit();
    change("Task", "Bump the depsx");
    again({ prompt: "Bump every dep" });
    change("Task", "Bump the depsxy");
    again({ prompt: "Bump every dep weekly" });
    change("Task", "Bump the deps");
    change("Time", "10:15");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ model: "opus", prompt: "Bump every dep weekly", when: { every: "day", hour: 10, minute: 15 } }]]);
  });

  it("saves the first task when it is typed over a change the person had typed too", () => {
    const { onSave, change, save, again } = edit();
    change("Task", "Bump every dep");
    again({ prompt: "Bump every dep" });
    change("Task", "Bump the deps");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[same]]);
  });

  it("forgets a day picked for Every week when the repeat is put back after the change", () => {
    const { field, change, save, again } = edit();
    change("Repeat", "week");
    change("Day", "tue");
    change("Repeat", "weekday");
    again(theirs);
    change("Repeat", "day");
    expect(shown(field)).toEqual(["Bump every dep", "week", "fri", "11:30"]);
    expect(save().disabled).toBe(true);
  });

  it("saves a Monday picked for a schedule that had no day", () => {
    const { onSave, field, change, save, again } = edit();
    change("Repeat", "week");
    change("Day", "tue");
    change("Day", "mon");
    again(theirs);
    expect(field("Day").value).toBe("mon");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...theirs, when: { ...later, day: "mon" } }]]);
  });

  it("keeps the day picked when another field is typed in after both made the schedule weekly", () => {
    const { onSave, change, save, again } = edit();
    change("Repeat", "week");
    change("Day", "tue");
    again(theirs);
    change("Time", "10:15");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...theirs, when: { every: "week", day: "tue", hour: 10, minute: 15 } }]]);
  });

  it("takes the next change in a task typed the same as the saved one after someone else's save", () => {
    const { field, change, save, again } = edit();
    change("Task", "My task");
    again({ prompt: "Bump every dep" });
    change("Task", "Bump every dep");
    again({ prompt: "Bump every dep weekly" });
    expect(field("Task").value).toBe("Bump every dep weekly");
    expect(save().disabled).toBe(true);
  });

  it("keeps the day picked when a weekly schedule goes to another repeat and back", () => {
    const { onSave, field, change, save } = edit(weekly);
    change("Day", "tue");
    change("Repeat", "weekday");
    change("Repeat", "week");
    expect(field("Day").value).toBe("tue");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...same, when: { ...weekly.when, day: "tue" } }]]);
  });

  it("starts on Monday when Every week is picked for a schedule that had no day", () => {
    const { onSave, field, change, save } = edit();
    change("Repeat", "week");
    expect(field("Day").value).toBe("mon");
    fireEvent.click(save());
    expect(onSave.mock.calls).toEqual([[{ ...same, when: weekly.when }]]);
  });
});
