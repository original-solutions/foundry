import { fireEvent, render, screen } from "@testing-library/react";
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
});
