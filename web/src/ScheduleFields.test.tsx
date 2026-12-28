import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { createRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ScheduleFields, type ScheduleHandle } from "./ScheduleFields";
import { mockFetch, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

describe("ScheduleFields", () => {
  it("fixes Repeat, Day and Time while its schedule is being sent, even when the composer is not yet busy", async () => {
    const calls = mockFetch(new Promise<Response>(() => {}) as unknown as Response);
    const ref = createRef<ScheduleHandle>();
    await renderApp(
      <ScheduleFields ref={ref} project={{ id: "p1", name: "demo", repo: "/tmp/demo.git" }} base="" name="nightly" model="opus" prompt="Bump the deps" busy={false} onRepeat={() => {}} onState={() => {}} />,
    );
    fireEvent.change(await screen.findByLabelText("Repeat"), { target: { value: "week" } });
    for (const label of ["Repeat", "Day", "Time"]) expect((screen.getByLabelText(label) as HTMLInputElement).disabled, label).toBe(false);

    act(() => ref.current?.send());
    await waitFor(() => expect(calls).toHaveLength(1));
    for (const label of ["Repeat", "Day", "Time"]) expect((screen.getByLabelText(label) as HTMLInputElement).disabled, label).toBe(true);
  });

  it("sends the effort with the schedule, and none when it has none", async () => {
    for (const [effort, sent] of [
      ["low", { effort: "low" }],
      [undefined, {}],
    ] as const) {
      const calls = mockFetch(new Promise<Response>(() => {}) as unknown as Response);
      const ref = createRef<ScheduleHandle>();
      const view = await renderApp(
        <ScheduleFields ref={ref} project={{ id: "p1", name: "demo", repo: "/tmp/demo.git" }} base="" name="nightly" model="opus" effort={effort} prompt="Bump the deps" busy={false} onRepeat={() => {}} onState={() => {}} />,
      );
      fireEvent.change(await screen.findByLabelText("Repeat"), { target: { value: "day" } });
      act(() => ref.current?.send());
      await waitFor(() => expect(calls).toHaveLength(1));
      expect(calls[0].url).toBe("/api/schedules");
      expect(calls[0].body).toEqual({ project: "p1", base: "", name: "nightly", model: "opus", prompt: "Bump the deps", when: { every: "day", hour: 9, minute: 0 }, zone: expect.any(String), ...sent });
      view.unmount();
      vi.unstubAllGlobals();
    }
  });
});

describe("unattended work", () => {
  async function repeating() {
    const calls = mockFetch(new Promise<Response>(() => {}) as unknown as Response);
    const ref = createRef<ScheduleHandle>();
    const onState = vi.fn();
    await renderApp(
      <ScheduleFields ref={ref} project={{ id: "p1", name: "demo", repo: "/tmp/demo.git" }} base="" name="nightly" model="opus" prompt="Bump the deps" busy={false} onRepeat={() => {}} onState={onState} />,
    );
    const repeat = await screen.findByLabelText("Repeat");
    const change = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
    return { calls, ref, repeat, change, state: () => onState.mock.lastCall?.[0] };
  }

  it("asks for the limit only while repeating, starting at 120 minutes and End it", async () => {
    const { repeat } = await repeating();
    expect(screen.queryByLabelText("Stop after")).toBeNull();
    expect(screen.queryByLabelText("Then")).toBeNull();
    fireEvent.change(repeat, { target: { value: "day" } });
    expect((screen.getByLabelText("Stop after") as HTMLInputElement).value).toBe("120");
    const then = screen.getByLabelText("Then") as HTMLSelectElement;
    expect(then.value).toBe("stop");
    expect([...then.options].map((o) => [o.value, o.text])).toEqual([
      ["stop", "End it"],
      ["notify", "Only tell me"],
    ]);
  });

  it("says that a run does not ask and has no sandbox, only while repeating", async () => {
    const { repeat } = await repeating();
    const notice = "A run does not ask before it edits a file or runs a command, and it has no sandbox.";
    expect(screen.queryByText(notice)).toBeNull();
    fireEvent.change(repeat, { target: { value: "day" } });
    expect(screen.getByText(notice)).toBeDefined();
  });

  it("sends the limit and what happens at it once they differ from the defaults", async () => {
    const { calls, ref, repeat, change } = await repeating();
    fireEvent.change(repeat, { target: { value: "day" } });
    change("Stop after", "30");
    change("Then", "notify");
    act(() => ref.current?.send());
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0].body).toMatchObject({ limit_minutes: 30, on_limit: "notify" });
    for (const label of ["Stop after", "Then"]) expect((screen.getByLabelText(label) as HTMLInputElement).disabled, label).toBe(true);
  });

  it("has nothing to send while the limit is out of range, and says the range", async () => {
    const { calls, ref, repeat, change, state } = await repeating();
    fireEvent.change(repeat, { target: { value: "day" } });
    for (const wrong of ["0", "1441", "1.5", "", "-5"]) {
      change("Stop after", wrong);
      expect(screen.getByRole("alert").textContent, wrong).toBe("Stop after is 1 to 1440 minutes.");
      expect(state(), wrong).toMatchObject({ sending: undefined, limitOff: "Stop after is 1 to 1440 minutes." });
    }
    act(() => ref.current?.send());
    expect(calls).toEqual([]);
    change("Stop after", "1440");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(state().sending).toMatchObject({ limit_minutes: 1440 });
    expect(state().limitOff).toBeUndefined();
  });
});
