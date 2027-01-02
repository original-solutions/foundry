import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from "vitest";
import type { Project, Schedule, When } from "./api";
import { emptyState, type MachineView } from "./fleet";
import { AWAY_SINCE, MIN_PROTOCOL } from "./generated/limits";
import type { ScheduleSlot, SlotEvent } from "./generated/rest";
import type { AccountSettings, Capabilities, TrailEvent } from "./generated/wire";
import { SettingsSchedules } from "./SettingsSchedules";
import { settings } from "./test-fixtures";
import { fakeDaemon, json, mockFetch, pageProps, renderApp, type Call } from "./test-utils";

const TODAY = Date.UTC(2026, 10, 30, 4, 20);

beforeEach(() => {
  vi.stubEnv("TZ", "Australia/Brisbane");
  vi.useFakeTimers({ now: TODAY, toFake: ["Date"] });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllEnvs();
  vi.unstubAllGlobals();
});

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

function Harness({
  machines = [],
  onSchedule,
  accounts,
  capabilities = {},
  protocols,
  projects,
}: {
  machines?: MachineView[];
  onSchedule?: (when: When) => void;
  accounts?: AccountSettings;
  capabilities?: Record<string, Capabilities>;
  protocols?: Record<string, number>;
  projects?: Project[];
}) {
  const [seq, setSeq] = useState(1);
  const state = { ...emptyState, synced: true, settings: settings({ seq, ...(accounts ? { accounts } : {}), ...(projects ? { projects } : {}) }), capabilities, ...(protocols ? { protocols } : {}) };
  return (
    <>
      <button type="button" onClick={() => setSeq((s) => s + 1)}>
        Settings change
      </button>
      <SettingsSchedules {...pageProps({ state, machines, onSchedule })} />
    </>
  );
}

const row = (name: string) => screen.getByRole("listitem", { name });
const line = (on: HTMLElement) => on.querySelectorAll("p")[2].textContent;
const openWeek = async () => fireEvent.click(await screen.findByRole("button", { name: "The week" }));
const openMenu = (on: HTMLElement) => fireEvent.keyDown(within(on).getByRole("button", { name: /^More actions for / }), { key: "Enter" });

async function choose(on: HTMLElement, item: string) {
  openMenu(on);
  fireEvent.click(await screen.findByRole("menuitem", { name: item }));
}

async function menuOf(on: HTMLElement): Promise<Record<string, boolean>> {
  openMenu(on);
  const items = await screen.findAllByRole("menuitem");
  const enabled = Object.fromEntries(items.map((item) => [item.textContent, item.getAttribute("aria-disabled") !== "true"]));
  fireEvent.keyDown(items[0], { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  return enabled;
}

function held() {
  let release: (answer: Response) => void = () => {};
  const answer = new Promise<Response>((resolve) => (release = resolve));
  return { answer: answer as unknown as Response, release };
}

describe("SettingsSchedules", () => {
  it("lists each schedule in the order the API gives, with its project, its time, its zone when it is not the browser's, its next run and when it last fired", async () => {
    const calls = mockFetch(listed(paused, active, orphan));
    await renderApp(<Harness />);

    const rows = await screen.findAllByRole("listitem");
    expect(rows.map((r) => r.getAttribute("aria-label"))).toEqual(["Triage the new issues", "Bump the deps", "Summarise the week"]);
    expect(calls).toEqual([{ url: "/api/schedules", method: "GET", body: undefined }]);

    const on = row("Bump the deps");
    expect(on.querySelectorAll("p")[0].textContent).toBe("demo");
    expect(on.querySelectorAll("p")[1].textContent).toBe("09:00");
    expect(line(on)).toBe("fired today 09:00 · next Tue 1 Dec 09:00 · opus · 120 min, then end");
    expect(within(on).getByRole("switch", { checked: true })).toBeDefined();
    expect(await menuOf(on)).toEqual({ Edit: true, History: true, Remove: true });

    const off = row("Triage the new issues");
    expect(off.querySelectorAll("p")[1].textContent).toBe("08:30");
    expect(line(off)).toBe("never fired · paused · opus · 120 min, then end");
    expect(within(off).getByRole("switch", { checked: false })).toBeDefined();

    const gone = row("Summarise the week");
    expect(gone.querySelectorAll("p")[0].textContent).toBe("project removed");
    expect(gone.querySelectorAll("p")[1].textContent).toBe("18:00");
    expect(line(gone)).toBe("fired Sun 29 Nov 23:00 · — · UTC · opus · 120 min, then end");
    expect(within(gone).queryByRole("switch")).toBeNull();
    expect(within(gone).queryByRole("button", { name: /^Run now / })).toBeNull();
    expect(await menuOf(gone)).toEqual({ History: true, Remove: true });
  });

  it("names the schedule on each row's buttons, so a screen reader says which one they act on", async () => {
    mockFetch(listed(paused, active, orphan));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label") ?? b.textContent)).toEqual([
      "Settings change",
      "The week →",
      "Run now Triage the new issues",
      "More actions for Triage the new issues",
      "Run now Bump the deps",
      "More actions for Bump the deps",
      "More actions for Summarise the week",
    ]);
  });

  it("shows a schedule that runs but has no next run (its zone did not load) as not running", async () => {
    mockFetch(listed({ ...active, next: null }));
    await renderApp(<Harness />);
    const waiting = await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(line(waiting)).toBe("fired today 09:00 · — · opus · 120 min, then end");
    expect(within(waiting).getByRole("switch")).toBeDefined();
  });

  it("says below the schedules that a run does not ask and has no sandbox", async () => {
    mockFetch(listed(active));
    await renderApp(<Harness />);
    expect(await screen.findByText("A run does not ask before it edits a file or runs a command, and it has no sandbox.")).toBeDefined();
  });

  it("says how to add one when there are none", async () => {
    mockFetch(listed());
    await renderApp(<Harness />);
    expect(await screen.findByText("No schedules. Choose Repeat in New task to add one.")).toBeDefined();
    expect(screen.queryByText(/has no sandbox/)).toBeNull();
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
    fireEvent.click(within(await screen.findByRole("listitem", { name: "Bump the deps" })).getByRole("switch"));

    await waitFor(() => expect(within(row("Bump the deps")).getByRole("switch", { checked: false })).toBeDefined());
    expect(line(row("Bump the deps"))).toContain(" · paused · ");
    expect(calls[1]).toEqual({ url: "/api/schedules/s1/pause", method: "POST", body: { paused: true } });
  });

  it("resumes a paused schedule", async () => {
    const calls = mockFetch(listed(paused), noContent(), listed({ ...paused, paused: false, next: TUE_9AM }));
    await renderApp(<Harness />);
    fireEvent.click(within(await screen.findByRole("listitem", { name: "Triage the new issues" })).getByRole("switch"));

    await waitFor(() => expect(row("Triage the new issues").textContent).toContain("next Tue 1 Dec 09:00"));
    expect(calls[1]).toEqual({ url: "/api/schedules/s2/pause", method: "POST", body: { paused: false } });
  });

  it("says why a pause was refused, on its row", async () => {
    mockFetch(listed(active, paused), json(409, { error: "the coordinator is busy" }));
    await renderApp(<Harness />);
    fireEvent.click(within(await screen.findByRole("listitem", { name: "Bump the deps" })).getByRole("switch"));

    expect((await within(row("Bump the deps")).findByRole("alert")).textContent).toBe("the coordinator is busy");
    expect(within(row("Triage the new issues")).queryByRole("alert")).toBeNull();
  });

  it("removes a schedule only once the remove is confirmed, and Cancel sends nothing", async () => {
    const calls = mockFetch(listed(active, paused), noContent(), listed(paused));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });

    await choose(on, "Remove");
    expect(calls).toHaveLength(1);
    fireEvent.click(within(on).getByRole("button", { name: "Cancel" }));
    expect(within(on).queryByRole("button", { name: "Remove schedule" })).toBeNull();

    await choose(on, "Remove");
    fireEvent.click(within(on).getByRole("button", { name: "Remove schedule" }));
    await waitFor(() => expect(screen.queryByRole("listitem", { name: "Bump the deps" })).toBeNull());
    expect(calls[1]).toEqual({ url: "/api/schedules/s1/remove", method: "POST", body: undefined });
    expect(screen.getByRole("listitem", { name: "Triage the new issues" })).toBeDefined();
  });

  it("removes an orphaned schedule too", async () => {
    const calls = mockFetch(listed(orphan), noContent(), listed());
    await renderApp(<Harness />);
    const gone = await screen.findByRole("listitem", { name: "Summarise the week" });
    await choose(gone, "Remove");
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
    expect(gone.textContent).not.toContain("paused");
    expect(within(gone).queryByRole("switch")).toBeNull();
  });

  it("says why a remove was refused, on its row, and keeps the row", async () => {
    mockFetch(listed(active, paused), json(409, { error: "not held" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    await choose(on, "Remove");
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
    await choose(on, "Remove");
    fireEvent.click(within(on).getByRole("button", { name: "Remove schedule" }));
    await waitFor(() => expect(calls).toHaveLength(2));

    fireEvent.click(within(row("Triage the new issues")).getByRole("switch"));
    await waitFor(() => expect(calls.some((c) => c.url === "/api/schedules/s2/pause")).toBe(true));
    expect((within(row("Bump the deps")).getByRole("button", { name: "Remove schedule" }) as HTMLButtonElement).disabled).toBe(true);
    remove.release(noContent());
    await waitFor(() => expect(screen.queryByRole("listitem", { name: "Bump the deps" })).toBeNull());
    expect(calls.filter((c) => c.url === "/api/schedules/s1/remove")).toHaveLength(1);
  });
});

describe("SettingsSchedules today", () => {
  const today = () => screen.getByRole("region", { name: /^Today · / });
  const marks = () =>
    within(today())
      .queryAllByRole("img")
      .map((m) => `${m.getAttribute("aria-label")} [${m.getAttribute("data-state")}]`);
  const daily = (id: string, hour: number, over: Partial<Entry> = {}): Entry => ({ ...base, id, prompt: `Task ${id}`, when: { every: "day", hour, minute: 0 }, next: Date.UTC(2026, 11, 1, hour - 10), ...over });

  it("heads the page with the browser's date and zone, a mark for each run time today, the time now and the next run with how long until it", async () => {
    mockFetch(listed(daily("a", 9, { fired: MON_9AM }), daily("b", 12), daily("c", 18, { next: Date.UTC(2026, 10, 30, 8) })));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Task a" });
    expect(within(today()).getByRole("heading").textContent).toBe("Today · Mon 30 Nov · Australia/Brisbane");
    expect(marks()).toEqual(["09:00 demo, fired [fired]", "12:00 demo, not fired [missed]", "18:00 demo, due [due]"]);
    expect(within(today()).getByText("now 14:20")).toBeDefined();
    expect(within(today()).getByText("✓ 09:00")).toBeDefined();
    expect(within(today()).getByText("next: demo today 18:00 · in 3h 40m")).toBeDefined();
  });

  it("moves the time and the wait on as time passes, with no reload", async () => {
    vi.useFakeTimers({ now: TODAY, toFake: ["Date", "setInterval", "clearInterval"] });
    mockFetch(listed(daily("c", 18, { next: Date.UTC(2026, 10, 30, 8) })));
    await renderApp(<Harness />);
    await screen.findByText("now 14:20");
    act(() => void vi.advanceTimersByTime(2 * 60_000));
    expect(within(today()).getByText("now 14:22")).toBeDefined();
    expect(within(today()).getByText("next: demo today 18:00 · in 3h 38m")).toBeDefined();
  });

  it("shows the line with no mark, and the next run, on a day with no run", async () => {
    mockFetch(listed({ ...paused, paused: false, when: { every: "week", day: "fri", hour: 8, minute: 30 }, next: Date.UTC(2026, 11, 3, 22, 30) }));
    await renderApp(<Harness />);
    await screen.findByText("now 14:20");
    expect(marks()).toEqual([]);
    expect(within(today()).getByText("next: demo Fri 08:30 · in 3d 18h")).toBeDefined();
  });

  it("says no run is due when every schedule is paused, and shows no Today card with no schedules", async () => {
    mockFetch(listed(paused), listed());
    await renderApp(<Harness />);
    expect(await screen.findByText("no run due")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Settings change" }));
    await screen.findByText("No schedules. Choose Repeat in New task to add one.");
    expect(screen.queryByRole("region", { name: /^Today · / })).toBeNull();
  });

  it("stands a schedule of another zone at the browser's time for it, and shows its own zone in its row", async () => {
    mockFetch(listed(daily("u", 10, { zone: "UTC", next: Date.UTC(2026, 10, 30, 10) })));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Task u" });
    expect(marks()).toEqual(["20:00 demo, due [due]"]);
    expect(on.querySelectorAll("p")[1].textContent).toBe("10:00");
    expect(line(on)).toContain("UTC · ");
  });

  it("takes a schedule's mark off the rest of today once its switch is off", async () => {
    const due = daily("c", 18, { next: Date.UTC(2026, 10, 30, 8) });
    const calls = mockFetch(listed(due), noContent(), listed({ ...due, paused: true, next: null }));
    await renderApp(<Harness />);
    fireEvent.click(await screen.findByRole("switch", { name: "Schedule Task c" }));
    await waitFor(() => expect(marks()).toEqual([]));
    expect(calls[1]).toMatchObject({ url: "/api/schedules/c/pause", method: "POST" });
  });
});

describe("SettingsSchedules groups", () => {
  const two: Project[] = [
    { id: "p1", name: "demo", repo: "/tmp/demo.git" },
    { id: "p2", name: "mypick", repo: "/tmp/mypick.git" },
  ];
  const shared = [active, { ...active, id: "s9", project: "p2" }];

  it("puts schedules with one task and one repeat under one head that says the repeat and how many projects, and any other alone in its own", async () => {
    mockFetch(listed(active, paused, { ...active, id: "s9", project: "p2" }, { ...active, id: "s8", when: { every: "day", hour: 9, minute: 0 } }));
    await renderApp(<Harness projects={two} />);
    const first = (await screen.findAllByRole("region", { name: "Bump the deps" }))[0];
    expect(within(first).getAllByRole("listitem").map((r) => r.querySelector("p")!.textContent)).toEqual(["demo", "mypick"]);
    expect(first.querySelector("header p")!.textContent).toBe("weekdays · 2 projects");
    expect(screen.getAllByRole("region").filter((r) => r.querySelector(":scope > header h3")).map((r) => r.querySelectorAll("li").length)).toEqual([2, 1, 1]);
  });

  it("names each row of a group by its project, so its switch and menu can be told apart", async () => {
    mockFetch(listed(...shared));
    await renderApp(<Harness projects={two} />);
    const switches = await screen.findAllByRole("switch");
    const names = screen.getAllByRole("listitem").map((r) => r.getAttribute("aria-label"));
    expect(names).toEqual(["Bump the deps · demo · Weekdays at 09:00", "Bump the deps · mypick · Weekdays at 09:00"]);
    expect(switches[0].getAttribute("aria-label")).toBe(`Schedule ${names[0]}`);
  });

  it("pauses once on Enter at the switch", async () => {
    const calls = mockFetch(listed(active), noContent(), listed({ ...active, paused: true, next: null }));
    await renderApp(<Harness />);
    fireEvent.keyDown(await screen.findByRole("switch"), { key: "Enter" });
    await waitFor(() => expect(screen.getByRole("switch", { checked: false })).toBeDefined());
    expect(calls.filter((c) => c.method === "POST")).toEqual([{ url: "/api/schedules/s1/pause", method: "POST", body: { paused: true } }]);
  });

  it("links the two pages new sessions read their defaults from, and has no Run history", async () => {
    mockFetch(listed(active));
    await renderApp(<Harness />);
    expect((await screen.findByRole("link", { name: "AI accounts" })).getAttribute("href")).toBe("/settings/accounts");
    expect(screen.getByRole("link", { name: "Skills" }).getAttribute("href")).toBe("/settings/skills");
    expect(screen.queryByText(/Run history/)).toBeNull();
  });

  it("opens the week from The week and closes it again", async () => {
    mockFetch(listed(active));
    await renderApp(<Harness />);
    const toggle = await screen.findByRole("button", { name: "The week", expanded: false });
    expect(screen.queryByRole("region", { name: "The week" })).toBeNull();
    fireEvent.click(toggle);
    expect(screen.getByRole("region", { name: "The week" })).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "The week", expanded: true }));
    expect(screen.queryByRole("region", { name: "The week" })).toBeNull();
  });
});

describe("SettingsSchedules on a phone", () => {
  beforeEach(() => void vi.stubGlobal("matchMedia", (media: string) => ({ matches: false, media, addEventListener: () => {}, removeEventListener: () => {} })));

  it("says the day, how many tasks are scheduled and what is next up", async () => {
    mockFetch(listed(active, paused));
    await renderApp(<Harness onSchedule={() => {}} />);
    const card = await screen.findByRole("region", { name: "Today · Mon 30 Nov, 14:20 · Australia/Brisbane" });
    expect([...card.querySelectorAll("p")].map((p) => p.textContent)).toEqual(["2 scheduled tasks", "in 18h 40m", "Next up · demo tomorrow at 09:00"]);
    expect(within(card).getAllByRole("img")).toHaveLength(1);
    expect(screen.getByRole("button", { name: "The week" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Add schedule" })).toBeDefined();
  });

  it("keeps a lone schedule's switch, Run now and history in reach, and its zone in its row", async () => {
    mockFetch(listed({ ...active, zone: "UTC" }), json(200, { slots: [] }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(within(on).getByRole("switch")).toBeDefined();
    expect(within(on).getByRole("button", { name: /^Run now / })).toBeDefined();
    expect(on.querySelectorAll("p")[1].textContent).toBe("Weekdays · View history · UTC");
    fireEvent.click(within(on).getByRole("button", { name: "View history" }));
    expect(await within(on).findByText("No runs yet.")).toBeDefined();
    expect(within(on).getByRole("button", { name: "Hide history" })).toBeDefined();
  });

  it("opens a row of a group of several to its switch, Run now and menu, and closes it again", async () => {
    mockFetch(listed(active, { ...active, id: "s9", paused: true, next: null }));
    await renderApp(<Harness />);
    const on = within(await screen.findByRole("region", { name: "Bump the deps" })).getAllByRole("listitem")[1];
    expect(on.querySelectorAll("p")[1].textContent).toContain("paused");
    expect(within(on).queryByRole("switch")).toBeNull();
    const opener = within(on).getByRole("button", { expanded: false });
    fireEvent.click(opener);
    expect(within(on).getByRole("switch", { checked: false })).toBeDefined();
    expect(await menuOf(on)).toEqual({ Edit: true, History: true, Remove: true });
    fireEvent.click(opener);
    expect(within(on).queryByRole("switch")).toBeNull();
  });

  const places = [
    { place: "a lone row", others: [], open: () => {} },
    { place: "an opened row of a group", others: [{ ...active, id: "s9", when: { ...active.when, hour: 10 } }], open: (on: HTMLElement) => void fireEvent.click(within(on).getByRole("button", { expanded: false })) },
  ];
  const opened = async (open: (on: HTMLElement) => void) => {
    const on = within(await screen.findByRole("region", { name: "Bump the deps" })).getAllByRole("listitem")[0];
    open(on);
    return on;
  };

  it.each(places)("asks before it removes $place, and Cancel brings its controls back", async ({ others, open }) => {
    const calls = mockFetch(listed(active, ...others), noContent(), listed(...others));
    await renderApp(<Harness />);
    const on = await opened(open);
    await choose(on, "Remove");
    expect(within(on).queryByRole("switch")).toBeNull();
    fireEvent.click(within(on).getByRole("button", { name: "Cancel" }));
    expect(within(on).getByRole("switch")).toBeDefined();
    expect(within(on).getByRole("button", { name: /^Run now / })).toBeDefined();
    expect(calls).toHaveLength(1);

    await choose(on, "Remove");
    fireEvent.click(within(on).getByRole("button", { name: "Remove schedule" }));
    await waitFor(() => expect(calls[1]).toMatchObject({ url: "/api/schedules/s1/remove", method: "POST" }));
  });

  it.each(places)("opens the form of $place in place of its switch", async ({ others, open }) => {
    mockFetch(listed(active, ...others));
    await renderApp(<Harness />);
    const on = await opened(open);
    await choose(on, "Edit");
    expect(within(on).getByRole("textbox", { name: "Task" })).toBeDefined();
    expect(within(on).queryByRole("switch")).toBeNull();
  });

  it.each(places)("asks where to run $place", async ({ others, open }) => {
    mockFetch(listed(active, ...others));
    await renderApp(<Harness />);
    const on = await opened(open);
    fireEvent.click(within(on).getByRole("button", { name: /^Run now / }));
    expect(within(on).getByText("Do you want to choose the machine to run on or let Foundry choose?")).toBeDefined();
    expect(within(on).getByRole("button", { name: "Let Foundry choose" })).toBeDefined();
  });
});

describe("SettingsSchedules run now", () => {
  const NOW = Date.UTC(2026, 11, 6, 14, 5);
  const DATED = "nightly-deps-261207-0005-now";
  const question = "Do you want to choose the machine to run on or let Foundry choose?";
  const fleet = {
    me: "me",
    machines: [
      { id: "me", name: "studio", online: true },
      { id: "m2", name: "laptop", online: true },
      { id: "m3", name: "attic", online: false },
    ],
  };

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(NOW);
  });
  afterEach(() => vi.useRealTimers());

  function withFleet(...answers: Response[]): Call[] {
    const calls = mockFetch(...answers);
    const inner = fetch;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => (url === "/api/machines" ? json(200, fleet) : inner(url, init))),
    );
    return calls;
  }

  const runNow = (on: HTMLElement) => within(on).queryByRole("button", { name: /^Run now / }) as HTMLButtonElement | null;
  const scheduleCalls = (calls: Call[]) => calls.filter((c) => c.url.startsWith("/api/schedules"));

  it("shows Run now on a paused schedule, not on one whose project was removed, and hides it while a remove asks to confirm", async () => {
    mockFetch(listed(paused, active, orphan));
    await renderApp(<Harness />);
    const off = await screen.findByRole("listitem", { name: "Triage the new issues" });
    expect(within(off).getByRole("button", { name: "Run now Triage the new issues" }).textContent).toBe("Run now");
    expect(runNow(row("Summarise the week"))).toBeNull();

    const on = row("Bump the deps");
    fireEvent.click(runNow(on)!);
    expect(within(on).getByText(question)).toBeDefined();
    await choose(on, "Remove");
    expect(runNow(on)).toBeNull();
    expect(within(on).queryByText(question)).toBeNull();
    expect(within(on).getAllByRole("button", { name: "Cancel" })).toHaveLength(1);
    fireEvent.click(within(on).getByRole("button", { name: "Cancel" }));
    expect(runNow(on)).not.toBeNull();
    expect(within(on).queryByText(question)).toBeNull();
  });

  it("closes only the row's menu on Escape inside it, and keeps its open question", async () => {
    mockFetch(listed(active));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    await menuOf(on);
    expect(within(on).getByText(question)).toBeDefined();
    fireEvent.keyDown(within(on).getByRole("button", { name: "Cancel" }), { key: "Escape" });
    expect(within(on).queryByText(question)).toBeNull();
  });

  it("asks where to run, and Let Foundry choose starts one run of the schedule's task named for now in its zone, without editing the schedule", async () => {
    const calls = withFleet(listed({ ...active, base: null as unknown as string }), json(202, { request: "r1", reasons: [] }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    const times = on.querySelectorAll("p")[2].textContent;

    fireEvent.click(runNow(on)!);
    expect(within(on).getByText(question)).toBeDefined();
    expect(within(on).getByRole("button", { name: "Choose a machine" })).toBeDefined();
    expect(within(on).getByRole("button", { name: "Cancel" })).toBeDefined();
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));

    expect(await within(row("Bump the deps")).findByText("Waiting for a machine with room")).toBeDefined();
    expect(calls[1]).toEqual({
      url: "/api/workspaces",
      method: "POST",
      body: { project: "p1", base: "", name: DATED, machine: "choose", model: "opus", prompt: "Bump the deps\nand run the tests" },
    });
    expect(within(row("Bump the deps")).queryByText(question)).toBeNull();
    expect(scheduleCalls(calls)).toHaveLength(1);
    expect(row("Bump the deps").querySelectorAll("p")[2].textContent).toBe(times);
  });

  it("lists this machine and the others to choose from, with an offline one disabled", async () => {
    withFleet(listed(active));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Choose a machine" }));

    await within(on).findByRole("option", { name: "laptop" });
    const options = within(within(on).getByRole("combobox", { name: "Machine" })).getAllByRole("option") as HTMLOptionElement[];
    expect(options.map((o) => [o.textContent, o.disabled])).toEqual([
      ["this machine", false],
      ["laptop", false],
      ["attic (offline)", true],
    ]);
  });

  it("starts the run on the machine picked, then says it started", async () => {
    const calls = withFleet(listed({ ...active, base: "release" }), json(201, { id: "w1" }), json(201, { id: "sess1" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Choose a machine" }));
    await within(on).findByRole("option", { name: "laptop" });
    fireEvent.change(within(on).getByRole("combobox", { name: "Machine" }), { target: { value: "m2" } });
    fireEvent.click(within(on).getByRole("button", { name: "Run" }));

    expect(await within(row("Bump the deps")).findByText("Started")).toBeDefined();
    expect(calls.slice(1)).toEqual([
      { url: "/api/workspaces", method: "POST", body: { project: "p1", base: "release", name: DATED, machine: "m2" } },
      { url: "/api/workspaces/w1/sessions", method: "POST", body: { model: "opus", prompt: "Bump the deps\nand run the tests" } },
    ]);
    expect(within(row("Bump the deps")).queryByRole("combobox", { name: "Machine" })).toBeNull();
    expect(scheduleCalls(calls)).toHaveLength(1);
  });

  it("starts the run on this machine when this machine is picked", async () => {
    const calls = withFleet(listed(paused), json(201, { id: "w2" }), json(201, { id: "sess2" }));
    await renderApp(<Harness />);
    const off = await screen.findByRole("listitem", { name: "Triage the new issues" });
    fireEvent.click(runNow(off)!);
    fireEvent.click(within(off).getByRole("button", { name: "Choose a machine" }));
    await within(off).findByRole("option", { name: "laptop" });
    fireEvent.click(within(off).getByRole("button", { name: "Run" }));

    expect(await within(row("Triage the new issues")).findByText("Started")).toBeDefined();
    expect(calls[1]).toEqual({ url: "/api/workspaces", method: "POST", body: { project: "p1", base: "", name: "weekly-triage-261207-0005-now" } });
  });

  it("names the run on the 24-hour clock of the schedule's zone, as a fired run is named, ending in -now so it never takes a fired run's name", async () => {
    vi.setSystemTime(Date.UTC(2026, 11, 7, 10, 5));
    const calls = withFleet(listed(active), json(202, { request: "r1", reasons: [] }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));

    await within(row("Bump the deps")).findByText("Waiting for a machine with room");
    expect((calls[1].body as { name: string }).name).toBe("nightly-deps-261207-2005-now");
  });

  const running: MachineView[] = [
    {
      id: "me",
      name: "studio",
      listed: true,
      status: "online",
      sample: null,
      workspaces: [
        {
          id: "w1",
          name: "bump",
          branch: "bump",
          base: "main",
          project: "demo",
          projectId: "p1",
          sessions: [{ id: "sess1", model: "opus", name: "bump", state: "working", terminal: "term9" }],
          shells: [],
        },
      ],
    },
  ];

  it("links the started run's terminal beside Started, so the run can be opened from here", async () => {
    withFleet(listed(active), json(201, { id: "w1" }), json(201, { id: "sess1" }));
    await renderApp(<Harness machines={running} />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));
    const link = await within(row("Bump the deps")).findByRole("link", { name: "Open its session" });
    expect(link.getAttribute("href")).toBe("/terminals/term9");
  });

  it("shows no link to the started run until its session is in the fleet", async () => {
    withFleet(listed(active), json(201, { id: "w1" }), json(201, { id: "sess1" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));
    expect((await within(row("Bump the deps")).findByRole("status")).textContent).toBe("Started");
    expect(within(row("Bump the deps")).queryByRole("link", { name: "Open its session" })).toBeNull();
  });

  it("closes the run question on Escape", async () => {
    withFleet(listed(active));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.keyDown(runNow(on)!, { key: "Escape" });
    expect(within(on).queryByRole("button", { name: "Let Foundry choose" })).toBeNull();
    expect(runNow(on)).toBeDefined();
  });

  it("says what the started run was warned about after Started", async () => {
    const warning = "laptop is over its limits: load 1.5 over limit 1.0";
    withFleet(listed(active), json(201, { id: "w1", warning }), json(201, { id: "sess1" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Choose a machine" }));
    await within(on).findByRole("option", { name: "laptop" });
    fireEvent.change(within(on).getByRole("combobox", { name: "Machine" }), { target: { value: "m2" } });
    fireEvent.click(within(on).getByRole("button", { name: "Run" }));

    const said = await within(row("Bump the deps")).findByRole("status");
    expect(said.textContent).toBe(`Started. ${warning}`);
  });

  it("starts nothing for a schedule whose zone this browser does not know, and says why on its row", async () => {
    const calls = withFleet(listed({ ...active, zone: "Not/AZone" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));

    expect((await within(row("Bump the deps")).findByRole("alert")).textContent).toContain("Not/AZone");
    expect(calls).toHaveLength(1);
  });

  it("offers this machine again each time the choice opens, not the machine picked last time", async () => {
    withFleet(listed(active), json(201, { id: "w1" }), json(201, { id: "sess1" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Choose a machine" }));
    await within(on).findByRole("option", { name: "laptop" });
    fireEvent.change(within(on).getByRole("combobox", { name: "Machine" }), { target: { value: "m2" } });
    fireEvent.click(within(on).getByRole("button", { name: "Run" }));
    await within(row("Bump the deps")).findByText("Started");

    fireEvent.click(runNow(row("Bump the deps"))!);
    fireEvent.click(within(row("Bump the deps")).getByRole("button", { name: "Choose a machine" }));
    await within(row("Bump the deps")).findByRole("option", { name: "laptop" });
    expect((within(row("Bump the deps")).getByRole("combobox", { name: "Machine" }) as HTMLSelectElement).value).toBe("");
  });

  it("says on its row when the machines could not be read", async () => {
    const calls = mockFetch(listed(active, paused));
    const inner = fetch;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => (url === "/api/machines" ? json(500, { error: "the store is locked" }) : inner(url, init))),
    );
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Choose a machine" }));

    expect((await within(row("Bump the deps")).findByRole("alert")).textContent).toBe("Could not read the machines: the store is locked");
    expect(within(row("Triage the new issues")).queryByRole("alert")).toBeNull();
    fireEvent.click(within(row("Bump the deps")).getByRole("button", { name: "Cancel" }));
    expect(within(row("Bump the deps")).queryByRole("alert")).toBeNull();
    expect(calls).toHaveLength(1);
  });

  it("starts nothing on Cancel", async () => {
    const calls = withFleet(listed(active));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Cancel" }));

    expect(within(on).queryByText(question)).toBeNull();
    expect(within(on).queryByRole("button", { name: "Let Foundry choose" })).toBeNull();
    expect(calls).toHaveLength(1);
  });

  it("keeps Run now, Pause and Remove off while a start is in flight", async () => {
    const start = held();
    const calls = withFleet(listed(active), start.answer);
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));
    await waitFor(() => expect(calls).toHaveLength(2));

    expect(runNow(on)!.disabled).toBe(true);
    expect((within(on).getByRole("switch") as HTMLButtonElement).disabled).toBe(true);
    expect(await menuOf(on)).toEqual({ Edit: false, History: true, Remove: false });
    start.release(json(202, { request: "r1", reasons: [] }));
    expect(await within(row("Bump the deps")).findByText("Waiting for a machine with room")).toBeDefined();
    expect(runNow(row("Bump the deps"))!.disabled).toBe(false);
  });

  it("says why a start failed, on its row, lets it be tried again, and calls no schedule endpoint", async () => {
    const calls = withFleet(listed(active, paused), json(409, { error: `a workspace named ${DATED} exists` }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(runNow(on)!);
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));

    expect((await within(row("Bump the deps")).findByRole("alert")).textContent).toBe(`a workspace named ${DATED} exists`);
    expect(within(row("Triage the new issues")).queryByRole("alert")).toBeNull();
    expect((within(row("Bump the deps")).getByRole("button", { name: "Let Foundry choose" }) as HTMLButtonElement).disabled).toBe(false);
    expect(within(row("Bump the deps")).queryByText("Started")).toBeNull();
    expect(scheduleCalls(calls)).toEqual([{ url: "/api/schedules", method: "GET", body: undefined }]);
  });
});

describe("SettingsSchedules add", () => {
  it("opens New task set to repeat every day at 09:00 from Add schedule, with or without schedules listed", async () => {
    mockFetch(listed(), listed(active));
    const onSchedule = vi.fn();
    await renderApp(<Harness onSchedule={onSchedule} />);
    await screen.findByText("No schedules. Choose Repeat in New task to add one.");

    fireEvent.click(screen.getByRole("button", { name: "Add schedule" }));
    expect(onSchedule).toHaveBeenCalledWith({ every: "day", hour: 9, minute: 0 });

    fireEvent.click(screen.getByRole("button", { name: "Settings change" }));
    await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(screen.getByRole("button", { name: "Add schedule" })).toBeDefined();
  });
});

describe("SettingsSchedules setting access", () => {
  const PEER = "machine-2";
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const reason = `A schedule can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`;

  async function behind(coordinator: number, onSchedule = vi.fn()) {
    const calls = mockFetch(listed(active, orphan));
    const state = { ...emptyState, synced: true, settings: settings(), protocol: 33, protocols: { [PEER]: coordinator } };
    await renderApp(<SettingsSchedules {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1", onSchedule })} />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    return calls;
  }

  it("disables Pause, Edit and Remove on each row and Add schedule, says why on each row, and a click sends nothing", async () => {
    const onSchedule = vi.fn();
    const calls = await behind(MIN_PROTOCOL - 1, onSchedule);
    const on = row("Bump the deps");
    const pauseIt = within(on).getByRole("switch") as HTMLButtonElement;
    expect(pauseIt.disabled).toBe(true);
    expect(await menuOf(on)).toEqual({ Edit: false, History: true, Remove: false });
    expect((within(on).getByRole("button", { name: "Run now Bump the deps" }) as HTMLButtonElement).disabled).toBe(false);
    expect(within(on).getByText(reason)).toBeDefined();
    const gone = row("Summarise the week");
    expect(await menuOf(gone)).toEqual({ History: true, Remove: false });
    expect(within(gone).getByText(reason)).toBeDefined();
    const add = screen.getByRole("button", { name: "Add schedule" }) as HTMLButtonElement;
    expect(add.disabled).toBe(true);
    expect(screen.queryByText("Pick a spot on a day to add a schedule there.")).toBeNull();

    fireEvent.click(pauseIt);
    fireEvent.click(add);
    expect(onSchedule).not.toHaveBeenCalled();
    expect(calls.filter((c) => c.method !== "GET")).toEqual([]);
  });

  it("leaves the schedules editable when the acting coordinator speaks the schedules protocol", async () => {
    await behind(MIN_PROTOCOL);
    const on = row("Bump the deps");
    expect((within(on).getByRole("switch") as HTMLButtonElement).disabled).toBe(false);
    expect((screen.getByRole("button", { name: "Add schedule" }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByText(reason)).toBeNull();
  });

  it("turns off Save in an open Edit and Remove schedule in an open confirm once the acting coordinator turns too old, and a click sends nothing", async () => {
    let lower: () => void = () => {};
    function Shifting() {
      const [coordinator, setCoordinator] = useState(MIN_PROTOCOL);
      useEffect(() => {
        lower = () => setCoordinator(MIN_PROTOCOL - 1);
      }, []);
      const state = { ...emptyState, synced: true, settings: settings(), protocol: 33, protocols: { [PEER]: coordinator } };
      return <SettingsSchedules {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />;
    }
    const calls = mockFetch(listed(active, orphan));
    await renderApp(<Shifting />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    await choose(on, "Edit");
    fireEvent.change(within(on).getByLabelText("Time"), { target: { value: "10:15" } });
    const gone = row("Summarise the week");
    await choose(gone, "Remove");
    expect((within(gone).getByRole("button", { name: "Remove schedule" }) as HTMLButtonElement).disabled).toBe(false);

    act(() => lower());
    expect(within(on).getByText(reason)).toBeDefined();
    const save = within(on).getByRole("button", { name: "Save" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    fireEvent.click(save);
    const confirm = within(gone).getByRole("button", { name: "Remove schedule" }) as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);
    fireEvent.click(confirm);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(calls.filter((c) => c.method !== "GET")).toEqual([]);
  });
});

describe("SettingsSchedules week", () => {
  const week = () => screen.getByRole("region", { name: "The week" });
  const marks = () => [...week().querySelectorAll<HTMLElement>("[data-mark]")];
  const lit = () => marks().filter((m) => m.dataset.lit === "true").map((m) => m.title.split("\n")[0]);

  it("draws every schedule's runs across Monday to Sunday above the list, with the runs a week and the next run", async () => {
    mockFetch(listed(paused, active, orphan));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    await openWeek();

    const shown = week();
    expect(shown.compareDocumentPosition(screen.getByRole("listitem", { name: "Triage the new issues" })) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(shown).getByRole("group", { name: "When each schedule runs, Monday to Sunday" })).toBeDefined();
    expect(marks().map((m) => m.title.split("\n")[0])).toEqual(["Mon 08:30", "Mon 09:00", "Tue 09:00", "Wed 09:00", "Thu 09:00", "Fri 09:00"]);
    expect(shown.textContent).toContain("5 runs a week · 1 paused");
    expect(shown.textContent).toContain("Next run Tue 1 Dec, 09:00");
    expect(shown.textContent).toContain("Times in Australia/Brisbane");
    expect(marks().filter((m) => m.dataset.next === "true").map((m) => m.title.split("\n")[0])).toEqual(["Tue 09:00"]);
  });

  it("names the busiest minute when running schedules start together", async () => {
    mockFetch(listed(active, { ...active, id: "s9", prompt: "Rebuild the index" }));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Rebuild the index" });
    await openWeek();
    expect(week().textContent).toContain("Busiest Mon 09:00 · 2 start together");
    expect(marks()[0]!.textContent).toBe("2");
  });

  it("lights a schedule's runs while its row is hovered or holds the focus, and its row while one of its runs is hovered", async () => {
    mockFetch(listed(paused, active));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    await openWeek();
    expect(lit()).toEqual([]);

    fireEvent.mouseEnter(on);
    expect(lit()).toEqual(["Mon 09:00", "Tue 09:00", "Wed 09:00", "Thu 09:00", "Fri 09:00"]);
    fireEvent.mouseLeave(on);
    expect(lit()).toEqual([]);

    fireEvent.focus(within(row("Triage the new issues")).getByRole("switch"));
    expect(lit()).toEqual(["Mon 08:30"]);
    fireEvent.blur(within(row("Triage the new issues")).getByRole("switch"));
    expect(lit()).toEqual([]);

    fireEvent.mouseEnter(marks()[1]!);
    expect(row("Bump the deps").dataset.lit).toBe("true");
    expect(row("Triage the new issues").dataset.lit).toBeUndefined();
    fireEvent.mouseLeave(marks()[1]!);
    expect(row("Bump the deps").dataset.lit).toBeUndefined();
  });

  it("draws no week when no schedule has a project", async () => {
    mockFetch(listed(orphan));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Summarise the week" });
    expect(screen.queryByRole("region", { name: "The week" })).toBeNull();
    expect(screen.queryByRole("button", { name: "The week" })).toBeNull();
  });

  it("opens New task set to repeat on the day and quarter hour picked on the week, and on that day at 09:00 from the keyboard", async () => {
    mockFetch(listed(paused, active));
    const onSchedule = vi.fn();
    await renderApp(<Harness onSchedule={onSchedule} />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    await openWeek();

    expect(week().textContent).toContain("Pick a spot on a day to add a schedule there");
    const days = within(week()).getAllByRole("button", { name: /^Add a schedule on / });
    expect(days.map((d) => d.getAttribute("aria-label"))).toEqual([
      "Add a schedule on Monday",
      "Add a schedule on Tuesday",
      "Add a schedule on Wednesday",
      "Add a schedule on Thursday",
      "Add a schedule on Friday",
      "Add a schedule on Saturday",
      "Add a schedule on Sunday",
    ]);
    const wednesday = days[2]!;
    wednesday.getBoundingClientRect = () => ({ left: 100, width: 240, top: 0, height: 24, right: 340, bottom: 24, x: 100, y: 0, toJSON: () => ({}) });

    fireEvent.pointerMove(wednesday, { clientX: 250 });
    expect(week().textContent).toContain("Wed 15:00");
    fireEvent.click(wednesday, { clientX: 250, detail: 1 });
    expect(onSchedule).toHaveBeenLastCalledWith({ every: "week", day: "wed", hour: 15, minute: 0 });

    fireEvent.pointerLeave(wednesday);
    expect(week().textContent).not.toContain("Wed 15:00");
    days[5]!.focus();
    expect(week().textContent).not.toContain("Sat 09:00");
    fireEvent.keyUp(days[5]!, { key: "Tab" });
    expect(week().textContent).toContain("Sat 09:00");
    fireEvent.click(days[5]!, { detail: 0 });
    expect(onSchedule).toHaveBeenLastCalledWith({ every: "week", day: "sat", hour: 9, minute: 0 });
  });

  it("leaves a run's dot to light its rows: picking a dot adds nothing", async () => {
    mockFetch(listed(active));
    const onSchedule = vi.fn();
    await renderApp(<Harness onSchedule={onSchedule} />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    await openWeek();
    fireEvent.click(marks()[0]!, { detail: 1 });
    expect(onSchedule).not.toHaveBeenCalled();
  });

  it("says each schedule keeps its own zone when they differ", async () => {
    mockFetch(listed(active, { ...paused, zone: "Europe/London" }));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    await openWeek();
    expect(week().textContent).toContain("Each at its own zone's time: Australia/Brisbane, Europe/London");
  });
});

describe("SettingsSchedules edit", () => {
  const task = (on: HTMLElement) => within(on).getByRole("textbox", { name: "Task" }) as HTMLTextAreaElement;
  const modelButton = (on: HTMLElement) => within(on).getByRole("button", { name: /^Model / }) as HTMLButtonElement;
  const model = (on: HTMLElement) => modelButton(on).getAttribute("aria-label")!.replace(/^Model /, "");
  async function pickModel(on: HTMLElement, value: string) {
    fireEvent.click(modelButton(on));
    const popover = within(await screen.findByTestId("model-picker-popover"));
    const known = within(popover.getByRole("group", { name: "Models" })).queryByRole("button", { name: value });
    if (known) {
      fireEvent.click(known);
    } else {
      const more = popover.queryByRole("button", { name: "Custom model…" });
      if (more) fireEvent.click(more);
      const box = popover.getByRole("textbox", { name: "Custom model" });
      fireEvent.change(box, { target: { value } });
      fireEvent.keyDown(box, { key: "Enter" });
    }
    await waitFor(() => expect(screen.queryByTestId("model-picker-popover")).toBeNull());
  }
  const time = (on: HTMLElement) => within(on).getByLabelText("Time") as HTMLInputElement;
  const repeat = (on: HTMLElement) => within(on).getByRole("combobox", { name: "Repeat" }) as HTMLSelectElement;
  const day = (on: HTMLElement) => within(on).queryByRole("combobox", { name: "Day" }) as HTMLSelectElement | null;
  const save = (on: HTMLElement) => within(on).getByRole("button", { name: "Save" }) as HTMLButtonElement;
  const changes = (calls: Call[]) => calls.filter((c) => c.url.endsWith("/change"));
  const week = () => screen.getByRole("region", { name: "The week" });
  const marks = () => [...week().querySelectorAll<HTMLElement>("[data-mark]")];
  const lit = () => marks().filter((m) => m.dataset.lit === "true").map((m) => m.title.split("\n")[0]);

  async function opened(...answers: Response[]) {
    const calls = mockFetch(...answers);
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    await choose(on, "Edit");
    return { calls, on };
  }

  it("shows Edit, History and Remove in the menu of a row whose project is listed, and no Edit on a project removed row", async () => {
    mockFetch(listed(paused, active, orphan));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    openMenu(on);
    expect((await screen.findAllByRole("menuitem")).map((item) => item.textContent)).toEqual(["Edit", "History", "Remove"]);
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(await menuOf(row("Triage the new issues"))).toEqual({ Edit: true, History: true, Remove: true });
    expect(await menuOf(row("Summarise the week"))).toEqual({ History: true, Remove: true });
  });

  it("keeps Edit off while the row is busy, as the others are", async () => {
    const pausing = held();
    mockFetch(listed(active), pausing.answer, listed({ ...active, paused: true, next: null }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(within(on).getByRole("switch"));
    await waitFor(() => expect((within(on).getByRole("switch") as HTMLInputElement).disabled).toBe(true));
    expect(await menuOf(on)).toEqual({ Edit: false, History: true, Remove: false });
    pausing.release(noContent());
    await waitFor(() => expect((within(on).getByRole("switch") as HTMLInputElement).disabled).toBe(false));
    expect(await menuOf(on)).toEqual({ Edit: true, History: true, Remove: true });
  });

  it("opens, under the row and in place of its buttons, a form holding a weekday schedule's whole task, repeat, time in its own zone and model, and closes an open Run now question", async () => {
    mockFetch(listed(active));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(within(on).getByRole("button", { name: /^Run now / }));
    expect(within(on).getByText("Do you want to choose the machine to run on or let Foundry choose?")).toBeDefined();

    await choose(on, "Edit");
    expect(within(on).queryByText("Do you want to choose the machine to run on or let Foundry choose?")).toBeNull();
    expect(line(on)).toBe("fired today 09:00 · next Tue 1 Dec 09:00 · opus · 120 min, then end");
    expect(on.querySelectorAll("p")[2].compareDocumentPosition(task(on)) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(on).queryByRole("switch")).toBeNull();
    expect(within(on).getAllByRole("button").map((b) => b.textContent)).toEqual(["opus", "Cancel", "Save"]);
    expect(task(on).value).toBe("Bump the deps\nand run the tests");
    expect(repeat(on).value).toBe("weekday");
    expect([...repeat(on).options].map((o) => o.textContent)).toEqual(["Every day", "Weekdays", "Every week"]);
    expect(day(on)).toBeNull();
    expect(time(on).value).toBe("09:00");
    expect(time(on).type).toBe("time");
    expect(time(on).parentElement!.textContent).toContain("Australia/Brisbane");
    expect(model(on)).toBe("opus");
  });

  it("holds a weekly schedule's day, and shows Day on Mon when a daily schedule is set to Every week", async () => {
    const thursday: Entry = { ...paused, when: { every: "week", day: "thu", hour: 8, minute: 30 }, zone: "UTC" };
    const daily: Entry = { ...active, when: { every: "day", hour: 7, minute: 5 } };
    mockFetch(listed(thursday, daily));
    await renderApp(<Harness />);
    const weekly = await screen.findByRole("listitem", { name: "Triage the new issues" });
    await choose(weekly, "Edit");
    expect(repeat(weekly).value).toBe("week");
    expect(day(weekly)!.value).toBe("thu");
    expect([...day(weekly)!.options].map((o) => o.textContent)).toEqual(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]);
    expect(time(weekly).value).toBe("08:30");
    expect(time(weekly).parentElement!.textContent).toContain("UTC");

    const on = row("Bump the deps");
    await choose(on, "Edit");
    expect(repeat(on).value).toBe("day");
    expect(day(on)).toBeNull();
    expect(time(on).value).toBe("07:05");
    fireEvent.change(repeat(on), { target: { value: "week" } });
    expect(day(on)!.value).toBe("mon");
  });

  it("counts a weekly schedule's day alone as a change, and sends it", async () => {
    const thursday: Entry = { ...paused, when: { every: "week", day: "thu", hour: 8, minute: 30 } };
    const calls = mockFetch(listed(thursday), noContent(), listed(thursday));
    await renderApp(<Harness />);
    const weekly = await screen.findByRole("listitem", { name: "Triage the new issues" });
    await choose(weekly, "Edit");
    expect(save(weekly).disabled).toBe(true);
    fireEvent.change(day(weekly)!, { target: { value: "fri" } });
    expect(save(weekly).disabled).toBe(false);
    fireEvent.change(day(weekly)!, { target: { value: "thu" } });
    expect(save(weekly).disabled).toBe(true);
    fireEvent.change(day(weekly)!, { target: { value: "fri" } });
    fireEvent.click(save(weekly));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]!.body).toEqual({ model: "opus", prompt: "Triage the new issues", when: { every: "week", day: "fri", hour: 8, minute: 30 } });
  });

  it("keeps Save off while nothing differs, the task is blank, or the time is not a time", async () => {
    const { on } = await opened(listed(active));
    expect(save(on).disabled).toBe(true);

    await pickModel(on, "  opus ");
    expect(save(on).disabled).toBe(true);
    await pickModel(on, "sonnet");
    expect(save(on).disabled).toBe(false);
    await pickModel(on, "opus");
    expect(save(on).disabled).toBe(true);
    await pickModel(on, "sonnet");

    fireEvent.change(task(on), { target: { value: " \n  " } });
    expect(save(on).disabled).toBe(true);
    fireEvent.change(task(on), { target: { value: "Bump the deps" } });
    expect(save(on).disabled).toBe(false);

    fireEvent.change(time(on), { target: { value: "" } });
    expect(save(on).disabled).toBe(true);
    fireEvent.change(time(on), { target: { value: "10:15" } });
    expect(save(on).disabled).toBe(false);

    fireEvent.change(task(on), { target: { value: "Bump the deps\nand run the tests" } });
    await pickModel(on, "opus");
    fireEvent.change(time(on), { target: { value: "09:00" } });
    expect(save(on).disabled).toBe(true);
    fireEvent.change(repeat(on), { target: { value: "week" } });
    expect(save(on).disabled).toBe(false);
  });

  it("keeps Save off while a save is pending", async () => {
    const saving = held();
    const { calls, on } = await opened(listed(active), saving.answer, listed(active));
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(save(on).disabled).toBe(true);
    fireEvent.click(save(on));
    saving.release(noContent());
    await waitFor(() => expect(within(row("Bump the deps")).queryByRole("button", { name: "Save" })).toBeNull());
    expect(changes(calls)).toHaveLength(1);
  });

  it("sends a change of time with the task and model as they were, and no zone, name, base or project", async () => {
    const { calls, on } = await opened(listed(active), noContent(), listed(active));
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]).toEqual({
      url: "/api/schedules/s1/change",
      method: "POST",
      body: { model: "opus", prompt: "Bump the deps\nand run the tests", when: { every: "weekday", hour: 10, minute: 15 } },
    });
  });

  it("sends a changed task as typed and a changed weekly day", async () => {
    const { calls, on } = await opened(listed(active), noContent(), listed(active));
    fireEvent.change(task(on), { target: { value: "  Bump every dep\n\nthen test  \n" } });
    fireEvent.change(repeat(on), { target: { value: "week" } });
    fireEvent.change(day(on)!, { target: { value: "wed" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]!.body).toEqual({ model: "opus", prompt: "  Bump every dep\n\nthen test  \n", when: { every: "week", day: "wed", hour: 9, minute: 0 } });
  });

  it("sends a custom model trimmed", async () => {
    const { calls, on } = await opened(listed(active), noContent(), listed(active));
    await pickModel(on, "  my-model  ");
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]!.body).toEqual({ model: "my-model", prompt: "Bump the deps\nand run the tests", when: { every: "weekday", hour: 9, minute: 0 } });
  });

  it("closes the form once the change lands and reads the list again, so the same row shows the new task, time and next run", async () => {
    const changed: Entry = { ...active, prompt: "Bump every dep\nthen test", when: { every: "weekday", hour: 10, minute: 15 }, next: TUE_9AM + 75 * 60_000 };
    const { calls, on } = await opened(listed(active), noContent(), listed(changed));
    fireEvent.change(task(on), { target: { value: "Bump every dep\nthen test" } });
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.click(save(on));

    const shown = await screen.findByRole("listitem", { name: "Bump every dep" });
    expect(within(shown).queryByRole("textbox", { name: "Task" })).toBeNull();
    expect(shown.querySelectorAll("p")[1].textContent).toBe("10:15");
    expect(line(shown)).toBe("fired today 09:00 · next Tue 1 Dec 10:15 · opus · 120 min, then end");
    expect(within(shown).queryByRole("alert")).toBeNull();
    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual(["GET /api/schedules", "POST /api/schedules/s1/change", "GET /api/schedules"]);
  });

  it("keeps the history open when a changed task moves the row to another group", async () => {
    const changed: Entry = { ...active, prompt: "Bump every dep" };
    mockFetch(listed(active), json(200, { slots: [] }), noContent(), listed(changed), json(200, { slots: [] }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    await choose(on, "History");
    await screen.findByText("No runs yet.");
    await choose(on, "Edit");
    fireEvent.change(task(on), { target: { value: "Bump every dep" } });
    fireEvent.click(save(on));
    expect(await within(await screen.findByRole("listitem", { name: "Bump every dep" })).findByText("No runs yet.")).toBeDefined();
  });

  describe("when the schedule changes elsewhere while its form is open", () => {
    const mate: Entry = { ...active, id: "s9", when: { ...active.when, hour: 10 } };
    const newTask: Entry = { ...active, prompt: "Bump every dep" };
    const newRepeat: Entry = { ...active, when: { every: "day", hour: 9, minute: 0 } };
    const heads = () => screen.getAllByRole("listitem").map((item) => item.closest("section")?.querySelector("h3")?.textContent);
    const form = () => screen.getByRole("textbox", { name: "Task" });

    async function typed(...lists: Response[]) {
      const calls = mockFetch(...lists);
      await renderApp(<Harness />);
      const on = (await screen.findAllByRole("listitem"))[0];
      await choose(on, "Edit");
      fireEvent.change(task(on), { target: { value: "My half-written task" } });
      fireEvent.change(time(on), { target: { value: "10:15" } });
      fireEvent.click(screen.getByRole("button", { name: "Settings change" }));
      return { calls, on };
    }

    it.each([
      { what: "task", changed: newTask, shown: (on: HTMLElement) => expect(on.getAttribute("aria-label")).toBe("Bump every dep") },
      { what: "repeat", changed: { ...newRepeat, model: "sonnet" }, shown: (on: HTMLElement) => expect(line(on)).toContain("sonnet") },
    ])("keeps the form and what was typed when its $what changes", async ({ changed, shown }) => {
      const { on } = await typed(listed(active), listed(changed));
      const box = form();
      await waitFor(() => shown(on));
      expect(form()).toBe(box);
      expect([task(on).value, time(on).value]).toEqual(["My half-written task", "10:15"]);
      expect(screen.getByRole("region", { name: "Bump the deps" }).textContent).toContain("weekdays · 1 project");
    });

    it("keeps the row in its group until Cancel closes the form, then moves it to its own", async () => {
      const { on } = await typed(listed(active, mate), listed(newTask, mate));
      await waitFor(() => expect(on.getAttribute("aria-label")).toBe("Bump every dep"));
      expect(heads()).toEqual(["Bump the deps", "Bump the deps"]);
      fireEvent.click(within(on).getByRole("button", { name: "Cancel" }));
      expect(heads()).toEqual(["Bump every dep", "Bump the deps"]);
      expect(screen.queryByRole("textbox", { name: "Task" })).toBeNull();
    });

    it("saves what was typed, then moves the row to the group of the saved task", async () => {
      const { calls, on } = await typed(listed(active, mate), listed(newTask, mate), noContent(), listed({ ...active, prompt: "My half-written task" }, mate));
      await waitFor(() => expect(on.getAttribute("aria-label")).toBe("Bump every dep"));
      fireEvent.click(save(on));
      await waitFor(() => expect(heads()).toEqual(["My half-written task", "Bump the deps"]));
      expect(changes(calls)).toHaveLength(1);
      expect(changes(calls)[0].url).toBe("/api/schedules/s1/change");
      expect(screen.queryByRole("textbox", { name: "Task" })).toBeNull();
    });

    it("sends the task someone else wrote when only the time was typed", async () => {
      const calls = mockFetch(listed(active), listed(newTask), noContent(), listed(newTask));
      await renderApp(<Harness />);
      const on = await screen.findByRole("listitem", { name: "Bump the deps" });
      await choose(on, "Edit");
      fireEvent.change(time(on), { target: { value: "10:15" } });
      fireEvent.click(screen.getByRole("button", { name: "Settings change" }));
      await waitFor(() => expect(task(on).value).toBe("Bump every dep"));
      fireEvent.click(save(on));
      await waitFor(() => expect(changes(calls)).toHaveLength(1));
      expect(changes(calls)[0].body).toEqual({ model: "opus", prompt: "Bump every dep", when: { ...active.when, hour: 10, minute: 15 } });
    });
  });

  describe("with two forms open", () => {
    it("keeps what was typed in one when the other is opened and cancelled", async () => {
      const { on } = await opened(listed(active, paused));
      fireEvent.change(task(on), { target: { value: "My half-written task" } });
      const other = row("Triage the new issues");
      await choose(other, "Edit");
      expect(task(on).value).toBe("My half-written task");
      expect(task(other).value).toBe("Triage the new issues");
      fireEvent.click(within(other).getByRole("button", { name: "Cancel" }));
      expect(within(other).queryByRole("textbox", { name: "Task" })).toBeNull();
      expect(task(on).value).toBe("My half-written task");
    });
  });

  it("keeps the form open with what was typed and says why on the row when the change is refused", async () => {
    const { calls, on } = await opened(listed(active, paused), json(409, { error: "the coordinator refused the change" }));
    fireEvent.change(task(on), { target: { value: "Bump every dep" } });
    fireEvent.change(time(on), { target: { value: "10:15" } });
    await pickModel(on, "sonnet");
    fireEvent.click(save(on));

    expect((await within(on).findByRole("alert")).textContent).toBe("the coordinator refused the change");
    expect(within(row("Triage the new issues")).queryByRole("alert")).toBeNull();
    expect(task(on).value).toBe("Bump every dep");
    expect(time(on).value).toBe("10:15");
    expect(model(on)).toBe("sonnet");
    expect(save(on).disabled).toBe(false);
    expect(calls).toHaveLength(2);
  });

  it("closes on Cancel without sending anything, and opens again on the schedule's values, not the discarded ones", async () => {
    const { calls, on } = await opened(listed(active));
    fireEvent.change(task(on), { target: { value: "Something else" } });
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.change(repeat(on), { target: { value: "week" } });
    await pickModel(on, "sonnet");
    fireEvent.click(within(on).getByRole("button", { name: "Cancel" }));

    expect(within(on).queryByRole("textbox", { name: "Task" })).toBeNull();
    expect(on.querySelectorAll("p")[1].textContent).toBe("09:00");
    expect(within(on).getByRole("switch")).toBeDefined();
    await choose(on, "Edit");
    expect(task(on).value).toBe("Bump the deps\nand run the tests");
    expect(time(on).value).toBe("09:00");
    expect(repeat(on).value).toBe("weekday");
    expect(model(on)).toBe("opus");
    expect(calls).toHaveLength(1);
  });

  it("closes on Escape inside the form, except while a save is pending", async () => {
    const saving = held();
    const { calls, on } = await opened(listed(active), saving.answer, listed(active));
    await pickModel(on, "sonnet");
    fireEvent.keyDown(modelButton(on), { key: "Escape" });
    expect(within(on).queryByRole("textbox", { name: "Task" })).toBeNull();

    await choose(on, "Edit");
    expect(model(on)).toBe("opus");
    await pickModel(on, "sonnet");
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    fireEvent.keyDown(task(on), { key: "Escape" });
    expect(model(on)).toBe("sonnet");
    saving.release(noContent());
    await waitFor(() => expect(within(row("Bump the deps")).queryByRole("textbox", { name: "Task" })).toBeNull());
  });

  it("lights the row's dots while the form is open, and draws the saved time until the change lands", async () => {
    const saving = held();
    const moved: Entry = { ...active, when: { every: "weekday", hour: 10, minute: 15 } };
    const { on } = await opened(listed(paused, active), saving.answer, listed(paused, moved));
    await openWeek();
    const before = ["Mon 09:00", "Tue 09:00", "Wed 09:00", "Thu 09:00", "Fri 09:00"];

    fireEvent.mouseEnter(on);
    expect(lit()).toEqual(before);
    fireEvent.mouseLeave(on);
    expect(lit()).toEqual([]);
    fireEvent.focus(task(on));
    expect(lit()).toEqual(before);
    fireEvent.blur(task(on));

    fireEvent.change(time(on), { target: { value: "10:15" } });
    expect(marks().map((m) => m.title.split("\n")[0])).toEqual(["Mon 08:30", ...before]);
    fireEvent.click(save(on));
    await waitFor(() => expect(save(on).disabled).toBe(true));
    expect(marks().map((m) => m.title.split("\n")[0])).toEqual(["Mon 08:30", ...before]);
    saving.release(noContent());
    await waitFor(() => expect(marks().map((m) => m.title.split("\n")[0])).toEqual(["Mon 08:30", "Mon 10:15", "Tue 10:15", "Wed 10:15", "Thu 10:15", "Fri 10:15"]));
  });
});

describe("SettingsSchedules effort", () => {
  const effortBox = (on: HTMLElement) => within(on).getByRole("combobox", { name: "Effort" }) as HTMLSelectElement;
  const time = (on: HTMLElement) => within(on).getByLabelText("Time") as HTMLInputElement;
  const save = (on: HTMLElement) => within(on).getByRole("button", { name: "Save" }) as HTMLButtonElement;
  const changes = (calls: Call[]) => calls.filter((c) => c.url.endsWith("/change"));
  const defaults = (effort: string): AccountSettings => ({ defaults: { provider: "claude", model: "opus", effort } });
  const fleet = {
    me: "me",
    machines: [
      { id: "me", name: "studio", online: true },
      { id: "m2", name: "laptop", online: true },
    ],
  };

  function withFleet(...answers: Response[]): Call[] {
    const calls = mockFetch(...answers);
    const inner = fetch;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => (url === "/api/machines" ? json(200, fleet) : inner(url, init))),
    );
    return calls;
  }

  async function editing(schedule: Entry, accounts?: AccountSettings, ...answers: Response[]) {
    const calls = mockFetch(listed(schedule), ...answers);
    await renderApp(<Harness accounts={accounts} />);
    const on = await screen.findByRole("listitem", { name: firstOf(schedule) });
    await choose(on, "Edit");
    return { calls, on };
  }

  const firstOf = (s: Entry) => s.prompt.split("\n")[0];

  async function runOn(on: HTMLElement, machine: string) {
    fireEvent.click(within(on).getByRole("button", { name: /^Run now / }));
    fireEvent.click(within(on).getByRole("button", { name: "Choose a machine" }));
    await within(on).findByRole("option", { name: "laptop" });
    fireEvent.change(within(on).getByRole("combobox", { name: "Machine" }), { target: { value: machine } });
    fireEvent.click(within(on).getByRole("button", { name: "Run" }));
  }

  it("shows each schedule's effort beside its model, and the model alone when it has none", async () => {
    mockFetch(listed({ ...active, effort: "max" }, paused));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(line(on)).toContain(" · opus · max · 120 min, then end");
    expect(line(row("Triage the new issues"))).toBe("never fired · paused · opus · 120 min, then end");
  });

  it("opens Edit with a Model picker and the schedule's effort", async () => {
    const { on } = await editing({ ...active, effort: "low" }, defaults("medium"));
    expect(within(on).getByRole("button", { name: "Model opus" })).toBeDefined();
    expect(within(on).queryByRole("textbox", { name: "Model" })).toBeNull();
    expect(effortBox(on).value).toBe("low");
    expect(effortBox(on).disabled).toBe(false);
  });

  it("keeps Edit open when Escape closes the Model picker", async () => {
    const { on } = await editing(active);
    fireEvent.click(within(on).getByRole("button", { name: "Model opus" }));
    const popover = screen.getByTestId("model-picker-popover");
    fireEvent.keyDown(within(popover).getByRole("button", { name: "sonnet" }), { key: "Escape" });
    expect(within(on).getByRole("button", { name: "Save" })).toBeDefined();
    expect(within(on).getByRole("button", { name: "Model opus" })).toBeDefined();
  });

  it("starts Edit's effort at AI accounts' default effort when the schedule has none, and at high when that default is not a known effort", async () => {
    const { on } = await editing(active, defaults("medium"));
    expect(effortBox(on).value).toBe("medium");
    expect(save(on).disabled).toBe(true);
    cleanup();
    const unknown = await editing(active, defaults("hihg"));
    expect(effortBox(unknown.on).value).toBe("high");
  });

  it("counts a change of effort alone as a change, and sends it", async () => {
    const { calls, on } = await editing({ ...active, effort: "low" }, undefined, noContent(), listed(active));
    expect(save(on).disabled).toBe(true);
    fireEvent.change(effortBox(on), { target: { value: "max" } });
    expect(save(on).disabled).toBe(false);
    fireEvent.change(effortBox(on), { target: { value: "low" } });
    expect(save(on).disabled).toBe(true);
    fireEvent.change(effortBox(on), { target: { value: "xhigh" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]!.body).toEqual({ model: "opus", prompt: "Bump the deps\nand run the tests", when: { every: "weekday", hour: 9, minute: 0 }, effort: "xhigh" });
  });

  it("sends no effort with a change that leaves a schedule's effort alone, so a schedule with none keeps none", async () => {
    const { calls, on } = await editing(active, defaults("medium"), noContent(), listed(active));
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]!.body).toEqual({ model: "opus", prompt: "Bump the deps\nand run the tests", when: { every: "weekday", hour: 10, minute: 15 } });
  });

  it("keeps Edit's starting effort when AI accounts' default effort changes while Edit is open, so it sends no effort it was not given", async () => {
    function Shifting() {
      const [effort, setEffort] = useState("high");
      return (
        <>
          <button type="button" onClick={() => setEffort("medium")}>
            Default to medium
          </button>
          <Harness accounts={defaults(effort)} />
        </>
      );
    }
    const calls = mockFetch(listed(active), noContent(), listed(active));
    await renderApp(<Shifting />);
    const on = await screen.findByRole("listitem", { name: firstOf(active) });
    await choose(on, "Edit");
    expect(effortBox(on).value).toBe("high");
    fireEvent.click(screen.getByRole("button", { name: "Default to medium" }));
    expect(effortBox(on).value).toBe("high");
    expect(save(on).disabled).toBe(true);
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]!.body).toEqual({ model: "opus", prompt: "Bump the deps\nand run the tests", when: { every: "weekday", hour: 10, minute: 15 } });
  });

  it("sends the effort picked for a schedule that had none", async () => {
    const { calls, on } = await editing(active, defaults("medium"), noContent(), listed(active));
    fireEvent.change(effortBox(on), { target: { value: "low" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect((changes(calls)[0]!.body as { effort?: string }).effort).toBe("low");
  });

  it("keeps a stored effort it does not know, and says so", async () => {
    const { calls, on } = await editing({ ...active, effort: "turbo" }, undefined, noContent(), listed(active));
    expect(effortBox(on).value).toBe("turbo");
    expect(effortBox(on).selectedOptions[0]!.textContent).toBe("turbo (not a known effort)");
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(changes(calls)[0]!.body).not.toHaveProperty("effort");
  });

  it("keeps Effort off while a save is pending", async () => {
    const saving = held();
    const { calls, on } = await editing(active, undefined, saving.answer, listed(active));
    fireEvent.change(time(on), { target: { value: "10:15" } });
    fireEvent.click(save(on));
    await waitFor(() => expect(changes(calls)).toHaveLength(1));
    expect(effortBox(on).disabled).toBe(true);
    saving.release(noContent());
    await waitFor(() => expect(within(row("Bump the deps")).queryByRole("button", { name: "Save" })).toBeNull());
  });

  it("runs now with the schedule's effort when Foundry chooses", async () => {
    const calls = withFleet(listed({ ...active, effort: "max" }), json(202, { request: "r1", reasons: [] }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(within(on).getByRole("button", { name: /^Run now / }));
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));
    await within(row("Bump the deps")).findByText("Waiting for a machine with room");
    expect(calls[1]!.body).toMatchObject({ machine: "choose", model: "opus", effort: "max" });
  });

  it("runs now with the schedule's effort on this machine and on a machine that takes start choices", async () => {
    const calls = withFleet(listed({ ...active, effort: "max" }), json(201, { id: "w1" }), json(201, { id: "sess1" }), json(201, { id: "w2" }), json(201, { id: "sess2" }));
    await renderApp(<Harness capabilities={{ m2: { machine_settings: true, hosts: true, start_choices: true } }} />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    await runOn(on, "");
    await within(row("Bump the deps")).findByText("Started");
    await runOn(row("Bump the deps"), "m2");
    await waitFor(() => expect(calls.filter((c) => c.url.endsWith("/sessions"))).toHaveLength(2));
    expect(calls.filter((c) => c.url.endsWith("/sessions")).map((c) => c.body)).toEqual([
      { model: "opus", effort: "max", prompt: "Bump the deps\nand run the tests" },
      { model: "opus", effort: "max", prompt: "Bump the deps\nand run the tests" },
    ]);
    expect(calls.filter((c) => c.url === "/api/workspaces").map((c) => (c.body as { machine?: string }).machine)).toEqual([undefined, "m2"]);
  });

  it("runs now with no effort when the schedule's stored effort is not a known effort", async () => {
    const calls = withFleet(listed({ ...active, effort: "hihg" }), json(202, { request: "r1", reasons: [] }), json(201, { id: "w1" }), json(201, { id: "sess1" }));
    await renderApp(<Harness />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    fireEvent.click(within(on).getByRole("button", { name: /^Run now / }));
    fireEvent.click(within(on).getByRole("button", { name: "Let Foundry choose" }));
    await within(row("Bump the deps")).findByText("Waiting for a machine with room");
    expect(calls[1]!.body).toEqual({ project: "p1", base: "", name: expect.any(String), machine: "choose", model: "opus", prompt: "Bump the deps\nand run the tests" });
    await runOn(row("Bump the deps"), "");
    await within(row("Bump the deps")).findByText("Started");
    expect(calls.find((c) => c.url.endsWith("/sessions"))!.body).toEqual({ model: "opus", prompt: "Bump the deps\nand run the tests" });
  });

  it("runs now with no effort on a machine that does not take start choices", async () => {
    const calls = withFleet(listed({ ...active, effort: "max" }), json(201, { id: "w1" }), json(201, { id: "sess1" }));
    await renderApp(<Harness capabilities={{ m2: { machine_settings: true, hosts: true } }} />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    await runOn(on, "m2");
    await within(row("Bump the deps")).findByText("Started");
    expect(calls.find((c) => c.url.endsWith("/sessions"))!.body).toEqual({ model: "opus", prompt: "Bump the deps\nand run the tests" });
  });
});

describe("unattended work", () => {
  const MIN = 60_000;
  const by = (writer: string, at: number, event: TrailEvent): SlotEvent => ({ writer, writer_name: `${writer}-name`, at, event });
  const fired = by("hub", MON_9AM, { event: "fired", name: "nightly-deps" });
  const placed = by("hub", MON_9AM + 1000, { event: "placed", machine: "w1", workspace: "ws1" });
  const started = by("w1", MON_9AM + MIN, { event: "started", session: "se1", limit_minutes: 10, on_limit: "stop" });
  const w1: MachineView = { id: "w1", name: "worker-one", listed: true, status: "online", acting: false, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] };

  const openHistory = async (answer: Response, over: Partial<Parameters<typeof Harness>[0]> = {}, entry: Entry = active) => {
    const calls = mockFetch(listed(entry), answer);
    await renderApp(<Harness machines={[w1]} {...over} />);
    const name = entry.prompt.split("\n")[0]!;
    await choose(await screen.findByRole("listitem", { name }), "History");
    return calls;
  };
  const shown = async () => {
    const list = await screen.findByRole("list", { name: "History of Bump the deps" });
    return within(list)
      .getAllByRole("group")
      .map((slot) => [slot.getAttribute("aria-label"), ...within(slot).queryAllByRole("listitem").map((e) => e.textContent)]);
  };

  it("ends a row's line with its limit and what happens then", async () => {
    mockFetch(listed({ ...active, limit_minutes: 45, on_limit: "notify" }, { ...paused, effort: "max", on_limit: "notify" }, orphan));
    await renderApp(<Harness />);
    await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(line(row("Bump the deps"))).toBe("fired today 09:00 · next Tue 1 Dec 09:00 · opus · 45 min, then tell");
    expect(line(row("Triage the new issues"))).toMatch(/ · opus · max · 120 min, then tell$/);
    expect(line(row("Summarise the week"))).toMatch(/ · opus · 120 min, then end$/);
  });

  it("lists a schedule's runs newest first, each with its machine, its end, how long it took and its events in words", async () => {
    const slots: ScheduleSlot[] = [
      { slot: TUE_9AM, end: "not_started", events: [by("hub", TUE_9AM + MIN, { event: "fired", name: "nightly-deps" })] },
      {
        slot: MON_9AM,
        end: "ended",
        transcript: "kept",
        events: [
          fired,
          placed,
          started,
          by("w1", MON_9AM + MIN, { event: "first_prompt", transcript: "/t/se1.jsonl" }),
          by("w1", MON_9AM + 2 * MIN, { event: "state", to: "working" }),
          by("w1", MON_9AM + 3 * MIN, { event: "state", to: "waiting_for_you", waiting_for: "Bash" }),
          by("w1", MON_9AM + 11 * MIN, { event: "over_limit", action: "stop", limit_minutes: 10 }),
          by("w1", MON_9AM + 12 * MIN, { event: "ended", code: 143 }),
          by("w1", MON_9AM + 12 * MIN, { event: "limit_done", action: "stop" }),
        ],
      },
    ];
    const calls = await openHistory(json(200, { slots }));
    expect(await shown()).toEqual([
      ["Tue 1 Dec, 09:00"],
      [
        "Mon 30 Nov, 09:00",
        "Mon 30 Nov, 09:00 fired",
        "Mon 30 Nov, 09:00 placed on worker-one",
        "Mon 30 Nov, 09:01 started with a 10-minute limit, then end",
        "Mon 30 Nov, 09:01 first prompt · /t/se1.jsonl",
        "Mon 30 Nov, 09:02 working",
        "Mon 30 Nov, 09:03 waiting for you, waiting for Bash",
        "Mon 30 Nov, 09:11 over its limit after 10 minutes",
        "Mon 30 Nov, 09:12 ended (143)",
        "Mon 30 Nov, 09:12 stopped at its limit",
      ],
    ]);
    expect(screen.getByRole("group", { name: "Mon 30 Nov, 09:00" }).querySelector("p")!.textContent).toBe("Mon 30 Nov, 09:00 · worker-one · ended · 11m 0s");
    expect(screen.getByRole("group", { name: "Tue 1 Dec, 09:00" }).querySelector("p")!.textContent).toBe("Tue 1 Dec, 09:00 · fired at Tue 1 Dec, 09:01, not started");
    expect(calls.at(-1)).toMatchObject({ url: "/api/schedules/s1/runs", method: "GET" });
  });

  it("words a run that was told at its limit, could not be stopped, was prompted by a person or was archived", async () => {
    const slots: ScheduleSlot[] = [
      {
        slot: MON_9AM,
        end: "archived",
        events: [
          fired,
          placed,
          by("w1", MON_9AM + MIN, { event: "started", session: "se1", limit_minutes: 90, on_limit: "notify" }),
          by("w1", MON_9AM + MIN, { event: "first_prompt" }),
          by("w1", MON_9AM + MIN, { event: "prompted" }),
          by("w1", MON_9AM + MIN, { event: "limit_done", action: "notify" }),
          by("w1", MON_9AM + MIN, { event: "stop_failed" }),
          by("w1", MON_9AM + 2 * MIN, { event: "ended" }),
          by("w1", MON_9AM + 3 * MIN, { event: "archived" }),
        ],
      },
    ];
    await openHistory(json(200, { slots }));
    const [[, ...events]] = await shown();
    expect(events.slice(2).map((e) => e!.replace(/^.*?:\d\d /, ""))).toEqual(["started with a 90-minute limit, then tell", "first prompt", "prompted by a person", "told at its limit", "could not stop it", "ended", "archived"]);
    expect(screen.getByRole("group", { name: "Mon 30 Nov, 09:00" }).querySelector("p")!.textContent).toBe("Mon 30 Nov, 09:00 · worker-one · archived · 1m 0s");
  });

  it("names the machine a run was placed on last when it was placed twice", async () => {
    const moved = by("hub", MON_9AM + 2000, { event: "placed", machine: "w2", workspace: "ws2" });
    await openHistory(json(200, { slots: [{ slot: MON_9AM, end: "running", events: [fired, placed, moved] }] }), { machines: [w1, { ...w1, id: "w2", name: "worker-two" }] });
    expect((await shown())[0]!.slice(2)).toEqual(["Mon 30 Nov, 09:00 placed on worker-one", "Mon 30 Nov, 09:00 placed on worker-two"]);
    expect(screen.getByRole("group", { name: "Mon 30 Nov, 09:00" }).querySelector("p")!.textContent).toMatch(/^Mon 30 Nov, 09:00 · worker-two · /);
  });

  it("says why a run could not be placed, and names no machine for it", async () => {
    await openHistory(json(200, { slots: [{ slot: MON_9AM, end: "place_failed", events: [fired, by("hub", MON_9AM, { event: "place_failed", reason: "no room" })] }] }));
    expect(await shown()).toEqual([["Mon 30 Nov, 09:00", "Mon 30 Nov, 09:00 fired", "Mon 30 Nov, 09:00 could not place: no room"]]);
    expect(screen.getByRole("group", { name: "Mon 30 Nov, 09:00" }).querySelector("p")!.textContent).toBe("Mon 30 Nov, 09:00 · placement failed");
  });

  it.each([
    ["gone", "first prompt · transcript gone"],
    ["elsewhere", "first prompt · /t/se1.jsonl on w1-name"],
  ] as const)("shows a transcript that is %s as that", async (transcript, words) => {
    const slot: ScheduleSlot = { slot: MON_9AM, end: "running", transcript, events: [fired, placed, started, by("w1", MON_9AM + MIN, { event: "first_prompt", transcript: "/t/se1.jsonl" })] };
    await openHistory(json(200, { slots: [slot] }));
    expect((await shown())[0]!.at(-1)).toBe(`Mon 30 Nov, 09:01 ${words}`);
    expect(screen.getByRole("group", { name: "Mon 30 Nov, 09:00" }).querySelector("p")!.textContent).toBe("Mon 30 Nov, 09:00 · worker-one · still running");
  });

  it("words each run's end as the daemon sends it", async () => {
    const ends = [
      ["archived", "archived"],
      ["ended", "ended"],
      ["place_failed", "placement failed"],
      ["not_started", "fired at Mon 30 Nov, 09:00, not started"],
      ["running", "still running"],
    ] as const;
    const slots: ScheduleSlot[] = ends.map(([end], day) => ({ slot: MON_9AM + day * 24 * 60 * MIN, end, events: [fired, placed] }));
    await openHistory(json(200, { slots }));
    const list = await screen.findByRole("list", { name: "History of Bump the deps" });
    const lines = within(list).getAllByRole("group").map((slot) => slot.querySelector("p")!.textContent!.split(" · ").at(-1));
    expect(lines).toEqual(ends.map(([, words]) => words));
  });

  it("takes whether a run started from the daemon's end, not from its events", async () => {
    await openHistory(json(200, { slots: [{ slot: MON_9AM, end: "running", events: [fired] }] }));
    expect(await shown()).toEqual([["Mon 30 Nov, 09:00", "Mon 30 Nov, 09:00 fired"]]);
    expect(screen.getByRole("group", { name: "Mon 30 Nov, 09:00" }).querySelector("p")!.textContent).toBe("Mon 30 Nov, 09:00 · still running");
  });

  it("still lists a not-started run's events when it has more than its firing", async () => {
    await openHistory(json(200, { slots: [{ slot: MON_9AM, end: "not_started", events: [fired, started] }] }));
    expect(await shown()).toEqual([["Mon 30 Nov, 09:00", "Mon 30 Nov, 09:00 fired", "Mon 30 Nov, 09:01 started with a 10-minute limit, then end"]]);
    expect(screen.getByRole("group", { name: "Mon 30 Nov, 09:00" }).querySelector("p")!.textContent).toBe("Mon 30 Nov, 09:00 · fired at Mon 30 Nov, 09:00, not started");
  });

  it("says a schedule has no runs yet, for an orphan too, and hides the list again", async () => {
    await openHistory(json(200, { slots: [] }), {}, orphan);
    expect(await screen.findByText("No runs yet.")).toBeDefined();
    await choose(row("Summarise the week"), "Hide history");
    expect(screen.queryByText("No runs yet.")).toBeNull();
    expect(await menuOf(row("Summarise the week"))).toEqual({ History: true, Remove: true });
  });

  it("says why the history could not be read", async () => {
    await openHistory(json(500, { error: "store is closed" }));
    expect((await screen.findByRole("alert")).textContent).toBe("Could not read the history: store is closed");
  });

  it("says the history is loading, then reads it again while it is open, keeping it if that fails", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    onTestFinished(() => void vi.useRealTimers());
    let answer: (response: Response) => void = () => {};
    const first = new Promise<Response>((resolve) => (answer = resolve));
    const { calls } = fakeDaemon({}, listed(active), first, json(200, { slots: [{ slot: MON_9AM, events: [fired, placed, started] }] }), json(500, { error: "store is closed" }));
    await renderApp(<Harness machines={[w1]} />);
    await choose(await screen.findByRole("listitem", { name: "Bump the deps" }), "History");
    expect(await screen.findByText("Loading…")).toBeDefined();
    await act(async () => answer(json(200, { slots: [] })));
    expect(await screen.findByText("No runs yet.")).toBeDefined();
    expect(screen.queryByText("Loading…")).toBeNull();
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect(await screen.findByRole("list", { name: "History of Bump the deps" })).toBeDefined();
    await act(() => vi.advanceTimersByTimeAsync(30_000));
    expect(calls).toHaveLength(4);
    expect(screen.getByRole("list", { name: "History of Bump the deps" })).toBeDefined();
    expect(screen.queryByText(/Could not read the history/)).toBeNull();
  });

  it("keeps History readable while the acting coordinator is too old to change a schedule", async () => {
    mockFetch(listed(active), json(200, { slots: [] }));
    await renderApp(<Harness machines={[{ ...w1, acting: true }]} protocols={{ w1: MIN_PROTOCOL - 1 }} />);
    const on = await screen.findByRole("listitem", { name: "Bump the deps" });
    expect(await menuOf(on)).toEqual({ Edit: false, History: true, Remove: false });
    await choose(on, "History");
    expect(await screen.findByText("No runs yet.")).toBeDefined();
  });

  it("locks only the limit fields in Edit while the acting coordinator does not know them", async () => {
    mockFetch(listed(active));
    await renderApp(<Harness machines={[{ ...w1, acting: true }]} protocols={{ w1: AWAY_SINCE - 1 }} />);
    await choose(await screen.findByRole("listitem", { name: "Bump the deps" }), "Edit");
    expect(screen.getByLabelText("Stop after").hasAttribute("disabled")).toBe(true);
    expect(screen.getByLabelText("Task").hasAttribute("disabled")).toBe(false);
    expect(row("Bump the deps").textContent).toContain(`once the acting coordinator speaks protocol ${AWAY_SINCE}`);
  });
});
