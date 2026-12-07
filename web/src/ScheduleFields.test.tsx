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
});
