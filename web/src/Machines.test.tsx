import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AnyRecord } from "./api";
import { fleet, liveMachines } from "./fleet";
import { Machines } from "./Machines";
import { STORAGE_SINCE } from "./generated/limits";
import type { Measured, StorageAnswer } from "./generated/rest";
import { PREVIEW_EVERY } from "./poll";
import { remember } from "./samples";
import { factoryStatus, liveRun, ME, OTHER, sample, session, settings, terminal, workspace } from "./test-fixtures";
import { fakeDaemon, json, renderApp } from "./test-utils";

const pageClock = vi.hoisted(() => ({ every: undefined as number | undefined }));

vi.mock("./StepsPanel", async (importOriginal) => {
  const real = await importOriginal<typeof import("./StepsPanel")>();
  return { ...real, useNow: (every?: number) => real.useNow(pageClock.every ?? every) };
});

const twoMachines = settings({
  machines: [
    { id: ME, name: "studio", address: "", key: "" },
    { id: OTHER, name: "laptop", address: "", key: "" },
  ],
});

const live = (records: AnyRecord[], ...rest: Parameters<typeof fleet> extends [AnyRecord[], ...infer R] ? R : never) => liveMachines(fleet(records, ...rest), records);

const records = [
  sample(ME, 2, { load: 0.5, mem: 16_300_000_000, disk: 26_800_000_000, sessions: 3 }),
  workspace(ME, "w1", "fix login"),
  terminal(ME, "t1", "w1"),
  session(ME, "s1", "w1", "t1", "idle"),
  terminal(ME, "t2", "w1"),
  session(ME, "s2", "w1", "t2", "waiting_for_you"),
  workspace(ME, "w2", "tidy readme"),
  terminal(ME, "t3", "w2"),
  session(ME, "s3", "w2", "t3", "working"),
  sample(OTHER, 9, { load: 1.4 }),
  workspace(OTHER, "w3", "far away"),
  terminal(OTHER, "t4", "w3", "unreachable"),
  session(OTHER, "s4", "w3", "t4", "unreachable"),
  terminal(OTHER, "t5", "w3", "unreachable"),
];

function show(extra: { connected?: boolean; here?: string } = {}) {
  const now = Date.now();
  let history = remember({}, [sample(ME, 1, { load: 0.2 }), sample(OTHER, 9, { load: 1.4 })], now - 10_000);
  history = remember(history, [sample(ME, 2, { load: 0.5 })], now - 4_000);
  return renderApp(<Machines machines={live(records, twoMachines, {}, [ME])} history={history} here={extra.here ?? ME} connected={extra.connected ?? true} />);
}

const card = (name: string) => screen.getByRole("article", { name });

afterEach(() => vi.unstubAllGlobals());

describe("Machines when its reads fail", () => {
  it("says it could not read which machine this is and which have room, instead of dropping This machine, the room and New task here without a word", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await renderApp(<Machines machines={live(records, twoMachines, {}, [ME])} history={{}} connected onCreate={() => {}} />);
    await waitFor(() => expect(screen.getAllByRole("alert").map((a) => a.textContent)).toEqual([expect.stringMatching(/^Could not read which machine this is: Can't reach the daemon/), expect.stringMatching(/^Could not read which machines have room: Can't reach the daemon/), expect.stringMatching(/^Could not read the storage: Can't reach the daemon/)]));
  });

  it("says nothing of this machine when it knows which it is", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new TypeError("Failed to fetch"))));
    await renderApp(<Machines machines={live(records, twoMachines, {}, [ME])} history={{}} here={ME} connected />);
    await waitFor(() => expect(screen.getByText(/^Could not read which machines have room: /)).toBeDefined());
    expect(screen.queryByText(/which machine this is/)).toBeNull();
  });
});

describe("Machines", () => {
  it("shows every machine as a card, this one marked, with its live numbers and when it was last heard", async () => {
    await show();
    expect(screen.getByRole("region", { name: "Machines" })).toBeDefined();
    const studio = card("studio");
    expect(within(studio).getByText("This machine")).toBeDefined();
    expect(within(studio).getByText("online").getAttribute("class")).not.toMatch(/emerald/);
    expect(within(studio).getByText(/heard 4 s ago/)).toBeDefined();
    expect(within(studio).getByText("0.50").getAttribute("class")).toContain("text-neutral-");
    expect(within(studio).getByRole("meter", { name: "Load per core" }).getAttribute("aria-valuenow")).toBe("0.5");
    expect(within(studio).getByRole("meter", { name: "Load per core" }).getAttribute("aria-valuetext")).toBe("0.50 load per core");
    expect(within(studio).getByText("16.3 GB")).toBeDefined();
    expect(within(studio).getByText("26.8 GB")).toBeDefined();
    expect(within(card("laptop")).queryByText("This machine")).toBeNull();
  });

  it("moves the time since a machine was last heard on, second by second", async () => {
    vi.useFakeTimers();
    try {
      await show();
      expect(within(card("studio")).getByText(/heard 4 s ago/)).toBeDefined();
      await act(() => vi.advanceTimersByTimeAsync(2_000));
      expect(within(card("studio")).getByText(/heard 6 s ago/)).toBeDefined();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows the version each machine runs and the release waiting on it, or that its version is unknown", async () => {
    const withVersion = { ...records[0], body: { ...records[0].body, version: "0.9.0", update_ready: "v0.9.1" } } as (typeof records)[number];
    await renderApp(<Machines machines={live([withVersion, ...records.slice(1)], twoMachines, {}, [ME])} history={{}} here={ME} connected />);
    expect(within(card("studio")).getByText("0.9.0")).toBeDefined();
    expect(within(card("studio")).getByText(/v0\.9\.1 waiting/)).toBeDefined();
    expect(within(card("laptop")).getByText(/version unknown/i)).toBeDefined();
    expect(within(card("laptop")).queryByText(/waiting/)).toBeNull();
  });

  it("says how many compiles wait for memory, and nothing when none do or the machine does not say", async () => {
    const showing = (fields: { compiles_waiting?: number }) => {
      const first = { ...records[0], body: { ...records[0].body, ...fields } } as (typeof records)[number];
      return renderApp(<Machines machines={live([first, ...records.slice(1)], twoMachines, {}, [ME])} history={{}} here={ME} connected />);
    };
    for (const [fields, line] of [
      [{ compiles_waiting: 2 }, "2 compiles wait for memory"],
      [{ compiles_waiting: 1 }, "1 compile waits for memory"],
      [{ compiles_waiting: 0 }, null],
      [{}, null],
    ] as const) {
      const { unmount } = await showing(fields);
      const shown = within(card("studio")).queryByText(/for memory/);
      expect(shown?.textContent ?? null).toBe(line);
      unmount();
    }
  });

  it("draws the load since the page opened, up to ten minutes, as a line saying its range", async () => {
    await show();
    const line = within(card("studio")).getByRole("img", { name: /load per core, last 1 min/i });
    expect(line.getAttribute("aria-label")).toMatch(/0\.20 to 0\.50/);
    expect(line.querySelector("polyline")?.getAttribute("points")?.split(" ")).toHaveLength(2);
  });

  it("counts the machine's terminals by state, the ones that need you first", async () => {
    await show();
    const states = within(card("studio")).getByRole("list", { name: "Terminals by state" });
    expect(within(states).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["1 needs you", "1 working", "1 ready"]);
  });

  it("counts the machine's workspaces and sessions as text beside a link to the Flow board, offline machines too", async () => {
    await show();
    expect(within(card("studio")).getByText("2 workspaces · 3 sessions").closest("a")).toBeNull();
    expect(within(card("studio")).getByRole("link", { name: "Open the Flow board" }).getAttribute("href")).toBe("/");
    expect(within(card("laptop")).getByText("1 workspace · 1 session").closest("a")).toBeNull();
    expect(within(card("laptop")).getByRole("link", { name: "Open the Flow board" }).getAttribute("href")).toBe("/");
    expect(within(card("studio")).queryByRole("list", { name: /Workspaces on/ })).toBeNull();
    expect(within(card("studio")).queryByRole("link", { name: /fix login/ })).toBeNull();
  });

  it("says a machine with no workspaces has none, still beside the link", async () => {
    await renderApp(<Machines machines={live([sample(ME, 1)], settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] }))} history={{}} here={ME} connected />);
    expect(within(card("studio")).getByText("0 workspaces · 0 sessions").closest("a")).toBeNull();
    expect(within(card("studio")).getByRole("link", { name: "Open the Flow board" }).getAttribute("href")).toBe("/");
  });

  it("says an offline machine's terminals are unreachable until it is heard from, and its numbers are its last", async () => {
    await show();
    const laptop = card("laptop");
    expect(within(laptop).getByText("offline")).toBeDefined();
    expect(within(laptop).getByText(/2 terminals unreachable until it is heard from/)).toBeDefined();
    expect(within(laptop).getByText(/last known/i)).toBeDefined();
    expect(within(laptop).queryByText(/heard .* ago/)).toBeNull();
  });

  it("says why an offline machine cannot be reached, and dials it again on Check now", async () => {
    let why = "it sent nothing for 15 s";
    let reached = false;
    const { reads } = fakeDaemon({
      [`/api/machines/${OTHER}/link`]: () => json(200, { online: false, why, ago_secs: why.startsWith("it sent") ? 3 : 0 }),
      [`/api/machines/${OTHER}/check`]: () => {
        why = "no answer within 5 s";
        return json(200, reached ? { reached: true, why: null } : { reached: false, why });
      },
    });
    const sent = () => reads.map((call) => `${call.method} ${call.url}`);
    await show();
    const laptop = card("laptop");
    expect(await within(laptop).findByText("it sent nothing for 15 s")).toBeDefined();
    expect(within(laptop).getByText(/3 s ago/)).toBeDefined();
    expect(within(card("studio")).queryByRole("button", { name: "Check now" })).toBeNull();
    expect(sent().some((s) => s.includes(ME) && !s.endsWith("/usage") && !s.endsWith("/storage"))).toBe(false);

    fireEvent.click(within(laptop).getByRole("button", { name: "Check now" }));
    expect(await within(laptop).findByText(/Still not reached/)).toBeDefined();
    expect(await within(laptop).findByText("no answer within 5 s")).toBeDefined();
    expect(sent()).toContain(`POST /api/machines/${OTHER}/check`);

    reached = true;
    fireEvent.click(within(laptop).getByRole("button", { name: "Check now" }));
    expect(await within(laptop).findByText(/Reached laptop just now/)).toBeDefined();
  });

  it("says the numbers stopped when the page lost the daemon", async () => {
    await show({ connected: false });
    expect(screen.getByText(/disconnected/i)).toBeDefined();
  });

  describe("settings", () => {
    const limited = settings({
      machines: twoMachines.machines,
      limits: { [ME]: { max_sessions: 4, max_load_per_core: 1.5, min_free_disk: 4_355_500_000 } },
    });

    it("gives each card a Settings link to its machine's page", async () => {
      await show();

      expect(within(card("studio")).getByRole("link", { name: "Settings" }).getAttribute("href")).toBe(`/settings/machines/${ME}`);
      expect(within(card("laptop")).getByRole("link", { name: "Settings" }).getAttribute("href")).toBe(`/settings/machines/${OTHER}`);
    });

    it("has no configuration controls: no limits, moves, remove, rename or Add machine", async () => {
      await renderApp(<Machines machines={live(records, limited)} history={{}} here={ME} connected onCreate={() => {}} />);

      expect(screen.queryByRole("button", { name: "Limits" })).toBeNull();
      expect(screen.queryByRole("button", { name: /in the coordinator order/ })).toBeNull();
      expect(screen.queryByRole("button", { name: "Remove from fleet" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Add machine" })).toBeNull();
      expect(within(card("studio")).queryByRole("button", { name: "studio" })).toBeNull();
      expect(within(card("studio")).getByRole("heading", { name: "studio" })).toBeDefined();
    });

    it("says Paused on the card of a machine whose session limit is 0, and on no other", async () => {
      const paused = settings({ ...limited, limits: { [ME]: { max_sessions: 0, max_load_per_core: 1.5, min_free_disk: 4_355_500_000 } } });
      await renderApp(<Machines machines={live(records, paused)} history={{}} here={ME} connected />);

      expect(within(card("studio")).getByText("Paused")).toBeDefined();
      expect(within(card("laptop")).queryByText("Paused")).toBeNull();
    });

    it("says nothing of a pause for a machine with room under its limits", async () => {
      await renderApp(<Machines machines={live(records, limited)} history={{}} here={ME} connected />);
      expect(screen.queryByText("Paused")).toBeNull();
    });

    it("keeps the status, the version and starting a task on each card", async () => {
      await renderApp(<Machines machines={live(records, limited, {}, [ME])} history={{}} here={ME} connected onCreate={() => {}} />);

      expect(within(card("studio")).getByText("online")).toBeDefined();
      expect(within(card("studio")).getByText("Version unknown")).toBeDefined();
      expect(within(card("studio")).getByRole("button", { name: /new task/i })).toBeDefined();
    });

    it("shows each machine's limits on its card, the disk to three decimals, or that it has none", async () => {
      await renderApp(<Machines machines={live(records, limited)} history={{}} here={ME} connected />);

      expect(within(card("studio")).getByText("At most 4 sessions · load 1.5 per core · 4.356 GB disk free")).toBeDefined();
      expect(within(card("laptop")).getByText("No limits")).toBeDefined();
    });

    describe("machine pause", () => {
      it("says Paused on the card of a paused machine, and keeps its limits as they are", async () => {
        const paused = settings({ ...limited, paused: [ME] });
        await renderApp(<Machines machines={live(records, paused)} history={{}} here={ME} connected />);

        expect(within(card("studio")).getByText("Paused")).toBeDefined();
        expect(within(card("studio")).getByText("At most 4 sessions · load 1.5 per core · 4.356 GB disk free")).toBeDefined();
        expect(within(card("laptop")).queryByText("Paused")).toBeNull();
      });
    });
  });

  describe("the coordinator order", () => {
    const laptopFirst = settings({
      machines: [
        { id: ME, name: "studio", address: "", key: "" },
        { id: OTHER, name: "laptop", address: "", key: "" },
      ],
      priority: [OTHER, ME],
    });
    const order = (given = laptopFirst, online?: string[]) => renderApp(<Machines machines={live(records, given, {}, online)} history={{}} here={ME} connected />);
    const names = () => screen.getAllByRole("article").map((a) => a.getAttribute("aria-label"));

    it("lists machines in priority order, listed ones before the rest", async () => {
      await order();

      expect(names()).toEqual(["laptop", "studio"]);
    });

    it("marks the machine that holds the coordinator role", async () => {
      await order(laptopFirst, [ME, OTHER]);

      expect(within(card("laptop")).getByText("Coordinator")).toBeDefined();
      expect(within(card("studio")).queryByText("Coordinator")).toBeNull();
      expect(within(card("laptop")).getByText("Coordinator order 1 of 2")).toBeDefined();
      expect(within(card("studio")).getByText("Coordinator order 2 of 2")).toBeDefined();
    });

    it("puts the badge on the machine that holds the role, not on the first of the order", async () => {
      await order(laptopFirst, [ME]);

      expect(within(card("laptop")).getByText("Coordinator order 1 of 2")).toBeDefined();
      expect(within(card("laptop")).queryByText("Coordinator")).toBeNull();
      expect(within(card("studio")).getByText("Coordinator")).toBeDefined();
    });
  });

  describe("room for the next task", () => {
    const bothOnline = [
      sample(ME, 2, { load: 0.5, sessions: 3 }),
      workspace(ME, "w1", "fix login"),
      terminal(ME, "t1", "w1"),
      session(ME, "s1", "w1", "t1", "idle"),
      sample(OTHER, 9, { load: 0.3, sessions: 1 }),
    ];
    const laptopPicked = { pick: OTHER, room: { [OTHER]: { kind: "pick" }, [ME]: { kind: "room" } }, reasons: [] };
    const asked: string[] = [];
    const answering = (preview: unknown) =>
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string) => {
          asked.push(url);
          return url === "/api/placements/preview" ? json(200, preview) : json(404, {});
        }),
      );
    const showRoom = async (preview: unknown = laptopPicked, given = twoMachines, online = [ME, OTHER], onCreate = vi.fn()) => {
      answering(preview);
      await renderApp(<Machines machines={live(bothOnline, given, {}, online)} history={{}} here={ME} connected onCreate={onCreate} />);
      return onCreate;
    };
    const head = () => screen.getByRole("region", { name: "Next task" });

    it("names the machine the daemon would choose, and marks its card", async () => {
      await showRoom();
      await waitFor(() => expect(head().textContent).toMatch(/laptop takes the next task/));
      expect(head().textContent).toMatch(/2 of 2 machines have room/);
      expect(within(card("laptop")).getByText("Foundry's pick")).toBeDefined();
      expect(within(card("studio")).getByText("Has room")).toBeDefined();
      expect(asked).toContain("/api/placements/preview");
    });

    it("shows the daemon's pick, not one the page works out itself", async () => {
      await showRoom({ pick: ME, room: { [ME]: { kind: "pick" }, [OTHER]: { kind: "room" } }, reasons: [] });
      await waitFor(() => expect(head().textContent).toMatch(/studio takes the next task/));
      expect(within(card("studio")).getByText("Foundry's pick")).toBeDefined();
    });

    it("says which limits keep a machine from the next task, and that a task would wait when none has room, in the daemon's words", async () => {
      await showRoom({
        pick: null,
        room: { [ME]: { kind: "full", over: ["sessions 3 at limit 3"] }, [OTHER]: { kind: "full", over: ["load 0.3 over limit 0.25"] } },
        reasons: ["studio: sessions 3 at limit 3", "laptop: load 0.3 over limit 0.25"],
      });
      await waitFor(() => expect(head().textContent).toMatch(/No machine has room/));
      expect(within(card("studio")).getByText("Full").parentElement?.textContent).toMatch(/sessions 3 at limit 3/);
      expect(within(card("laptop")).getByText("Full").parentElement?.textContent).toMatch(/load 0\.3 over limit 0\.25/);
      expect(within(head()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["studio: sessions 3 at limit 3", "laptop: load 0.3 over limit 0.25"]);
    });

    it("says a paused machine takes no new work, beside the reason it gives in the head", async () => {
      await showRoom({
        pick: null,
        room: { [ME]: { kind: "paused" }, [OTHER]: { kind: "full", over: ["load 0.3 over limit 0.25"] } },
        reasons: ["studio: paused", "laptop: load 0.3 over limit 0.25"],
      });
      await waitFor(() => expect(head().textContent).toMatch(/No machine has room/));
      expect(within(card("studio")).getByText("Paused").parentElement?.textContent).toMatch(/takes no new work/);
      expect(within(card("studio")).queryByText("Has room")).toBeNull();
      expect(within(card("laptop")).queryByText("Paused")).toBeNull();
      expect(within(head()).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["studio: paused", "laptop: load 0.3 over limit 0.25"]);
    });

    it("keeps the head's sentence but offers no New task button there, and starts a task on one machine from its card", async () => {
      const onCreate = await showRoom();
      await waitFor(() => expect(head().textContent).toMatch(/laptop takes the next task/));
      expect(within(head()).queryByRole("button")).toBeNull();
      expect(screen.queryByRole("button", { name: "New task, Foundry chooses the machine" })).toBeNull();
      fireEvent.click(within(card("studio")).getByRole("button", { name: "New task here on studio" }));
      expect(onCreate).toHaveBeenLastCalledWith(undefined);
      fireEvent.click(within(card("laptop")).getByRole("button", { name: "New task here on laptop" }));
      expect(onCreate).toHaveBeenLastCalledWith(OTHER);
    });

    it("offers no task on an offline machine, and says nothing of its room beyond that it is offline", async () => {
      await showRoom({ pick: ME, room: { [ME]: { kind: "pick" }, [OTHER]: { kind: "offline" } }, reasons: ["laptop: offline"] }, twoMachines, [ME]);
      await waitFor(() => expect(head().textContent).toMatch(/1 of 2 machines has room/));
      expect(within(card("laptop")).queryByRole("button", { name: /New task/ })).toBeNull();
      expect(within(card("laptop")).queryByText("Has room")).toBeNull();
      expect(within(card("studio")).getByText("Foundry's pick")).toBeDefined();
    });

    it("asks again when a machine's numbers change, and keeps the last answer on screen until the next arrives", async () => {
      let release: (r: Response) => void = () => {};
      let previews = 0;
      vi.stubGlobal(
        "fetch",
        vi.fn(async (url: string) => {
          if (url !== "/api/placements/preview") return json(404, {});
          previews += 1;
          return previews === 1 ? json(200, laptopPicked) : new Promise<Response>((resolve) => (release = resolve));
        }),
      );
      const busier = bothOnline.map((r) => (r.kind === "machine_sample" && r.owner === OTHER ? sample(OTHER, 10, { load: 0.9, sessions: 2 }) : r));
      function Flip() {
        const [records, setRecords] = useState(bothOnline);
        return (
          <>
            <button type="button" onClick={() => setRecords(busier)}>
              new numbers
            </button>
            <Machines machines={live(records, twoMachines, {}, [ME, OTHER])} history={{}} here={ME} connected />
          </>
        );
      }
      await renderApp(<Flip />);
      await waitFor(() => expect(head().textContent).toMatch(/laptop takes the next task/));
      fireEvent.click(screen.getByRole("button", { name: "new numbers" }));
      await waitFor(() => expect(previews).toBe(2));
      expect(head().textContent).toMatch(/laptop takes the next task/);
      expect(within(card("laptop")).getByText("Foundry's pick")).toBeDefined();
      release(json(200, { pick: ME, room: { [ME]: { kind: "pick" }, [OTHER]: { kind: "room" } }, reasons: [] }));
      await waitFor(() => expect(head().textContent).toMatch(/studio takes the next task/));
    });

    it("has no head while a daemon built before the preview cannot answer, and the cards still start tasks", async () => {
      vi.stubGlobal("fetch", vi.fn(async () => json(404, {})));
      await renderApp(<Machines machines={live(bothOnline, twoMachines, {}, [ME, OTHER])} history={{}} here={ME} connected onCreate={vi.fn()} />);
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(screen.queryByRole("region", { name: "Next task" })).toBeNull();
      expect(within(card("laptop")).getByRole("button", { name: "New task here on laptop" })).toBeDefined();
    });

    it("has no head and no pick for a fleet of one machine, whose card still starts a task", async () => {
      const onCreate = vi.fn();
      const one = settings({ machines: [{ id: ME, name: "studio", address: "", key: "" }] });
      await renderApp(<Machines machines={live(bothOnline.slice(0, 4), one, {}, [ME])} history={{}} here={ME} connected onCreate={onCreate} />);
      expect(screen.queryByRole("region", { name: "Next task" })).toBeNull();
      expect(within(card("studio")).queryByText("Foundry's pick")).toBeNull();
      fireEvent.click(within(card("studio")).getByRole("button", { name: "New task here on studio" }));
      expect(onCreate).toHaveBeenCalledWith(undefined);
    });
  });

  describe("utilisation", () => {
    const stubUsage = () => {
      const { reads } = fakeDaemon({});
      return () => reads.filter((call) => call.url.endsWith("/usage")).map((call) => `${call.method} ${call.url}`);
    };
    const rowNames = (region: HTMLElement) =>
      within(region)
        .getAllByRole("rowheader")
        .map((name) => name.closest('[role="row"]')!.getAttribute("aria-label"));

    it("charts the listed machines in the cards' order, and not an unlisted one", async () => {
      const sent = stubUsage();
      const ranked = settings({ machines: twoMachines.machines, priority: [OTHER, ME] });
      const view = live([...records, sample("machine-3", 1)], ranked);
      expect(view.map((m) => m.name).slice(0, 2)).toEqual(["studio", "laptop"]);
      await renderApp(<Machines machines={view} history={{}} here={ME} connected />);
      const region = await screen.findByRole("region", { name: "Utilisation" });
      await within(await within(region).findByRole("row", { name: "Fleet" })).findByText("No utilisation recorded in this range");
      expect([...sent()].sort()).toEqual([`POST /api/machines/${ME}/usage`, `POST /api/machines/${OTHER}/usage`]);
      expect(rowNames(region)).toEqual(["Fleet", "laptop", "studio"]);
    });

    it("charts this machine when it is not in the machine list", async () => {
      const sent = stubUsage();
      const listed = settings({ machines: [{ id: OTHER, name: "laptop", address: "", key: "" }] });
      const view = live([sample(ME, 1), sample(OTHER, 1)], listed, {}, undefined, ME);
      const mine = view.find((m) => m.id === ME)!;
      expect(mine.listed).toBe(false);
      await renderApp(<Machines machines={view} history={{}} here={ME} connected />);
      const region = await screen.findByRole("region", { name: "Utilisation" });
      await within(await within(region).findByRole("row", { name: "Fleet" })).findByText("No utilisation recorded in this range");
      expect([...sent()].sort()).toEqual([`POST /api/machines/${ME}/usage`, `POST /api/machines/${OTHER}/usage`]);
      expect(rowNames(region)).toEqual(["Fleet", "laptop", mine.name]);
    });
  });
});

describe("the placement preview's reads", () => {
  const before = [sample(ME, 2, { load: 0.5, disk: 80_000_000_000, sessions: 3 }), sample(OTHER, 9, { load: 0.3, disk: 90_000_000_000, sessions: 1 })];
  const answer = { pick: OTHER, room: { [OTHER]: { kind: "pick" }, [ME]: { kind: "room" } }, reasons: [] };
  let previews = 0;
  const counting = (status = 200) => {
    previews = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url !== "/api/placements/preview") return json(404, {});
        previews += 1;
        return status === 200 ? json(200, answer) : json(status, { error: "no such route" });
      }),
    );
  };
  const swap = (after: AnyRecord) => before.map((r) => (r.owner === after.owner ? after : r));
  type Fleet = { records: AnyRecord[]; given: typeof twoMachines; online: string[] };
  const start: Fleet = { records: before, given: twoMachines, online: [ME, OTHER] };
  function Resample({ after }: { after: Partial<Fleet> }) {
    const [fleetNow, setFleet] = useState(start);
    return (
      <>
        <button type="button" onClick={() => setFleet({ ...start, ...after })}>
          new sample
        </button>
        <Machines machines={live(fleetNow.records, fleetNow.given, {}, fleetNow.online)} history={{}} here={ME} connected />
      </>
    );
  }
  const resampled = async (after: Partial<Fleet>) => {
    counting();
    await renderApp(<Resample after={after} />);
    await waitFor(() => expect(screen.getByRole("region", { name: "Next task" }).textContent).toMatch(/laptop takes the next task/));
    expect(previews).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "new sample" }));
  };
  const settle = () => new Promise((resolve) => setTimeout(resolve, 50));

  it("does not ask again when a new sample moves only a machine's load and free disk", async () => {
    await resampled({ records: swap(sample(OTHER, 10, { load: 0.9, disk: 40_000_000_000, sessions: 1 })) });
    await settle();
    expect(previews).toBe(1);
  });

  it.each<[string, Partial<Fleet>]>([
    ["session count", { records: swap(sample(OTHER, 10, { load: 0.3, disk: 90_000_000_000, sessions: 2 })) }],
    ["status", { online: [ME] }],
    ["limits", { given: settings({ ...twoMachines, limits: { [OTHER]: { max_sessions: 0, max_load_per_core: 1.5, min_free_disk: 1_000_000_000 } } }) }],
  ])("asks once more when a machine's %s changes", async (_, after) => {
    await resampled(after);
    await waitFor(() => expect(previews).toBe(2));
    await settle();
    expect(previews).toBe(2);
  });

  it("asks again every PREVIEW_EVERY while the page is open, and not after it closes", async () => {
    vi.useFakeTimers();
    try {
      counting();
      const view = await renderApp(<Machines machines={live(before, twoMachines, {}, [ME, OTHER])} history={{}} here={ME} connected />);
      await act(() => vi.advanceTimersByTimeAsync(0));
      expect(previews).toBe(1);
      await act(() => vi.advanceTimersByTimeAsync(PREVIEW_EVERY - 1));
      expect(previews).toBe(1);
      await act(() => vi.advanceTimersByTimeAsync(1));
      expect(previews).toBe(2);
      view.unmount();
      await act(() => vi.advanceTimersByTimeAsync(PREVIEW_EVERY * 3));
      expect(previews).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([
    ["while the page is disconnected from the daemon", 200, false],
    ["once a daemon built before the preview answers 404", 404, true],
  ] as const)("does not ask again on the timer %s", async (_, status, connected) => {
    vi.useFakeTimers();
    try {
      counting(status);
      await renderApp(<Machines machines={live(before, twoMachines, {}, [ME, OTHER])} history={{}} here={ME} connected={connected} />);
      await act(() => vi.advanceTimersByTimeAsync(0));
      expect(previews).toBe(1);
      await act(() => vi.advanceTimersByTimeAsync(PREVIEW_EVERY * 3));
      expect(previews).toBe(1);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("the Vims pool card", () => {
  const vimsHost = { kind: "vims" as const, on: true, paused: false, login: "tomkaczocha", template: "t", gate_template: "g" };
  const statuses = (() => {
    const base = factoryStatus("p1", {}).p1;
    const host = { kind: "vims" as const, workspace: "r1-build", unreachable: false, workspaces: [{ name: "r1-build", role: "build", vcpu: 4, power: "running" as const }] };
    return { p1: { ...base, runs: [liveRun({ run: "r1", host })] } };
  })();

  it("sits after the machine cards while Vims is on", async () => {
    const withVims = { ...twoMachines, project_host: { p1: vimsHost } };
    await renderApp(<Machines machines={live(records, withVims, {}, [ME])} history={{}} here={ME} connected factory={statuses} settings={withVims} />);
    const cards = screen.getAllByRole("article").map((a) => a.getAttribute("aria-label"));
    expect(cards).toEqual(["studio", "laptop", "Vims"]);
    expect(within(card("Vims")).getByText("4 of 8 vCPU in use")).toBeDefined();
  });

  it("is not shown while Vims is off", async () => {
    const off = { ...twoMachines, project_host: { p1: { ...vimsHost, on: false } } };
    await renderApp(<Machines machines={live(records, off, {}, [ME])} history={{}} here={ME} connected factory={statuses} settings={off} />);
    expect(screen.queryByRole("article", { name: "Vims" })).toBeNull();
  });
});

describe("what fills each disk", () => {
  const at = () => Math.floor(Date.now() / 1000) - 24 * 60 - 30;
  const measured = (over: Partial<Measured> = {}): Measured => ({ at: at(), size: 500e9, worktrees: 60e9, build_files: 90e9, clones: 12.5e9, foundry: 2.5e9, other: 235e9, free: 100e9, unread: 0, ...over });
  const storage = (answer: Partial<StorageAnswer>) => () => json(200, { measured: null, workspaces: [], unclaimed: [], outside: [], ...answer } satisfies StorageAnswer);
  const both = [sample(ME, 1), sample(OTHER, 1)];
  const page = (online: string[], protocols?: Record<string, number>) => renderApp(<Machines machines={live(both, twoMachines, {}, online)} history={{}} here={ME} connected protocols={protocols} />);
  const asked = (reads: { url: string }[]) => reads.map((r) => r.url).filter((url) => url.endsWith("/storage"));
  function Leave() {
    const [online, setOnline] = useState([ME, OTHER]);
    return (
      <>
        <button type="button" onClick={() => setOnline([ME])}>
          laptop leaves
        </button>
        <Machines machines={live(both, twoMachines, {}, online)} history={{}} here={ME} connected />
      </>
    );
  }
  const minuteByMinute = () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    pageClock.every = 60_000;
  };
  afterEach(() => {
    vi.useRealTimers();
    pageClock.every = undefined;
  });

  it("shows the six parts as a bar and as text with sizes, their age, and the Storage link", async () => {
    fakeDaemon({ [`POST /api/machines/${ME}/storage`]: storage({ measured: measured() }) });
    await page([ME]);
    const studio = card("studio");
    expect(await within(studio).findByText("Measured 24 min ago")).toBeDefined();
    const legend = within(studio).getByRole("list", { name: "What fills the disk" });
    expect(within(legend).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Worktrees60.0 GB", "Build files90.0 GB", "Project clones12.5 GB", "Foundry2.5 GB", "Other235.0 GB", "Free100.0 GB"]);
    const bar = within(studio).getByRole("img", { name: "Disk by what fills it" });
    expect([...bar.children].map((part) => (part as HTMLElement).style.flexGrow)).toEqual(["60", "90", "12.5", "2.5", "235", "100"]);
    expect(within(studio).getByRole("link", { name: "Storage" }).getAttribute("href")).toBe(`/machines/${ME}/storage`);
  });

  it("shows the sizes and no bar when Other is not known", async () => {
    fakeDaemon({ [`POST /api/machines/${ME}/storage`]: storage({ measured: measured({ other: null }) }) });
    await page([ME]);
    const legend = await within(card("studio")).findByRole("list", { name: "What fills the disk" });
    expect(within(legend).getByText("60.0 GB")).toBeDefined();
    expect(within(card("studio")).queryByRole("img", { name: "Disk by what fills it" })).toBeNull();
  });

  it("reads Not measured yet before the first measurement", async () => {
    fakeDaemon({ [`POST /api/machines/${ME}/storage`]: storage({}) });
    await page([ME]);
    expect(await within(card("studio")).findByText("Not measured yet")).toBeDefined();
  });

  it("shows an offline machine its free disk and no bar, and asks it nothing", async () => {
    const { reads } = fakeDaemon({ [`POST /api/machines/${ME}/storage`]: storage({ measured: measured() }) });
    await page([ME]);
    await within(card("studio")).findByText("Measured 24 min ago");
    const laptop = card("laptop");
    expect(within(laptop).getByText("Disk free")).toBeDefined();
    expect(within(laptop).queryByRole("list", { name: "What fills the disk" })).toBeNull();
    expect(within(laptop).queryByText(/Not measured yet|Update this machine/)).toBeNull();
    expect(asked(reads)).toEqual([`/api/machines/${ME}/storage`]);
  });

  it("drops the bar, the sizes and their age when a measured machine goes offline, and keeps its free disk and the Storage link", async () => {
    const { reads } = fakeDaemon({ [`POST /api/machines/${OTHER}/storage`]: storage({ measured: measured() }) });
    await renderApp(<Leave />);
    await within(card("laptop")).findByRole("img", { name: "Disk by what fills it" });
    expect(within(card("laptop")).getByText("Measured 24 min ago")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "laptop leaves" }));
    const laptop = card("laptop");
    await within(laptop).findByText("offline");
    expect(within(laptop).queryByRole("img", { name: "Disk by what fills it" })).toBeNull();
    expect(within(laptop).queryByRole("list", { name: "What fills the disk" })).toBeNull();
    expect(within(laptop).queryByText(/^Measured /)).toBeNull();
    expect(within(laptop).getByText("Disk free")).toBeDefined();
    expect(within(laptop).getByRole("link", { name: "Storage" }).getAttribute("href")).toBe(`/machines/${OTHER}/storage`);
    expect(asked(reads).filter((url) => url.includes(OTHER))).toHaveLength(1);
  });

  it("tells an older machine by its protocol, and asks it nothing", async () => {
    const { reads } = fakeDaemon({ [`POST /api/machines/${ME}/storage`]: storage({ measured: measured() }) });
    await page([ME, OTHER], { [ME]: STORAGE_SINCE, [OTHER]: STORAGE_SINCE - 1 });
    expect(within(card("laptop")).getByText("Update this machine to see its storage.")).toBeDefined();
    await within(card("studio")).findByText("Measured 24 min ago");
    expect(asked(reads)).toEqual([`/api/machines/${ME}/storage`]);
  });

  it("asks each online machine once when the page opens, and again every 10 minutes", async () => {
    minuteByMinute();
    const { reads } = fakeDaemon({});
    await page([ME, OTHER], { [ME]: STORAGE_SINCE, [OTHER]: STORAGE_SINCE });
    await waitFor(() => expect(asked(reads).sort()).toEqual([`/api/machines/${ME}/storage`, `/api/machines/${OTHER}/storage`].sort()));
    await act(() => vi.advanceTimersByTimeAsync(9 * 60_000));
    expect(asked(reads)).toHaveLength(2);
    await act(() => vi.advanceTimersByTimeAsync(61_000));
    expect(asked(reads)).toHaveLength(4);
  });

  it("says it is loading until the machine answers, and only on a card that asks", async () => {
    let answer: (response: Response) => void = () => {};
    const slow = new Promise<Response>((resolve) => (answer = resolve));
    fakeDaemon({ [`POST /api/machines/${ME}/storage`]: () => slow });
    await page([ME]);
    expect((await within(card("studio")).findByRole("status")).textContent).toBe("Loading storage…");
    expect(within(card("laptop")).queryByText("Loading storage…")).toBeNull();
    await act(async () => answer(storage({ measured: measured() })()));
    expect(await within(card("studio")).findByText("Measured 24 min ago")).toBeDefined();
    expect(within(card("studio")).queryByRole("status")).toBeNull();
  });

  it("says why it could not read a machine's storage", async () => {
    fakeDaemon({ [`POST /api/machines/${ME}/storage`]: () => json(503, { error: "the machine did not answer" }) });
    await page([ME]);
    expect((await within(card("studio")).findByRole("alert")).textContent).toBe("Could not read the storage: the machine did not answer.");
    expect(within(card("studio")).queryByText("Loading storage…")).toBeNull();
  });

  it.each([
    ["the measurement", "Measured 24 min ago", () => measured()],
    ["Not measured yet", "Not measured yet", () => null],
  ])("keeps %s when a later read fails, says why, and clears it at the next good read", async (_, held, first) => {
    minuteByMinute();
    let answer = storage({ measured: first() });
    fakeDaemon({ [`POST /api/machines/${ME}/storage`]: () => answer() });
    await page([ME]);
    expect(await within(card("studio")).findByText(held)).toBeDefined();
    expect(within(card("studio")).queryByRole("alert")).toBeNull();
    answer = () => json(503, { error: "the machine did not answer" });
    await act(() => vi.advanceTimersByTimeAsync(601_000));
    expect((await within(card("studio")).findByRole("alert")).textContent).toBe("Could not read the storage: the machine did not answer.");
    expect(within(card("studio")).getByText(first() ? /^Measured 34 min ago$/ : held)).toBeDefined();
    answer = () => storage({ measured: measured() })();
    await act(() => vi.advanceTimersByTimeAsync(601_000));
    expect(await within(card("studio")).findByText("Measured 24 min ago")).toBeDefined();
    expect(within(card("studio")).queryByRole("alert")).toBeNull();
  });

  it("drops the failed read when the machine goes offline", async () => {
    fakeDaemon({ [`POST /api/machines/${OTHER}/storage`]: () => json(503, { error: "the machine did not answer" }) });
    await renderApp(<Leave />);
    expect(await within(card("laptop")).findByRole("alert")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "laptop leaves" }));
    await within(card("laptop")).findByText("offline");
    expect(within(card("laptop")).queryByText(/Could not read the storage/)).toBeNull();
  });
});
