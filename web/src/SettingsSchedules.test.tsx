import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Schedule } from "./api";
import { emptyState } from "./fleet";
import { SettingsSchedules } from "./SettingsSchedules";
import { settings } from "./test-fixtures";
import { json, mockFetch, pageProps, renderApp } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

/** 2026-12-01 09:00 and 2026-11-30 09:00 in Brisbane, which keeps UTC+10 all year. */
const TUE_9AM = Date.UTC(2026, 10, 30, 23, 0);
const MON_9AM = Date.UTC(2026, 10, 29, 23, 0);

const base: Schedule = {
  id: "s1",
  project: "p1",
  base: "",
  name: "nightly-deps",
  model: "opus",
  prompt: "Bump the deps\nand run the tests",
  when: { every: "weekday", hour: 9, minute: 0 },
  zone: "Australia/Brisbane",
  paused: false,
  armed: 0,
  fired: null,
};
type Entry = Schedule & { next: number | null };
const active: Entry = { ...base, fired: MON_9AM, next: TUE_9AM };
const paused: Entry = { ...base, id: "s2", name: "weekly-triage", prompt: "Triage the new issues", when: { every: "week", day: "mon", hour: 8, minute: 30 }, paused: true, next: null };
const orphan: Entry = { ...base, id: "s3", name: "summary", project: "gone", prompt: "Summarise the week", when: { every: "day", hour: 18, minute: 0 }, zone: "UTC", fired: MON_9AM, next: null };

const pausedOrphan: Entry = { ...orphan, id: "s4", name: "digest", prompt: "Send the digest", paused: true, fired: null };

const noContent = () => new Response(null, { status: 204 });
const listed = (...schedules: Entry[]) => json(200, { schedules });

/** The page over settings holding project p1, `demo`; "Settings change" stands in for `/api/events` sending settings with a new seq. */
function Harness() {
  const [seq, setSeq] = useState(1);
  const state = { ...emptyState, synced: true, settings: settings({ seq }) };
  return (
    <>
      <button type="button" onClick={() => setSeq((s) => s + 1)}>
        Settings change
      </button>
      <SettingsSchedules {...pageProps({ state })} />
    </>
  );
}

const row = (name: string) => screen.getByRole("listitem", { name });

/** An answer the test gives when it chooses, so a request stays in flight until then. */
function held() {
  let release: (answer: Response) => void = () => {};
  const answer = new Promise<Response>((resolve) => (release = resolve));
  return { answer: answer as unknown as Response, release };
}

describe("SettingsSchedules", () => {
  it("lists each schedule in the order the API gives, with its project, its time in words and zone, its next run and when it last fired", async () => {
    const calls = mockFetch(listed(paused, active, orphan));
    await renderApp(<Harness />);

    const rows = await screen.findAllByRole("listitem");
    expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual(["Triage the new issues", "Bump the deps", "Summarise the week"]);
    expect(calls).toEqual([{ url: "/api/schedules", method: "GET", body: undefined }]);

    const on = row("Bump the deps");
    expect(on.textContent).toContain("demo");
    expect(on.textContent).toContain("Weekdays at 09:00 · Australia/Brisbane");
    // The row shows what the issue lists, and no more: the project, then the schedule in words with its zone.
    expect(on.querySelectorAll("p")[1].textContent).toBe("demo · Weekdays at 09:00 · Australia/Brisbane");
    expect(on.textContent).toContain("Next run Tue 1 Dec, 09:00");
    expect(on.textContent).toContain("Last fired Mon 30 Nov, 09:00");
    expect(on.textContent).not.toContain("and run the tests");
    expect(within(on).getByRole("button", { name: /^Pause / })).toBeDefined();
    expect(within(on).queryByRole("button", { name: /^Resume / })).toBeNull();
    expect(within(on).getByRole("button", { name: /^Remove / })).toBeDefined();

    const off = row("Triage the new issues");
    expect(off.textContent).toContain("Every week on Mon at 08:30 · Australia/Brisbane");
    expect(off.textContent).toContain("Paused");
    expect(off.textContent).not.toContain("Next run");
    expect(off.textContent).toContain("Never fired");
    expect(within(off).getByRole("button", { name: /^Resume / })).toBeDefined();
    expect(within(off).queryByRole("button", { name: /^Pause / })).toBeNull();

    const gone = row("Summarise the week");
    expect(gone.textContent).toContain("project removed");
    expect(gone.textContent).toContain("Every day at 18:00 · UTC");
    expect(gone.textContent).toContain("—");
    expect(gone.textContent).not.toContain("Next run");
    expect(gone.textContent).toContain("Last fired Sun 29 Nov, 23:00");
    expect(within(gone).queryByRole("button", { name: /^Pause / })).toBeNull();
    expect(within(gone).queryByRole("button", { name: /^Resume / })).toBeNull();
    expect(within(gone).getByRole("button", { name: /^Remove / })).toBeDefined();
  });

  it("names the schedule on each row's buttons, so a screen reader says which one they act on", async () => {
    mockFetch(listed(paused, active, orphan));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label") ?? b.textContent)).toEqual([
      "Settings change",
      "Resume Triage the new issues",
      "Remove Triage the new issues",
      "Pause Bump the deps",
      "Remove Bump the deps",
      "Remove Summarise the week",
    ]);
  });

  it("shows a schedule that runs but has no next run (its zone did not load) as not running", async () => {
    mockFetch(listed({ ...active, next: null }));
    await renderApp(<Harness />);
    const waiting = await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(waiting.querySelectorAll("p")[2].textContent).toBe("— · Last fired Mon 30 Nov, 09:00");
    expect(within(waiting).getByRole("button", { name: "Pause Bump the deps" })).toBeDefined();
  });

  it("says how to add one when there are none", async () => {
    mockFetch(listed());
    await renderApp(<Harness />);
    expect(await screen.findByText("No schedules. Choose Repeat in New task to add one.")).toBeDefined();
    expect(screen.queryAllByRole("listitem")).toEqual([]);
  });

  it("reads the list again whenever the settings change", async () => {
    const calls = mockFetch(listed(active), listed(active, paused));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Bump the deps" });

    fireEvent.click(screen.getByRole("button", { name: "Settings change" }));
    await screen.findByRole("listitem", { name: "Triage the new issues" });
    expect(calls.map((c) => c.url)).toEqual(["/api/schedules", "/api/schedules"]);
  });

  it("pauses a schedule, then shows it paused", async () => {
    const calls = mockFetch(listed(active), noContent(), listed({ ...active, paused: true, next: null }));
    await renderApp(<Harness />);
    fireEvent.click(within(await screen.findByRole("listitem", { name: "Bump the deps" })).getByRole("button", { name: /^Pause / }));

    await waitFor(() => expect(within(row("Bump the deps")).getByRole("button", { name: /^Resume / })).toBeDefined());
    expect(row("Bump the deps").textContent).toContain("Paused");
    expect(calls[1]).toEqual({ url: "/api/schedules/s1/pause", method: "POST", body: { paused: true } });
  });

  it("resumes a paused schedule", async () => {
    const calls = mockFetch(listed(paused), noContent(), listed({ ...paused, paused: false, next: TUE_9AM }));
    await renderApp(<Harness />);
    fireEvent.click(within(await screen.findByRole("listitem", { name: "Triage the new issues" })).getByRole("button", { name: /^Resume / }));

    await waitFor(() => expect(row("Triage the new issues").textContent).toContain("Next run Tue 1 Dec, 09:00"));
    expect(calls[1]).toEqual({ url: "/api/schedules/s2/pause", method: "POST", body: { paused: false } });
  });

  it("says why a pause was refused, on its row", async () => {
    mockFetch(listed(active, paused), json(409, { error: "the coordinator is busy" }));
    await renderApp(<Harness />);
    fireEvent.click(within(await screen.findByRole("listitem", { name: "Bump the deps" })).getByRole("button", { name: /^Pause / }));

    expect((await within(row("Bump the deps")).findByRole("alert")).textContent).toBe("the coordinator is busy");
    expect(within(row("Triage the new issues")).queryByRole("alert")).toBeNull();
  });

  it("removes a schedule only once the remove is confirmed, and Cancel sends nothing", async () => {
    const calls = mockFetch(listed(active, paused), noContent(), listed(paused));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });

    fireEvent.click(within(on).getByRole("button", { name: /^Remove / }));
    expect(calls).toHaveLength(1);
    fireEvent.click(within(on).getByRole("button", { name: "Cancel" }));
    expect(within(on).queryByRole("button", { name: "Remove schedule" })).toBeNull();

    fireEvent.click(within(on).getByRole("button", { name: /^Remove / }));
    fireEvent.click(within(on).getByRole("button", { name: "Remove schedule" }));
    await waitFor(() => expect(screen.queryByRole("listitem", { name: "Bump the deps" })).toBeNull());
    expect(calls[1]).toEqual({ url: "/api/schedules/s1/remove", method: "POST", body: undefined });
    expect(screen.getByRole("listitem", { name: "Triage the new issues" })).toBeDefined();
  });

  it("removes an orphaned schedule too", async () => {
    const calls = mockFetch(listed(orphan), noContent(), listed());
    await renderApp(<Harness />);
    const gone = await screen.findByRole("listitem", { name: "Summarise the week" });
    fireEvent.click(within(gone).getByRole("button", { name: /^Remove / }));
    fireEvent.click(within(gone).getByRole("button", { name: "Remove schedule" }));

    expect(await screen.findByText("No schedules. Choose Repeat in New task to add one.")).toBeDefined();
    expect(calls[1]).toEqual({ url: "/api/schedules/s3/remove", method: "POST", body: undefined });
  });

  it("says why the list could not be read", async () => {
    mockFetch(json(500, { error: "store unreadable" }));
    await renderApp(<Harness />);
    expect((await screen.findByRole("alert")).textContent).toContain("store unreadable");
  });

  it("shows a paused schedule whose project was removed as not running, not as paused", async () => {
    mockFetch(listed(pausedOrphan));
    await renderApp(<Harness />);
    const gone = await screen.findByRole("listitem", { name: "Send the digest" });
    expect(gone.textContent).toContain("project removed");
    expect(gone.textContent).toContain("—");
    expect(gone.textContent).not.toContain("Paused");
    expect(within(gone).queryByRole("button", { name: /^Resume / })).toBeNull();
  });

  it("says why a remove was refused, on its row, and keeps the row", async () => {
    mockFetch(listed(active, paused), json(409, { error: "not held" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(within(on).getByRole("button", { name: /^Remove / }));
    fireEvent.click(within(on).getByRole("button", { name: "Remove schedule" }));

    expect((await within(row("Bump the deps")).findByRole("alert")).textContent).toBe("not held");
    expect(within(row("Triage the new issues")).queryByRole("alert")).toBeNull();
  });

  it("keeps a remove in flight on one row sent once, while another row is paused", async () => {
    const remove = held();
    const resumed: Entry = { ...paused, paused: false, next: TUE_9AM };
    const calls = mockFetch(listed(active, paused), remove.answer, noContent(), listed(active, resumed), listed(resumed));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(within(on).getByRole("button", { name: /^Remove / }));
    fireEvent.click(within(on).getByRole("button", { name: "Remove schedule" }));
    await waitFor(() => expect(calls).toHaveLength(2));

    fireEvent.click(within(row("Triage the new issues")).getByRole("button", { name: /^Resume / }));
    await waitFor(() => expect(calls.some((c) => c.url === "/api/schedules/s2/pause")).toBe(true));
    expect((within(row("Bump the deps")).getByRole("button", { name: "Remove schedule" }) as HTMLButtonElement).disabled).toBe(true);
    remove.release(noContent());
    await waitFor(() => expect(screen.queryByRole("listitem", { name: "Bump the deps" })).toBeNull());
    expect(calls.filter((c) => c.url === "/api/schedules/s1/remove")).toHaveLength(1);
  });
});
