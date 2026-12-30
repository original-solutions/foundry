import { Link, useRouterState } from "@tanstack/react-router";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useEffect, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { type FactoryStatus, type MachineHeld, type ProjectFactory, type ProjectHost, type VimsHost } from "./api";
import type { FactorySettings, HostKind } from "./generated/wire";
import { useComposerDraft } from "./composerDraft";
import { FactoryContext } from "./factory";
import { emptyState, fleet, type MachineView } from "./fleet";
import { HOSTS_SINCE, MIN_PROTOCOL } from "./generated/limits";
import { SettingsProjects } from "./SettingsProjects";
import { browserZone, slotText } from "./scheduleApi";
import { factoryStatus, heldUp, liveRun, ME, sample, session, settings, terminal, workspace } from "./test-fixtures";
import type { FactoryConfig } from "./generated/rest";
import { fakeDaemon, json, mockFetch, pageProps, renderApp, type Routes } from "./test-utils";

afterEach(() => vi.unstubAllGlobals());

const projects = [
  { id: "p1", name: "demo", repo: "/tmp/demo.git" },
  { id: "p2", name: "foundry", repo: "https://github.com/o/foundry.git" },
];
const off: ProjectFactory = { on: false, logins: [], login: "", paused: false, priority: "normal" };
const both: Record<string, ProjectFactory> = { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" }, p2: { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" } };

const machine = (id: string, name: string, status: MachineView["status"] = "online"): MachineView => ({ id, name, listed: true, status, sample: null, workspaces: [] });
const held = (logins: string[], over: Partial<MachineHeld> = {}): MachineHeld => ({ logins, skill: true, default: "bot", gateway: { key: true, management: false }, vims: null, ...over });

type Given = {
  factory?: Record<string, ProjectFactory> | undefined;
  held?: Record<string, MachineHeld>;
  machines?: MachineView[];
  vims?: VimsHost;
  projectHost?: Record<string, ProjectHost>;
  statuses?: Record<string, FactoryStatus>;
  fleetFactory?: FactorySettings;
};
let setGiven: (change: Partial<Given>) => void = () => {};

function Harness({ initial }: { initial: Given }) {
  const [given, set] = useState<Given>(initial);
  useEffect(() => {
    setGiven = (change) => set((g) => ({ ...g, ...change }));
  }, []);
  const state = {
    ...emptyState,
    synced: true,
    settings: settings({ projects, ...(given.vims && { host: { vims: given.vims } }), ...(given.projectHost && { project_host: given.projectHost }), ...(given.fleetFactory && { factory: given.fleetFactory }) }),
    held: given.held ?? {},
    factory: given.statuses,
  };
  return (
    <FactoryContext.Provider value={given.factory}>
      <SettingsProjects {...pageProps({ state, machines: given.machines ?? [] })} />
    </FactoryContext.Provider>
  );
}

const show = (given: Given = { factory: both }) => renderApp(<Harness initial={given} />);

const bar = () => screen.queryByRole("region", { name: "Unsaved changes" });
const block = (name: string) => screen.getByRole("rowgroup", { name });
const input = (label: string) => screen.getByLabelText(label) as HTMLInputElement;
const type = (label: string, value: string) => fireEvent.change(input(label), { target: { value } });
const openRuns = (name: string) => fireEvent.click(within(block(name)).getByRole("button", { name: `Runs for ${name}` }));
const openAdd = () => fireEvent.click(screen.getByRole("button", { name: "Add project" }));
const addClosed = () => expect(screen.queryByRole("dialog", { name: "Add project" })).toBeNull();
const flip = (name: string) => fireEvent.click(within(block(name)).getByRole("switch", { name: `Factory for ${name}` }));
const reads = (name: string) => String((within(block(name)).getByRole("switch", { name: `Factory for ${name}` }) as HTMLInputElement).checked);
const posts = <T extends { method: string }>(calls: T[]) => calls.filter((c) => c.method === "POST");
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

describe("SettingsProjects", () => {
  it("shows a block per project, with its repo as the settings show it and its factory controls as the context holds them", async () => {
    await show({ factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" } } });

    const first = block("demo");
    expect(first.id).toBe("project-p1");
    expect(block("foundry").id).toBe("project-p2");
    expect(within(first).getByText("/tmp/demo.git")).toBeDefined();
    expect(within(block("foundry")).getByText("https://github.com/o/foundry.git")).toBeDefined();
    expect((within(first).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(false);
    expect(input("GitHub logins for demo").value).toBe("bot");
    expect(screen.queryByLabelText("Pause claims for demo")).toBeNull();
    expect((within(block("foundry")).getByRole("switch", { name: "Factory for foundry" }) as HTMLInputElement).checked).toBe(false);
    expect(bar()).toBeNull();
  });

  it("says so when there are no projects, and still offers the Add form", async () => {
    mockFetch();
    await renderApp(
      <FactoryContext.Provider value={{}}>
        <SettingsProjects {...pageProps()} />
      </FactoryContext.Provider>,
    );
    expect(screen.getByText("No projects yet.")).toBeDefined();
    openAdd();
    expect(screen.getByLabelText("Name")).toBeDefined();
  });

  it("offers no factory controls before the settings arrive, so nothing is sent from a guess, and fetches nothing", async () => {
    const calls = mockFetch();
    await show({ factory: undefined });
    expect(within(block("demo")).queryByRole("switch")).toBeNull();
    expect(screen.queryByLabelText("Pause claims for demo")).toBeNull();
    expect(screen.queryByLabelText("GitHub logins for demo")).toBeNull();
    const placeholder = within(block("demo")).getByText("The factory setting shows once the daemon's settings arrive.");
    const row = placeholder.closest("tr")!;
    const spans = Array.from(row.querySelectorAll(":scope > td, :scope > th")).reduce((n, cell) => n + ((cell as HTMLTableCellElement).colSpan || 1), 0);
    expect(spans).toBe(screen.getByRole("table").querySelectorAll("colgroup > col").length);
    expect((placeholder as HTMLTableCellElement).colSpan).toBe(4);
    expect(calls).toHaveLength(0);
  });

  describe("the review bar", () => {
    it("takes the switch and the login of a project, each as old → new, and lists the switch once, with no pause claims", async () => {
      await show();
      flip("demo");
      type("GitHub logins for demo", "  robot ");

      const region = bar()!;
      expect(region.textContent).toContain("2 changes");
      expect(within(region).getAllByLabelText("demo factory")).toHaveLength(1);
      expect(within(region).getByLabelText("demo factory").textContent).toContain("demo factory on → off");
      expect(within(region).getByLabelText("demo logins").textContent).toContain("bot → robot");
      expect(within(region).queryByLabelText("demo pause claims")).toBeNull();
      expect(region.textContent).not.toContain("pause claims");
      expect(block("demo").querySelectorAll("[data-changed]")).toHaveLength(2);
      expect(block("foundry").querySelectorAll("[data-changed]")).toHaveLength(0);
    });

    it("lets a field put back to what is saved leave the bar", async () => {
      await show();
      flip("demo");
      expect(bar()).not.toBeNull();
      flip("demo");
      expect(bar()).toBeNull();
      type("GitHub logins for demo", "robot");
      type("GitHub logins for demo", " bot ");
      expect(bar()).toBeNull();
    });

    it("discards every edit", async () => {
      await show();
      flip("demo");
      type("GitHub logins for foundry", "x");
      fireEvent.click(screen.getByRole("button", { name: "Discard" }));
      expect(bar()).toBeNull();
      expect(input("GitHub logins for foundry").value).toBe("ops");
      expect((within(block("demo")).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(true);
    });

    it("sends one request per changed project, each the whole object, and the bar leaves", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }), json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: true } }));
      await show();
      flip("demo");
      flip("foundry");
      type("GitHub logins for demo", "bot ");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(posts(calls)).toEqual(
        expect.arrayContaining([
          { url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: true, logins: ["bot"] } },
          { url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } },
        ]),
      );
      act(() => setGiven({ factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" }, p2: { on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" } } }));
      await waitFor(() => expect(bar()).toBeNull());
    });

    it("shows what the daemon answered before the settings arrive, and builds the next save from it", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: true } }));
      await show();
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(reads("demo")).toBe("false");

      type("GitHub logins for demo", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["x"] });
    });

    it("drops a kept answer once the settings move off what they held, so they can go back to it", async () => {
      const calls = mockFetch(json(200, { factory: { on: false, logins: ["bot"], login: "bot", paused: false } }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false } }));
      await show();
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      act(() => setGiven({ factory: { ...both, p1: { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } }));
      act(() => setGiven({ factory: both }));
      expect((within(block("demo")).getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(true);

      type("GitHub logins for demo", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["x"] });
    });

    it("keeps the answer to the newest of two saves while the settings catch up to the first, and builds the next save from it", async () => {
      const a1 = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" as const };
      const a2 = { on: true, logins: ["x"], login: "x", paused: true, priority: "normal" as const };
      const calls = mockFetch(json(200, { factory: a1 }), json(200, { factory: a2 }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false } }));
      await show();
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      type("GitHub logins for demo", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      act(() => setGiven({ factory: { ...both, p1: a1 } }));
      expect(input("GitHub logins for demo").value).toBe("x");
      expect(bar()).toBeNull();

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(calls[2].body).toEqual({ on: true, paused: false, logins: ["x"] });

      act(() => setGiven({ factory: { ...both, p1: a2 } }));
      expect(reads("demo")).toBe("true");
      expect(input("GitHub logins for demo").value).toBe("x");
    });

    it("keeps the answer to a save still on its way when the settings catch up to the save before", async () => {
      let answer: (r: Response) => void = () => {};
      const later = new Promise<Response>((resolve) => (answer = resolve));
      const a1 = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" as const };
      const a2 = { on: true, logins: ["x"], login: "x", paused: true, priority: "normal" as const };
      const calls = mockFetch(json(200, { factory: a1 }), later as unknown as Response, json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false } }));
      await show();
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      type("GitHub logins for demo", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      act(() => setGiven({ factory: { ...both, p1: a1 } }));
      await act(async () => answer(json(200, { factory: a2 })));
      await waitFor(() => expect(bar()).toBeNull());
      expect(input("GitHub logins for demo").value).toBe("x");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(calls[2].body).toEqual({ on: true, paused: false, logins: ["x"] });
    });

    it("follows a change made elsewhere that reaches the page after its save took effect and before the answer", async () => {
      let answer: (r: Response) => void = () => {};
      const later = new Promise<Response>((resolve) => (answer = resolve));
      const a1 = { on: true, logins: ["bot"], login: "bot", paused: true, priority: "normal" as const };
      const elsewhere = { on: true, logins: ["ops2"], login: "ops2", paused: true, priority: "normal" as const };
      const calls = mockFetch(later as unknown as Response, json(200, { factory: { on: true, logins: ["ops2"], login: "ops2", paused: false } }));
      await show();
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      act(() => setGiven({ factory: { ...both, p1: a1 } }));
      act(() => setGiven({ factory: { ...both, p1: elsewhere } }));
      await act(async () => answer(json(200, { factory: a1 })));
      await waitFor(() => expect(bar()).toBeNull());
      expect(input("GitHub logins for demo").value).toBe("ops2");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["ops2"] });
    });

    it("never shows or sends the placeholder of an answer that says it is unreadable", async () => {
      const calls = mockFetch(json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: false } }), json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
      await show({ factory: { p1: { on: false, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(input("GitHub logins for demo").value).toBe("bot");
      expect(document.body.textContent).not.toContain("•••");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    });

    it("keeps the priority the project is held at, never the placeholder, when the answer is unreadable", async () => {
      const calls = mockFetch(
        json(200, { unreadable: true, factory: { on: true, logins: ["•••"], login: "•••", paused: true, priority: "•••" } }),
        json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "low" } }),
      );
      await show({ factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "low" } } });
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect((screen.getByLabelText("Priority for demo") as HTMLSelectElement).value).toBe("low");
      expect(document.body.textContent).not.toContain("•••");

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["bot"] });
      expect(JSON.stringify(calls.map((c) => c.body))).not.toContain("•••");
    });

    it("shows the login the coordinator picked after a blank login is saved", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["fac-default"], login: "fac-default", paused: false } }));
      await show({ factory: { p1: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "normal" } } });
      type("GitHub logins for demo", "");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(calls[0].body).toEqual({ on: true, paused: false });
      expect(input("GitHub logins for demo").value).toBe("fac-default");
    });

    it("keeps a login typed while a save is on its way, listed against what the save made the saved value", async () => {
      let answer: (r: Response) => void = () => {};
      const later = new Promise<Response>((resolve) => (answer = resolve));
      const calls = mockFetch(later as unknown as Response);
      await show();
      type("GitHub logins for demo", "robot");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      type("GitHub logins for demo", "robot2");
      await act(async () => answer(json(200, { factory: { on: true, logins: ["robot"], login: "robot", paused: false } })));

      await waitFor(() => expect(bar()?.textContent).toContain("robot → robot2"));
      expect(input("GitHub logins for demo").value).toBe("robot2");
      expect(input("GitHub logins for demo").closest("[data-row]")!.getAttribute("data-stale")).toBeNull();
      expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
      expect(screen.queryByRole("button", { name: "Look again" })).toBeNull();
    });

    it("shows a project's two logins as one comma-separated field, counts spacing as no edit, and saves a changed list in order", async () => {
      const machines = [machine("m1", "personal-mac"), machine("m2", "studio-mini")];
      const two: ProjectFactory = { on: true, logins: ["tomkaczocha", "rawphp"], login: "tomkaczocha", paused: false, priority: "normal" };
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["rawphp", "tomkaczocha"], login: "rawphp", paused: false } }));
      await show({ factory: { p1: two }, machines, held: { m1: held(["tomkaczocha"]), m2: held(["rawphp"]) } });
      expect(input("GitHub logins for demo").value).toBe("tomkaczocha, rawphp");
      const lines = within(block("demo")).getAllByTestId("coverage");
      expect(lines.map((l) => l.textContent)).toEqual(["tomkaczocha · held on personal-mac · not on studio-mini", "rawphp · held on studio-mini · not on personal-mac"]);

      type("GitHub logins for demo", "tomkaczocha,rawphp");
      expect(bar()).toBeNull();
      type("GitHub logins for demo", "  tomkaczocha   rawphp ");
      expect(bar()).toBeNull();

      type("GitHub logins for demo", "rawphp, tomkaczocha");
      expect(bar()!.textContent).toContain("tomkaczocha, rawphp → rawphp, tomkaczocha");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["rawphp", "tomkaczocha"] });
    });

    it("sends a blank login as none", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false } }));
      await show();
      type("GitHub logins for demo", "  ");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false });
    });

    it("builds each request from the newest context value plus the edits, not from what was there at the edit", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true } }));
      await show();
      flip("demo");
      act(() => setGiven({ factory: { ...both, p1: { on: true, logins: ["elsewhere"], login: "elsewhere", paused: false, priority: "normal" } } }));
      expect(input("GitHub logins for demo").value).toBe("elsewhere");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["elsewhere"] });
    });

    it("keeps a refused project in the bar with its reason beside its field, while another project's save leaves", async () => {
      const calls = mockFetch(json(409, { error: "no machine holds a token for robot" }), json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: true } }));
      await show();
      type("GitHub logins for demo", "robot");
      flip("foundry");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      act(() => setGiven({ factory: { ...both, p2: { on: true, logins: ["ops"], login: "ops", paused: true, priority: "normal" } } }));

      await waitFor(() => expect(bar()?.textContent).toContain("1 change"));
      expect(bar()?.textContent).toContain("demo logins");
      expect(bar()?.textContent).not.toContain("foundry factory");
      expect(within(block("demo")).getByText("no machine holds a token for robot")).toBeDefined();
      expect(input("GitHub logins for demo").value).toBe("robot");
      expect(within(block("foundry")).queryByText("no machine holds a token for robot")).toBeNull();
    });

    it("shows a refused switch-only change beside the Factory row, not the login, and keeps it in the bar", async () => {
      mockFetch(json(400, { error: "the repo is not a GitHub https URL" }));
      await show({ factory: { ...both, p1: off } });
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the repo is not a GitHub https URL");
      const row = within(block("demo")).getByRole("switch", { name: "Factory for demo" }).closest("[data-row]")!;
      expect(row.contains(message)).toBe(true);
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(message)).toBe(false);
      expect(bar()?.textContent).toContain("demo factory");
    });

    it("places a refusal by the field the daemon names, not beside the logins that were edited with it", async () => {
      mockFetch(json(409, { error: "cannot turn the fleet switch on while the host switch is on", field: "on" }));
      await show({ factory: { ...both, p1: off } });
      flip("demo");
      type("GitHub logins for demo", "robot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));

      const message = await within(block("demo")).findByText("cannot turn the fleet switch on while the host switch is on");
      const row = within(block("demo")).getByRole("switch", { name: "Factory for demo" }).closest("[data-row]")!;
      expect(row.contains(message)).toBe(true);
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(message)).toBe(false);
    });

    it("places a refusal that names the logins beside them, and one that names no field where the logins were edited", async () => {
      mockFetch(json(422, { error: "a login is letters, digits, - and _", field: "logins" }), json(422, { error: "no field named" }));
      await show({ factory: { ...both, p1: off } });
      flip("demo");
      type("GitHub logins for demo", "robot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const named = await within(block("demo")).findByText("a login is letters, digits, - and _");
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(named)).toBe(true);
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const unnamed = await within(block("demo")).findByText("no field named");
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(unnamed)).toBe(true);
    });

    it("shows a refused turn-off beside the Factory row", async () => {
      mockFetch(json(409, { error: "the factory is busy" }));
      await show();
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the factory is busy");
      expect(within(block("demo")).getByRole("switch", { name: "Factory for demo" }).closest("[data-row]")!.contains(message)).toBe(true);
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(message)).toBe(false);
    });

    it("places a refusal that names the pause in the Factory row, and one that names the priority in the Priority row", async () => {
      mockFetch(json(409, { error: "the pause is held elsewhere", field: "paused" }), json(409, { error: "the priority is held elsewhere", field: "priority" }));
      await show();
      type("GitHub logins for demo", "robot");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const paused = await within(block("demo")).findByText("the pause is held elsewhere");
      expect(within(block("demo")).getByRole("switch", { name: "Factory for demo" }).closest("[data-row]")!.contains(paused)).toBe(true);
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(paused)).toBe(false);

      fireEvent.change(screen.getByLabelText("Priority for demo"), { target: { value: "high" } });
      fireEvent.click(screen.getByRole("button", { name: /^Save \d+ changes$/ }));
      const priority = await within(block("demo")).findByText("the priority is held elsewhere");
      expect(screen.getByLabelText("Priority for demo").closest("[data-row]")!.contains(priority)).toBe(true);
    });

    it("marks a row whose value changed elsewhere since it was edited, and asks for a look before it sends", async () => {
      const calls = mockFetch();
      await show();
      type("GitHub logins for demo", "robot");
      act(() => setGiven({ factory: { ...both, p1: { on: true, logins: ["ops2"], login: "ops2", paused: false, priority: "normal" } } }));

      const row = input("GitHub logins for demo").closest("[data-row]")!;
      expect(row.getAttribute("data-stale")).toBe("true");
      expect(row.textContent).toContain("This changed elsewhere, to ops2, since you edited it.");
      fireEvent.click(screen.getByRole("button", { name: "Look again" }));
      expect(calls).toHaveLength(0);
      expect(row.getAttribute("data-stale")).toBeNull();
      expect(screen.getByRole("button", { name: "Save 1 change" })).toBeDefined();
    });
  });

  describe("priority", () => {
    const select = (name: string) => screen.getByLabelText(`Priority for ${name}`) as HTMLSelectElement;
    const choose = (name: string, value: string) => fireEvent.change(select(name), { target: { value } });

    it("shows the stored priority, Normal for a project with none, and says what it does", async () => {
      await show({ factory: { p1: { ...both.p1, priority: "low" }, p2: { on: true, logins: ["ops"], login: "ops", paused: false } as ProjectFactory } });
      expect(select("demo").value).toBe("low");
      expect(select("foundry").value).toBe("normal");
      expect(Array.from(select("demo").options).map((o) => [o.value, o.text])).toEqual([
        ["high", "High"],
        ["normal", "Normal"],
        ["low", "Low"],
      ]);
      expect(screen.getByText("Priority: a free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.")).toBeDefined();
      expect(bar()).toBeNull();
    });

    it("labels the select with a visible Priority column header", async () => {
      await show();
      expect(screen.getByRole("columnheader", { name: "Priority" })).toBeDefined();
      expect(within(block("demo")).getByRole("combobox", { name: "Priority for demo" })).toBe(select("demo"));
    });

    it("marks a priority that moved elsewhere and names it as the bar does", async () => {
      await show();
      choose("demo", "low");
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, priority: "high" } } }));
      const row = select("demo").closest("[data-row]")!;
      expect(row.hasAttribute("data-stale")).toBe(true);
      expect(row.textContent).toContain("This changed elsewhere, to High, since you edited it.");
    });

    it("marks the block changed and lists the change in the bar, and puts it back out when set to what is saved", async () => {
      await show();
      choose("demo", "high");
      expect(bar()!.textContent).toContain("1 change");
      expect(within(bar()!).getByLabelText("demo priority").textContent).toContain("Normal → High");
      expect(select("demo").closest("[data-row]")!.hasAttribute("data-changed")).toBe(true);
      choose("demo", "normal");
      expect(bar()).toBeNull();
    });

    it("sends the priority with the other edited fields on Save", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "high" } }));
      await show();
      choose("demo", "high");
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["bot"], priority: "high" });
    });

    it("sends no priority when only the switch or the login changed", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: true, priority: "low" } }), json(200, { factory: { on: true, logins: ["x"], login: "x", paused: false, priority: "low" } }));
      await show({ factory: { ...both, p1: { ...both.p1, priority: "low" }, p2: { ...both.p2, priority: "low" } } });
      flip("demo");
      type("GitHub logins for foundry", "x");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      for (const call of posts(calls) as unknown as { body: object }[]) expect("priority" in call.body).toBe(false);
    });

    it("keeps the new value shown after an accepted save while the context still holds the old one", async () => {
      mockFetch(json(200, { factory: { on: true, logins: ["bot"], login: "bot", paused: false, priority: "high" } }));
      await show();
      choose("demo", "high");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(select("demo").value).toBe("high");
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, priority: "high" } } }));
      expect(select("demo").value).toBe("high");
    });

    it("shows a refused priority-only save beside Priority and keeps the edit", async () => {
      mockFetch(json(409, { error: "the factory is busy" }));
      await show();
      choose("demo", "low");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the factory is busy");
      expect(select("demo").closest("[data-row]")!.contains(message)).toBe(true);
      expect(select("demo").value).toBe("low");
      expect(bar()?.textContent).toContain("demo priority");
    });
  });

  describe("the retired arbiter login", () => {
    const ARB = "foundry-arbiter";

    it("has no Arbiter column or field, and shows a project's stored arbiter nowhere", async () => {
      await show({ factory: { ...both, p1: { ...both.p1, arbiter: ARB } } });
      const headers = screen.getAllByRole("columnheader").map((h) => h.textContent);
      expect(headers).not.toContain("Arbiter");
      expect(screen.queryByRole("textbox", { name: /arbiter/i })).toBeNull();
      expect(document.body.textContent).not.toContain(ARB);
      expect(bar()).toBeNull();
    });

    it("sends no arbiter login for a project that holds one", async () => {
      const calls = mockFetch(json(200, { factory: { ...both.p1, arbiter: ARB, paused: true } }));
      await show({ factory: { ...both, p1: { ...both.p1, arbiter: ARB } } });
      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: true, logins: ["bot"] });
    });

    it("shows a refusal an older daemon names the arbiter in beside the field that was edited", async () => {
      mockFetch(json(422, { error: "the arbiter must not be one of the project's GitHub logins", field: "arbiter" }));
      await show();
      type("GitHub logins for demo", "bot, ops");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));

      const message = await within(block("demo")).findByText("the arbiter must not be one of the project's GitHub logins");
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(message)).toBe(true);
      expect(bar()?.textContent).toContain("demo logins");
    });
  });

  describe("director", () => {
    const DIR = "foundry-director";
    const director = (name: string) => input(`Director login for ${name}`);
    const help = "Only for rulings on review-gate findings: the GitHub login the Director posts them under. Answers and retries need no login. It needs write access to the repo. It must not be one of the project's GitHub logins or an instructor.";

    it("shows a Director column after GitHub logins with what it does, and each project's login, blank for none", async () => {
      await show({ factory: { ...both, p1: { ...both.p1, director: DIR } } });
      const headers = screen.getAllByRole("columnheader").map((h) => h.textContent);
      expect(headers.indexOf("Director")).toBe(headers.indexOf("GitHub logins") + 1);
      expect(screen.getByRole("columnheader", { name: "Director" }).getAttribute("title")).toBe(help);
      expect(within(block("demo")).getByRole("textbox", { name: "Director login for demo" })).toBe(director("demo"));
      expect(director("demo").value).toBe(DIR);
      expect(director("foundry").value).toBe("");
      expect(bar()).toBeNull();
    });

    it("waits in the bar as the project's director, and leaves it when put back to what is saved", async () => {
      await show();
      type("Director login for demo", ` ${DIR} `);
      expect(bar()!.textContent).toContain("1 change");
      expect(within(bar()!).getByLabelText("demo director").textContent).toContain(`(none) → ${DIR}`);
      expect(director("demo").closest("[data-row]")!.hasAttribute("data-changed")).toBe(true);
      type("Director login for demo", " ");
      expect(bar()).toBeNull();
    });

    it("sends the director only when it changed, and a blank as none", async () => {
      const calls = mockFetch(
        json(200, { factory: { ...both.p1, director: DIR } }),
        json(200, { factory: { ...both.p1, director: DIR, paused: true } }),
        json(200, { factory: { ...both.p1, paused: true } }),
      );
      await show();
      type("Director login for demo", DIR);
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], director: DIR });
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, director: DIR } } }));
      await waitFor(() => expect(bar()).toBeNull());

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect("director" in (posts(calls)[1] as unknown as { body: object }).body).toBe(false);
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, director: DIR, paused: true } } }));
      await waitFor(() => expect(bar()).toBeNull());

      type("Director login for demo", "");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(posts(calls)[2]).toMatchObject({ body: { on: true, paused: true, logins: ["bot"], director: "" } });
    });

    it("keeps the new login shown after an accepted save while the context still holds the old one", async () => {
      mockFetch(json(200, { factory: { ...both.p1, director: DIR } }));
      await show();
      type("Director login for demo", DIR);
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(bar()).toBeNull());
      expect(director("demo").value).toBe(DIR);
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, director: DIR } } }));
      expect(director("demo").value).toBe(DIR);
    });

    it("shows a refusal that names the director beside it, not the logins, and keeps the edit in the bar", async () => {
      const refusal = "The instructors in .dw/config.yml could not be read, so the Director login was not saved.";
      mockFetch(json(422, { error: refusal, field: "director" }));
      await show();
      type("Director login for demo", DIR);
      type("GitHub logins for demo", "bot, ops");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));

      const message = await within(block("demo")).findByText(refusal);
      expect(director("demo").closest("[data-row]")!.contains(message)).toBe(true);
      expect(input("GitHub logins for demo").closest("[data-row]")!.contains(message)).toBe(false);
      expect(director("demo").value).toBe(DIR);
      expect(bar()?.textContent).toContain("demo director");
    });
  });

  describe("allowed machines", () => {
    const fleetOf = [machine("m1", "mini"), machine("m2", "studio", "offline"), machine("m3", "tower")];
    const limited = (ids: string[]) => ({ ...both, p1: { ...both.p1, machines: ids } });
    const group = (name: string) => within(block(name)).getByRole("group", { name: `Allowed machines for ${name}` });
    const boxes = (name: string) => within(group(name)).getAllByRole<HTMLInputElement>("checkbox");
    const box = (name: string, label: string) => within(group(name)).getByRole<HTMLInputElement>("checkbox", { name: label });
    const chosen = (name: string) => within(block(name)).getByTestId("allowed-machines").textContent;
    const labels = (name: string) => boxes(name).map((b) => b.closest("label")!.textContent);

    it("lists every machine of the fleet, offline ones included, and reads Any machine when none is chosen", async () => {
      await show({ factory: both, machines: [...fleetOf, { ...machine("m4", "gone"), listed: false }] });
      openRuns("demo");
      expect(within(block("demo")).getByText("Allowed machines")).toBeDefined();
      expect(within(block("demo")).getByText("Only these machines build this project and run its gate. When none of them can take an issue, it waits, and it does not overflow to Vims. A run already going keeps its machine.")).toBeDefined();
      expect(labels("demo")).toEqual(["mini", "studio", "tower"]);
      expect(boxes("demo").some((b) => b.checked)).toBe(false);
      expect(chosen("demo")).toBe("Any machine");
      expect(bar()).toBeNull();
    });

    it("shows the machines chosen, for a repo on GitHub and one that is not", async () => {
      await show({ factory: { ...limited(["m3", "m1"]), p2: { ...both.p2, machines: ["m2"] } }, machines: fleetOf });
      openRuns("demo");
      openRuns("foundry");
      expect(chosen("demo")).toBe("mini, tower");
      expect([box("demo", "mini").checked, box("demo", "studio").checked, box("demo", "tower").checked]).toEqual([true, false, true]);
      expect(chosen("foundry")).toBe("studio");
      expect(bar()).toBeNull();
    });

    it("waits in the bar by the machines' names, keeps the project open, and leaves the bar when put back", async () => {
      await show({ factory: both, machines: fleetOf });
      openRuns("demo");
      fireEvent.click(box("demo", "tower"));
      fireEvent.click(box("demo", "mini"));
      expect(bar()!.textContent).toContain("1 change");
      expect(within(bar()!).getByLabelText("demo allowed machines").textContent).toContain("Any machine → mini, tower");
      expect(group("demo").closest("[data-row]")!.hasAttribute("data-changed")).toBe(true);
      expect(within(block("demo")).getByRole<HTMLButtonElement>("button", { name: "Runs for demo" }).disabled).toBe(true);
      fireEvent.click(box("demo", "mini"));
      fireEvent.click(box("demo", "tower"));
      expect(bar()).toBeNull();
    });

    it("sends the list only when it changed, and an emptied one as no list", async () => {
      const calls = mockFetch(
        json(200, { factory: { ...both.p1, machines: ["m1"] } }),
        json(200, { factory: { ...both.p1, machines: ["m1"], paused: true } }),
        json(200, { factory: { ...both.p1, paused: true } }),
      );
      await show({ factory: both, machines: fleetOf });
      openRuns("demo");
      fireEvent.click(box("demo", "mini"));
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(calls[0].body).toEqual({ on: true, paused: false, logins: ["bot"], machines: ["m1"] });
      await waitFor(() => expect(bar()).toBeNull());
      expect(chosen("demo")).toBe("mini");
      act(() => setGiven({ factory: limited(["m1"]) }));

      flip("demo");
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect("machines" in (posts(calls)[1] as unknown as { body: object }).body).toBe(false);
      act(() => setGiven({ factory: { ...both, p1: { ...both.p1, machines: ["m1"], paused: true } } }));
      await waitFor(() => expect(bar()).toBeNull());

      fireEvent.click(box("demo", "mini"));
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(3));
      expect(posts(calls)[2]).toMatchObject({ body: { on: true, paused: true, logins: ["bot"], machines: [] } });
    });

    it("keeps a machine that left the fleet in the list until it is unticked, and never reads it as Any machine", async () => {
      await show({ factory: limited(["gone-id"]), machines: fleetOf });
      openRuns("demo");
      expect(chosen("demo")).toBe("gone-id (no longer in the fleet)");
      expect(labels("demo")).toEqual(["mini", "studio", "tower", "gone-id (no longer in the fleet)"]);
      fireEvent.click(box("demo", "gone-id (no longer in the fleet)"));
      expect(chosen("demo")).toBe("Any machine");
      expect(within(bar()!).getByLabelText("demo allowed machines").textContent).toContain("gone-id (no longer in the fleet) → Any machine");
      expect(labels("demo")).toHaveLength(4);
    });

    it("shows a refusal that names the machines beside them, not the logins, and keeps the edit", async () => {
      const refusal = "no machine studio is in the fleet";
      mockFetch(json(422, { error: refusal, field: "machines" }));
      await show({ factory: both, machines: fleetOf });
      openRuns("demo");
      fireEvent.click(box("demo", "studio"));
      type("GitHub logins for demo", "bot, ops");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      const message = await within(block("demo")).findByText(refusal);
      expect(group("demo").closest("[data-row]")!.contains(message)).toBe(true);
      expect(box("demo", "studio").checked).toBe(true);
    });

    it("says when the list changed elsewhere since it was edited", async () => {
      await show({ factory: both, machines: fleetOf });
      openRuns("demo");
      fireEvent.click(box("demo", "mini"));
      act(() => setGiven({ factory: limited(["m3"]) }));
      expect(await within(block("demo")).findByText("This changed elsewhere, to tower, since you edited it.")).toBeDefined();
    });
  });

  describe("leaving", () => {
    function WayOut() {
      const path = useRouterState({ select: (s) => s.location.pathname });
      return (
        <>
          <output aria-label="Path">{path}</output>
          <Link to="/settings/$category" params={{ category: "projects" }}>
            In
          </Link>
          <Link to="/settings">Away</Link>
          <Harness initial={{ factory: both }} />
        </>
      );
    }
    async function opened() {
      await renderApp(<WayOut />);
      fireEvent.click(screen.getByRole("link", { name: "In" }));
      await waitFor(() => expect(path()).toBe("/settings/projects"));
    }
    const path = () => screen.getByRole("status", { name: "Path" }).textContent;

    it("asks before leaving with an unsaved edit, and Cancel stays with the edit", async () => {
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      await opened();
      type("GitHub logins for demo", "robot");

      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      expect(path()).toBe("/settings/projects");
      expect(input("GitHub logins for demo").value).toBe("robot");

      confirm.mockReturnValue(true);
      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(path()).toBe("/settings"));
      confirm.mockRestore();
    });

    it("leaves without asking when nothing is unsaved", async () => {
      const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
      await opened();
      fireEvent.click(screen.getByRole("link", { name: "Away" }));
      await waitFor(() => expect(path()).toBe("/settings"));
      expect(confirm).not.toHaveBeenCalled();
      confirm.mockRestore();
    });
  });

  describe("Add", () => {
    const nameField = () => input("Name");
    const repoField = () => input("Repo URL");
    const addButton = () => screen.getByRole("button", { name: "Add" }) as HTMLButtonElement;
    const fill = (name: string, repo: string) => {
      fireEvent.change(nameField(), { target: { value: name } });
      fireEvent.change(repoField(), { target: { value: repo } });
    };

    it("keeps Add disabled until both a name and a repo URL are typed", async () => {
      await show();
      openAdd();
      expect(addButton().disabled).toBe(true);
      fireEvent.change(nameField(), { target: { value: "api" } });
      expect(addButton().disabled).toBe(true);
      fireEvent.change(repoField(), { target: { value: "   " } });
      expect(addButton().disabled).toBe(true);
      fireEvent.change(repoField(), { target: { value: "git@github.com:o/api.git" } });
      expect(addButton().disabled).toBe(false);
      fireEvent.change(nameField(), { target: { value: "   " } });
      expect(addButton().disabled).toBe(true);
    });

    it("picks the new project in a task box first shown after the add, as when the page was loaded on Settings", async () => {
      mockFetch(json(201, { id: "p9" }));
      function Box() {
        return <output aria-label="Picked">{useComposerDraft("board-task")[0].projectId}</output>;
      }
      function Later() {
        const [shown, setShown] = useState(false);
        return shown ? <Box /> : <button onClick={() => setShown(true)}>Show the box</button>;
      }
      await renderApp(
        <>
          <Later />
          <FactoryContext.Provider value={both}>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </FactoryContext.Provider>
        </>,
      );
      openAdd();
      fill("api", "git@github.com:o/api.git");
      fireEvent.click(addButton());
      await waitFor(addClosed);

      fireEvent.click(screen.getByRole("button", { name: "Show the box" }));
      expect(screen.getByRole("status", { name: "Picked" }).textContent).toBe("p9");
    });

    it("posts the name and repo under a new id at once, with no bar, then clears the form and picks the new project in the task box", async () => {
      const calls = mockFetch(json(201, { id: "p9" }));
      function Draft() {
        return <output aria-label="Picked">{useComposerDraft("task")[0].projectId}</output>;
      }
      await renderApp(
        <>
          <Draft />
          <FactoryContext.Provider value={both}>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </FactoryContext.Provider>
        </>,
      );
      openAdd();
      expect(bar()).toBeNull();
      fill(" api ", "git@github.com:o/api.git");
      expect(bar()).toBeNull();
      fireEvent.click(addButton());

      await waitFor(addClosed);
      expect(calls).toEqual([{ url: "/api/projects", method: "POST", body: { name: "api", repo: "git@github.com:o/api.git", id: expect.stringMatching(uuid) } }]);
      expect(screen.getByRole("status", { name: "Picked" }).textContent).toBe("p9");
      openAdd();
      expect(nameField().value).toBe("");
      expect(repoField().value).toBe("");
    });

    it("sends an add again under the same id after an answer that came too late, and under a new one once the typing changes", async () => {
      const late = () => json(504, { error: "no answer from studio, the acting coordinator, in time" });
      const calls = mockFetch(late(), late(), json(201, { id: "p9" }), json(201, { id: "p10" }));
      await show();
      openAdd();

      fill("api", "/srv/api.git");
      fireEvent.click(addButton());
      await screen.findByRole("alert");
      fireEvent.click(addButton());
      await waitFor(() => expect(calls).toHaveLength(2));
      await waitFor(() => expect(addButton().disabled).toBe(false));
      fireEvent.change(nameField(), { target: { value: "api2" } });
      fireEvent.click(addButton());
      await waitFor(addClosed);
      openAdd();
      fill("web", "/srv/web.git");
      fireEvent.click(addButton());
      await waitFor(() => expect(calls).toHaveLength(4));

      const ids = calls.map((call) => (call.body as { id: string }).id);
      expect(ids[1]).toBe(ids[0]);
      expect(ids[2]).not.toBe(ids[1]);
      expect(ids[3]).not.toBe(ids[2]);
    });

    it("keeps Add disabled while the request is pending", async () => {
      let answer: (response: Response) => void = () => {};
      vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>((resolve) => (answer = resolve))));
      await show();
      openAdd();
      fill("api", "/srv/api.git");
      fireEvent.click(addButton());
      await waitFor(() => expect(addButton().disabled).toBe(true));
      answer(json(201, { id: "p9" }));
      await waitFor(addClosed);
    });

    it("shows a 409's error in the form and keeps what was typed", async () => {
      mockFetch(json(409, { error: 'a project named "demo" already exists' }));
      await show();
      openAdd();
      fill("Demo", "/srv/demo2.git");
      fireEvent.click(addButton());

      expect((await screen.findByRole("alert")).textContent).toBe('a project named "demo" already exists');
      expect(nameField().value).toBe("Demo");
      expect(repoField().value).toBe("/srv/demo2.git");
    });

    it("clears a refused add's error when the next add goes through", async () => {
      mockFetch(json(409, { error: 'a project named "demo" already exists' }), json(201, { id: "p9" }));
      await show();
      openAdd();
      fill("demo", "/srv/demo2.git");
      fireEvent.click(addButton());
      await screen.findByRole("alert");
      fireEvent.change(nameField(), { target: { value: "demo2" } });
      fireEvent.click(addButton());
      await waitFor(addClosed);
      expect(screen.queryByRole("alert")).toBeNull();
    });

    it("shows a 422's error in the form and keeps what was typed", async () => {
      mockFetch(json(422, { error: "a repo URL holds no spaces, tabs, line breaks or NULs" }));
      await show();
      openAdd();
      fill("api", "/srv/my repo.git");
      fireEvent.click(addButton());
      expect((await screen.findByRole("alert")).textContent).toMatch(/no spaces/);
      expect(repoField().value).toBe("/srv/my repo.git");
    });
  });

  describe("Remove", () => {
    const trigger = (name: string) => within(block(name)).getByRole("button", { name: `More for ${name}` });
    const more = (name: string) => {
      fireEvent.pointerDown(trigger(name));
      fireEvent.click(trigger(name));
    };
    const menuOf = (name: string) => screen.queryByRole("dialog", { name: `More for ${name}` });
    const inMenu = (name: string) => within(menuOf(name)!);
    const removeAndConfirm = (name: string) => {
      more(name);
      fireEvent.click(inMenu(name).getByRole("button", { name: `Remove ${name}` }));
      fireEvent.click(inMenu(name).getByRole("button", { name: "Remove from every machine" }));
    };

    it("asks once more before it removes, and sends nothing when cancelled", async () => {
      const calls = mockFetch();
      await show();
      more("foundry");
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Remove foundry" }));
      expect(inMenu("foundry").getByRole("button", { name: "Remove from every machine" })).toBeDefined();
      expect(menuOf("demo")).toBeNull();
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Cancel" }));

      expect(inMenu("foundry").getByRole("button", { name: "Remove foundry" })).toBeDefined();
      expect(calls).toEqual([]);
    });

    it("keeps a pending confirm to its own project, and drops it when another project's menu opens", async () => {
      const calls = mockFetch();
      await show();
      more("foundry");
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Remove foundry" }));
      more("demo");
      expect(menuOf("foundry")).toBeNull();
      expect(inMenu("demo").getByRole("button", { name: "Remove demo" })).toBeDefined();
      expect(inMenu("demo").queryByRole("button", { name: "Remove from every machine" })).toBeNull();
      more("foundry");
      expect(menuOf("demo")).toBeNull();
      expect(inMenu("foundry").getByRole("button", { name: "Remove foundry" })).toBeDefined();
      expect(inMenu("foundry").queryByRole("button", { name: "Remove from every machine" })).toBeNull();
      expect(calls).toEqual([]);
    });

    it("closes a menu clicked again, and reopens it without the confirm left pending", async () => {
      const calls = mockFetch();
      await show();
      more("foundry");
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Remove foundry" }));
      more("foundry");
      expect(trigger("foundry").getAttribute("aria-expanded")).toBe("false");
      expect(menuOf("foundry")).toBeNull();
      more("foundry");
      expect(inMenu("foundry").getByRole("button", { name: "Remove foundry" })).toBeDefined();
      expect(inMenu("foundry").queryByRole("button", { name: "Remove from every machine" })).toBeNull();
      expect(calls).toEqual([]);
    });

    it("moves focus into an opened menu, and closes it on Escape or a press elsewhere without toggling the row", async () => {
      mockFetch();
      await show();
      more("foundry");
      expect(document.activeElement).toBe(inMenu("foundry").getByRole("button", { name: "Rename foundry" }));
      fireEvent.keyDown(document.activeElement!, { key: "Escape" });
      expect(menuOf("foundry")).toBeNull();
      await waitFor(() => expect(document.activeElement).toBe(trigger("foundry")));
      more("foundry");
      await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
      fireEvent.pointerDown(document.body);
      fireEvent.click(document.body);
      expect(menuOf("foundry")).toBeNull();
      more("foundry");
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Remove foundry" }).parentElement!);
      expect(within(block("foundry")).getByRole("button", { name: "Runs for foundry" }).getAttribute("aria-expanded")).toBe("false");
    });

    it("posts a remove for that project once confirmed, at once and outside the bar", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show();
      flip("demo");
      removeAndConfirm("foundry");
      await waitFor(() => expect(calls).toEqual([{ url: "/api/projects/p2/remove", method: "POST", body: undefined }]));
      expect(bar()?.textContent).toContain("1 change");
    });

    it("shows a 409 beside that project", async () => {
      mockFetch(json(409, { error: 'foundry still has live workspaces: "fix login" on studio; archive them first' }));
      await show();
      removeAndConfirm("foundry");
      expect((await within(block("foundry")).findByRole("alert")).textContent).toMatch(/fix login/);
      expect(within(block("demo")).queryByRole("alert")).toBeNull();
    });
  });

  describe("Rename", () => {
    const trigger = (name: string) => within(block(name)).getByRole("button", { name: `More for ${name}` });
    const more = (name: string) => {
      fireEvent.pointerDown(trigger(name));
      fireEvent.click(trigger(name));
    };
    const menuOf = (name: string) => screen.queryByRole("dialog", { name: `More for ${name}` });
    const inMenu = (name: string) => within(menuOf(name)!);
    const startRename = (name: string) => {
      more(name);
      fireEvent.click(inMenu(name).getByRole("button", { name: `Rename ${name}` }));
      return inMenu(name).getByRole("textbox", { name: `Name for ${name}` }) as HTMLInputElement;
    };

    it("puts Rename above Remove in the menu", async () => {
      mockFetch();
      await show();
      more("foundry");
      const rename = inMenu("foundry").getByRole("button", { name: "Rename foundry" });
      const remove = inMenu("foundry").getByRole("button", { name: "Remove foundry" });
      expect(rename.compareDocumentPosition(remove) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });

    it("shows the current name to edit, and posts the new name at once and outside the bar, closing the form", async () => {
      const calls = mockFetch(new Response(null, { status: 204 }));
      await show();
      flip("demo");
      const box = startRename("foundry");
      expect(box.value).toBe("foundry");
      expect(box.className.split(" ")).toContain("font-sans");
      fireEvent.change(box, { target: { value: "forge" } });
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Save" }));
      await waitFor(() => expect(calls).toEqual([{ url: "/api/projects/p2/rename", method: "POST", body: { name: "forge" } }]));
      await waitFor(() => expect(screen.queryByRole("textbox", { name: "Name for foundry" })).toBeNull());
      expect(bar()?.textContent).toContain("1 change");
    });

    it("shows a 409 beside that project and keeps the form", async () => {
      mockFetch(json(409, { error: 'a project named "demo" already exists' }));
      await show();
      const box = startRename("foundry");
      fireEvent.change(box, { target: { value: "Demo" } });
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Save" }));
      expect((await within(block("foundry")).findByRole("alert")).textContent).toBe('a project named "demo" already exists');
      expect(within(block("demo")).queryByRole("alert")).toBeNull();
      expect(inMenu("foundry").getByRole("textbox", { name: "Name for foundry" })).toBeDefined();
    });

    it("sends nothing when cancelled, and shows the menu's buttons again", async () => {
      const calls = mockFetch();
      await show();
      const box = startRename("foundry");
      fireEvent.change(box, { target: { value: "forge" } });
      fireEvent.click(inMenu("foundry").getByRole("button", { name: "Cancel" }));
      expect(inMenu("foundry").queryByRole("textbox", { name: "Name for foundry" })).toBeNull();
      expect(inMenu("foundry").getByRole("button", { name: "Rename foundry" })).toBeDefined();
      expect(calls).toEqual([]);
    });

    it("drops an open form when the menu is opened again", async () => {
      const calls = mockFetch();
      await show();
      startRename("foundry");
      more("foundry");
      more("foundry");
      expect(inMenu("foundry").queryByRole("textbox", { name: "Name for foundry" })).toBeNull();
      expect(inMenu("foundry").getByRole("button", { name: "Rename foundry" })).toBeDefined();
      expect(calls).toEqual([]);
    });
  });

  describe("the coverage line", () => {
    const machines = [machine("m1", "personal-mac"), machine("m2", "studio-mini"), machine("m3", "build-box")];
    const line = (name: string) => within(block(name)).queryByTestId("coverage");

    it("names the machines that hold the saved login, those that do not and those not known, each a link to its page", async () => {
      await show({
        factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } },
        machines: [...machines, machine("m4", "attic")],
        held: { m1: held(["os-factory"]), m2: held(["os-factory", "x"]), m3: held(["other"]) },
      });
      expect(line("demo")!.textContent).toBe("os-factory · held on personal-mac, studio-mini · not on build-box · unknown on attic");
      expect(within(line("demo")!).getByRole("link", { name: "personal-mac" }).getAttribute("href")).toBe("/settings/machines/m1");
      expect(within(line("demo")!).getByRole("link", { name: "build-box" }).getAttribute("href")).toBe("/settings/machines/m3");
      expect(within(line("demo")!).getByRole("link", { name: "attic" }).getAttribute("href")).toBe("/settings/machines/m4");
      expect(line("demo")!.className).not.toContain("amber");
    });

    it("leaves out a part with no machines", async () => {
      await show({ factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } }, machines, held: { m1: held(["os-factory"]), m2: held(["os-factory"]), m3: held([]) } });
      expect(line("demo")!.textContent).toBe("os-factory · held on personal-mac, studio-mini · not on build-box");
    });

    it("is amber and says no online machine reports it when only an offline one holds it", async () => {
      await show({
        factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } },
        machines: [machine("m1", "personal-mac", "offline"), machine("m3", "build-box")],
        held: { m1: held(["os-factory"]), m3: held([]) },
      });
      expect(line("demo")!.textContent).toBe("No online machine reports holding this login.");
      expect(line("demo")!.className).toContain("text-amber-300");
    });

    it("shows a machine whose record names no default and no gateway as unknown, not as not holding it", async () => {
      await show({
        factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } },
        machines,
        held: { m1: held(["os-factory"]), m2: { logins: [], skill: false, default: null, gateway: null, vims: null }, m3: held([]) },
      });
      expect(line("demo")!.textContent).toBe("os-factory · held on personal-mac · not on build-box · unknown on studio-mini");
    });

    it("has no line for a project with no login, or whose factory is off", async () => {
      await show({ factory: { p1: { on: true, logins: [], login: "", paused: false, priority: "normal" }, p2: { ...off, logins: ["ops"], login: "ops" } }, machines, held: { m1: held(["ops"]) } });
      expect(line("demo")).toBeNull();
      expect(line("foundry")).toBeNull();
    });

    it("follows the saved login, not the one being typed, until a changed login is saved", async () => {
      await show({ factory: { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" } }, machines, held: { m1: held(["os-factory"]), m2: held(["typed"]) } });
      type("GitHub logins for demo", "typed");
      expect(line("demo")!.textContent).toMatch(/^os-factory · held on personal-mac/);
      act(() => setGiven({ factory: { p1: { on: true, logins: ["typed"], login: "typed", paused: false, priority: "normal" } } }));
      expect(line("demo")!.textContent).toMatch(/^typed · held on studio-mini/);
    });
  });
});

describe("SettingsProjects: Vims defaults", () => {
  it("shows the Vims block for projects under two never-listed GitHub owners and none for a repo not on GitHub, while host:vims is unset", async () => {
    const three = [
      { id: "p3", name: "portal", repo: "https://github.com/Trilogy-Care/portal.git" },
      { id: "p4", name: "widget", repo: "https://github.com/Acme/widget.git" },
      { id: "p5", name: "local", repo: "/tmp/local.git" },
    ];
    const state = { ...emptyState, synced: true, settings: settings({ projects: three }), held: {} };
    await renderApp(
      <FactoryContext.Provider value={{ p3: off, p4: off, p5: off }}>
        <SettingsProjects {...pageProps({ state, machines: [] })} />
      </FactoryContext.Provider>,
    );
    ["portal", "widget", "local"].forEach(openRuns);
    expect(screen.getByRole("switch", { name: "Overflow to Vims for portal" })).toBeDefined();
    expect(screen.getByRole("switch", { name: "Overflow to Vims for widget" })).toBeDefined();
    expect(screen.queryByRole("switch", { name: "Overflow to Vims for local" })).toBeNull();
    expect(within(block("local")).queryByTestId("host")).toBeNull();
  });
});

describe("SettingsProjects: Vims", () => {
  const vims: VimsHost = { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 };
  const hostOn = (over: Partial<ProjectHost> = {}): ProjectHost => ({ kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl", ...over });
  const fleetOn = (): ProjectFactory => ({ on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" });
  const none: Record<string, ProjectFactory> = { p1: off, p2: off };
  const showVims = async (over: Given = {}) => {
    await show({ factory: none, vims, ...over });
    openRuns("foundry");
    openRuns("demo");
  };
  const vimsBlock = () => within(block("foundry"));
  const vimsSwitch = () => vimsBlock().getByRole("switch", { name: "Overflow to Vims for foundry" });
  const flipVims = () => fireEvent.click(vimsSwitch());
  const rowOf = (label: string) => vimsBlock().getByLabelText(label).closest("[data-row]") as HTMLElement;

  it("shows the Vims block only for a repo that is on GitHub", async () => {
    await showVims();
    expect(vimsBlock().getByRole("switch", { name: "Overflow to Vims for foundry" })).toBeDefined();
    expect(within(block("demo")).queryByRole("switch", { name: "Overflow to Vims for demo" })).toBeNull();
    expect(within(block("demo")).queryByTestId("host")).toBeNull();
  });

  it("has no Host readout and no Vims pause claims row, and says what each row does in the spec's words", async () => {
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    expect(vimsBlock().queryByTestId("host")).toBeNull();
    expect(screen.queryByLabelText("Vims pause claims for foundry")).toBeNull();
    expect(vimsBlock().queryByText(/Both switches are on/)).toBeNull();
    expect(rowOf("Overflow to Vims for foundry").textContent).toContain("Overflow to Vims");
    expect(within(rowOf("Overflow to Vims for foundry")).getByText("When no machine has room, build this project's issues on Vims. It needs a Vims template. A run stays on the host it started on.")).toBeDefined();
    expect(within(rowOf("Vims template for foundry")).getByText("The Vims template a run's workspace is made from. Overflow to Vims needs one.")).toBeDefined();
    expect(within(rowOf("Vims gate template for foundry")).getByText("The Vims template the gate runs in.")).toBeDefined();
    const login = vimsBlock().getByTestId("vims-login").closest("[data-row]") as HTMLElement;
    expect(within(login).getByText("The login Vims runs act as, written when Overflow to Vims is turned on from the Vims integration's login. It is not edited here.")).toBeDefined();
  });

  it("says when the login is written while none is stored", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false, login: "" }) } });
    expect(vimsBlock().getByTestId("vims-login").textContent).toBe("written when Overflow to Vims is turned on");
  });

  it("reads On with the host switch on and not paused, and Off with it off or paused", async () => {
    await showVims({ projectHost: { p2: hostOn() } });
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    act(() => setGiven({ projectHost: { p2: hostOn({ on: false }) } }));
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
    act(() => setGiven({ projectHost: { p2: hostOn({ paused: true }) } }));
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
  });

  it("sends on true and paused false when turned on, from off and from on and paused", async () => {
    const calls = mockFetch(json(200, { host: hostOn() }), json(200, { host: hostOn() }));
    await showVims({ projectHost: { p2: hostOn({ on: false, paused: true }) } });
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0]).toEqual({ url: "/api/projects/p2/host", method: "POST", body: { kind: "vims", on: true, paused: false, template: "tpl", gate_template: "gate-tpl" } });
    cleanup();
    await showVims({ projectHost: { p2: hostOn({ paused: true }) } });
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(calls[1].body).toEqual({ kind: "vims", on: true, paused: false, template: "tpl", gate_template: "gate-tpl" });
  });

  it("sends on false and paused false when turned off", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ on: false }) }));
    await showVims({ projectHost: { p2: hostOn() } });
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
  });

  it("keeps the stored pause on a template edit that leaves the switch alone", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ on: false, paused: true, template: "new" }) }));
    await showVims({ projectHost: { p2: hostOn({ on: false, paused: true }) } });
    type("Vims template for foundry", "new");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: true, template: "new", gate_template: "gate-tpl" });
  });

  it("reads a stored host with on false as off, and one with fields absent as off and blank", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false }) } });
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
    cleanup();
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: { kind: "vims", on: false, paused: false, login: "", template: "", gate_template: "" } } });
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
    expect(input("Vims template for foundry").value).toBe("");
    expect(input("Vims gate template for foundry").value).toBe("");
  });

  it("shows both hosts' fields in every state, an off switch's templates as last saved, and the login written at turn-on read-only", async () => {
    const states: [string, Given, boolean][] = [
      ["none", { projectHost: { p2: hostOn({ on: false, paused: true }) } }, false],
      ["fleet on", { factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false, paused: true }) } }, true],
      ["Vims on", { projectHost: { p2: hostOn({ paused: true }) } }, false],
      ["both on", { factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } }, true],
    ];
    for (const [name, given, fleet] of states) {
      cleanup();
      await showVims(given);
      expect(input("Vims template for foundry").value, name).toBe("tpl");
      expect(input("Vims gate template for foundry").value, name).toBe("gate-tpl");
      expect(input("GitHub logins for foundry").value, name).toBe(fleet ? "ops" : "");
      expect(vimsBlock().getByTestId("vims-login").textContent, name).toBe("tomkaczocha");
      expect(screen.queryByLabelText("Vims login for foundry"), name).toBeNull();
    }
  });

  it("collects the Vims edits in the review bar, each as old → new", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false }) } });
    flipVims();
    type("Vims template for foundry", "new-tpl");
    type("Vims gate template for foundry", "new-gate");
    const region = bar()!;
    expect(region.textContent).toContain("3 changes");
    expect(within(region).getByLabelText("foundry overflow to vims").textContent).toContain("off → on");
    expect(within(region).getByLabelText("foundry vims template").textContent).toContain("tpl → new-tpl");
    expect(within(region).getByLabelText("foundry vims gate template").textContent).toContain("gate-tpl → new-gate");
    expect(region.textContent).not.toContain("pause claims");
  });

  it("sends the whole project host, with no login, to /api/projects/{id}/host and no factory request", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ template: "new-tpl" }) }));
    await showVims({ projectHost: { p2: hostOn() } });
    type("Vims template for foundry", " new-tpl ");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(bar()).toBeNull());
    expect(calls).toEqual([{ url: "/api/projects/p2/host", method: "POST", body: { kind: "vims", on: true, paused: false, template: "new-tpl", gate_template: "gate-tpl" } }]);
    expect(input("Vims template for foundry").value).toBe("new-tpl");
  });

  it("turns Vims on after the fleet switch is turned off in the same save, and the other way round", async () => {
    const calls = mockFetch(
      json(200, { factory: { on: false, logins: ["ops"], login: "ops", paused: false } }),
      json(200, { host: hostOn() }),
      json(200, { host: hostOn({ on: false }) }),
      json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false } }),
    );
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false }) } });
    fireEvent.click(vimsBlock().getByRole("switch", { name: "Factory for foundry" }));
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/factory", "/api/projects/p2/host"]);
    cleanup();
    await showVims({ factory: none, projectHost: { p2: hostOn() } });
    fireEvent.click(vimsBlock().getByRole("switch", { name: "Factory for foundry" }));
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(4));
    expect(posts(calls).slice(2).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
  });

  it("sends the Vims edit first when a save turns Overflow to Vims off and changes the logins", async () => {
    const calls = mockFetch(json(200, { host: hostOn({ on: false }) }), json(200, { factory: { on: true, logins: ["ops", "bot"], login: "ops", paused: false } }));
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    flipVims();
    type("GitHub logins for foundry", "ops, bot");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
    expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
    expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["ops", "bot"] });
  });

  it("sends no logins edit when the Vims edit that turns Overflow to Vims off is refused", async () => {
    const calls = mockFetch(json(409, { error: "the edit breaks a project rule: a reason", field: "on" }));
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    flipVims();
    type("GitHub logins for foundry", "ops, bot");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(rowOf("Overflow to Vims for foundry")).getByText(/a reason/)).toBeDefined());
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host"]);
    expect(bar()!.textContent).toContain("2 changes");
  });

  describe("a Vims host stored on and paused, which reads Off", () => {
    it("lists turning it off in the bar when the logins change, and drops that when they change back", async () => {
      mockFetch();
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      type("GitHub logins for foundry", "ops, bot");
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → off");
      expect(bar()!.textContent).toContain("2 changes");
      type("GitHub logins for foundry", "ops");
      expect(bar()).toBeNull();
    });

    it("is turned off before a save that changes the logins, so the login rule does not refuse it", async () => {
      const calls = mockFetch(json(200, { host: hostOn({ on: false, paused: false }) }), json(200, { factory: { on: true, logins: ["ops", "bot"], login: "ops", paused: false } }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      expect((vimsSwitch() as HTMLInputElement).checked).toBe(false);
      type("GitHub logins for foundry", "ops, bot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
      expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
      expect(calls[1].body).toEqual({ on: true, paused: false, logins: ["ops", "bot"] });
      await waitFor(() => expect(bar()).toBeNull());
    });

    it("is turned off before a save that turns the factory on, and the bar lists both", async () => {
      const calls = mockFetch(json(200, { host: hostOn({ on: false, paused: false }) }), json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false } }));
      await showVims({ factory: { p1: off, p2: { ...fleetOn(), on: false } }, projectHost: { p2: hostOn({ paused: true }) } });
      fireEvent.click(screen.getByRole("switch", { name: "Factory for foundry" }));
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → off");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(2));
      expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host", "/api/projects/p2/factory"]);
      expect(calls[0].body).toEqual({ kind: "vims", on: false, paused: false, template: "tpl", gate_template: "gate-tpl" });
    });

    it("is left as stored by a save that turns the factory off, which the login rule does not refuse", async () => {
      const calls = mockFetch(json(200, { factory: { ...fleetOn(), paused: true } }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      fireEvent.click(screen.getByRole("switch", { name: "Factory for foundry" }));
      expect(within(bar()!).queryByLabelText("foundry overflow to vims")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0]).toEqual({ url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } });
    });

    it("keeps its on and paused when only the Vims template changes", async () => {
      const calls = mockFetch(json(200, { host: hostOn({ paused: true, template: "mine" }) }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      type("Vims template for foundry", "mine");
      expect(within(bar()!).queryByLabelText("foundry overflow to vims")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0]).toEqual({ url: "/api/projects/p2/host", method: "POST", body: { kind: "vims", on: true, paused: true, template: "mine", gate_template: "gate-tpl" } });
    });

    it("is left as stored by a save of the priority alone", async () => {
      const calls = mockFetch(json(200, { factory: { ...fleetOn(), priority: "low" } }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      fireEvent.change(screen.getByLabelText("Priority for foundry"), { target: { value: "low" } });
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0].url).toBe("/api/projects/p2/factory");
    });

    it("sends no logins edit when turning it off is refused, and shows the reason under the Overflow to Vims switch", async () => {
      const calls = mockFetch(json(409, { error: "the edit breaks a project rule: a reason", field: "on" }));
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      type("GitHub logins for foundry", "ops, bot");
      fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
      await waitFor(() => expect(within(rowOf("Overflow to Vims for foundry")).getByText(/a reason/)).toBeDefined());
      expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/host"]);
      expect(bar()!.textContent).toContain("2 changes");
    });

    it("lists nothing when Overflow to Vims is switched on and back off", async () => {
      mockFetch();
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      flipVims();
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → on");
      flipVims();
      expect(bar()).toBeNull();
    });

    it("is still listed when Overflow to Vims is switched on and back off while the logins change", async () => {
      mockFetch();
      await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ paused: true }) } });
      type("GitHub logins for foundry", "ops, bot");
      flipVims();
      flipVims();
      expect(within(bar()!).getByLabelText("foundry overflow to vims").textContent).toContain("paused → off");
      expect(bar()!.textContent).toContain("2 changes");
    });

    it("is left as stored by a save that turns the factory on with the fleet's Vims login alone, as the daemon allows", async () => {
      const calls = mockFetch(json(200, { factory: { on: true, logins: ["ops"], login: "ops", paused: false } }));
      await showVims({ factory: { p1: off, p2: { ...fleetOn(), on: false } }, projectHost: { p2: hostOn({ paused: true }) }, vims: { kind: "vims", login: "ops", vcpu_limit: 8 } });
      fireEvent.click(screen.getByRole("switch", { name: "Factory for foundry" }));
      expect(within(bar()!).queryByLabelText("foundry overflow to vims")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
      await waitFor(() => expect(posts(calls)).toHaveLength(1));
      expect(posts(calls)[0]).toEqual({ url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: false, logins: ["ops"] } });
    });
  });

  it("keeps a pending edit when the other switch changes by an incoming change", async () => {
    await showVims({ projectHost: { p2: hostOn({ on: false }) } });
    type("Vims template for foundry", "mine");
    flipVims();
    act(() => setGiven({ factory: { p1: off, p2: fleetOn() } }));
    expect(reads("foundry")).toBe("true");
    expect(input("Vims template for foundry").value).toBe("mine");
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    expect(bar()!.textContent).toContain("2 changes");
  });

  it("keeps a pending Vims edit when a save of the fleet switch is accepted and the host's is refused", async () => {
    mockFetch(
      json(200, { factory: { on: false, logins: ["ops"], login: "ops", paused: false } }),
      json(409, { error: "the edit breaks a project rule: cannot have vims on with a blank template", field: "template" }),
    );
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false, template: "" }) } });
    fireEvent.click(vimsBlock().getByRole("switch", { name: "Factory for foundry" }));
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(rowOf("Vims template for foundry")).getByText(/blank template/)).toBeDefined());
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    expect(bar()!.textContent).toContain("1 change");
  });

  it("stops a project's second save when its first is refused: one request, the reason beside the fleet switch, both edits pending", async () => {
    const calls = mockFetch(json(409, { error: "the edit breaks a project rule: cannot turn the fleet switch off while a run has not ended" }));
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn({ on: false }) } });
    fireEvent.click(vimsBlock().getByRole("switch", { name: "Factory for foundry" }));
    flipVims();
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(rowOf("Factory for foundry")).getByText(/cannot turn the fleet switch off/)).toBeDefined());
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/factory"]);
    expect((vimsSwitch() as HTMLInputElement).checked).toBe(true);
    expect((vimsBlock().getByRole("switch", { name: "Factory for foundry" }) as HTMLInputElement).checked).toBe(false);
    expect(bar()!.textContent).toContain("2 changes");
  });

  it("marks an edited Vims field that changed elsewhere", async () => {
    await showVims({ projectHost: { p2: hostOn() } });
    type("Vims template for foundry", "mine");
    act(() => setGiven({ projectHost: { p2: hostOn({ template: "theirs" }) } }));
    expect(rowOf("Vims template for foundry").getAttribute("data-stale")).toBe("true");
    expect(rowOf("Vims template for foundry").textContent).toContain("This changed elsewhere, to theirs, since you edited it.");
    expect(input("Vims template for foundry").value).toBe("mine");
  });

  describe("a refusal", () => {
    const refuse = async (field: string | undefined, reason: string, edit: () => void, given: Given = { projectHost: { p2: hostOn({ on: false }) } }) => {
      mockFetch(json(409, { error: `the edit breaks a project rule: ${reason}`, ...(field && { field }) }));
      await showVims(given);
      edit();
      fireEvent.click(screen.getByRole("button", { name: /^Save/ }));
    };
    const shownIn = (label: string, text: RegExp) => waitFor(() => expect(within(rowOf(label)).getByText(text)).toBeDefined());
    const notBeside = (...labels: string[]) => labels.forEach((label) => expect(rowOf(label).textContent).not.toContain("project rule"));
    const topAlert = () => vimsBlock().queryAllByRole("alert").find((a) => !a.closest("[data-row]") && !bar()?.contains(a));

    it("shows beside the template for the key template, whatever the words", async () => {
      await refuse("template", "words that name nothing", () => type("Vims template for foundry", ""));
      await shownIn("Vims template for foundry", /words that name nothing/);
      notBeside("Vims gate template for foundry", "Overflow to Vims for foundry");
      expect(topAlert()).toBeUndefined();
    });

    it("shows beside the gate template for the key gate_template", async () => {
      await refuse("gate_template", "the template does not exist on Vims", () => type("Vims gate template for foundry", "x"));
      await shownIn("Vims gate template for foundry", /does not exist/);
      notBeside("Vims template for foundry");
    });

    it("shows beside the fleet switch for the key factory", async () => {
      await refuse("factory", "cannot turn vims on while the fleet switch (factory:p2) is on", flipVims);
      await shownIn("Factory for foundry", /fleet switch/);
      notBeside("Overflow to Vims for foundry");
    });

    it("shows in the Vims login row for the key login", async () => {
      await refuse("login", "cannot turn vims on: this machine holds no github:<login> token for host:vims.login", flipVims);
      await waitFor(() => expect(within(vimsBlock().getByTestId("vims-login").closest("[data-row]") as HTMLElement).getByText(/holds no github:<login> token/)).toBeDefined());
      notBeside("Overflow to Vims for foundry");
      expect(topAlert()).toBeUndefined();
    });

    it("shows the login rule's refusal under the Overflow to Vims switch", async () => {
      await refuse("on", "cannot overflow to vims while factory:p2.logins is not host:vims.login alone", flipVims);
      await shownIn("Overflow to Vims for foundry", /cannot overflow to vims while factory:p2.logins is not host:vims.login alone/);
      notBeside("Vims template for foundry", "Factory for foundry");
      expect(topAlert()).toBeUndefined();
    });

    it("shows beside the Vims switch for the key on, even in words about the templates", async () => {
      await refuse("on", "cannot turn Vims off or change its templates while the project has a run that has not ended", flipVims, { projectHost: { p2: hostOn() } });
      await shownIn("Overflow to Vims for foundry", /cannot turn Vims off or change its templates/);
      notBeside("Vims template for foundry");
    });

    it("shows beside the Overflow to Vims switch for the key paused", async () => {
      await refuse("paused", "no reason about the pause in its words", flipVims, { projectHost: { p2: hostOn() } });
      await shownIn("Overflow to Vims for foundry", /no reason about the pause/);
      notBeside("Vims template for foundry");
    });

    it("shows at the top of the project's block when the refusal names no field, as a coordinator on protocol 9 or older answers", async () => {
      await refuse(undefined, "cannot turn vims on: a template name starts with `-` and the gate template is retired and the login is blank", flipVims);
      await waitFor(() => expect(topAlert()).toBeDefined());
      expect(topAlert()!.textContent).toContain("starts with `-`");
      notBeside("Overflow to Vims for foundry", "Vims template for foundry", "Vims gate template for foundry", "Factory for foundry");
      expect(bar()!.textContent).toContain("starts with `-`");
      expect(within(block("demo")).queryByRole("alert")).toBeNull();
    });

    it("shows a key this block has no row for at the top of the project's block", async () => {
      await refuse("kind", "a reason for a key with no row", flipVims);
      await waitFor(() => expect(topAlert()).toBeDefined());
      expect(topAlert()!.textContent).toContain("a reason for a key with no row");
    });

    it("takes the note away when the project is edited again", async () => {
      await refuse(undefined, "no field named", flipVims);
      await waitFor(() => expect(topAlert()).toBeDefined());
      type("Vims template for foundry", "again");
      expect(topAlert()).toBeUndefined();
    });
  });

  it("shows the project's idle reason in amber whenever the status has one, and nothing without one", async () => {
    const idle = { project: "p2", idle: "Vims sign-in failed" } as FactoryStatus;
    await showVims({ factory: { p1: off, p2: fleetOn() }, statuses: { p2: idle } });
    const line = vimsBlock().getByText("Idle: Vims sign-in failed");
    expect(line.className).toContain("amber");
    cleanup();
    await showVims({ factory: { p1: off, p2: fleetOn() }, projectHost: { p2: hostOn() } });
    expect(vimsBlock().queryByText(/^Idle:/)).toBeNull();
    expect(vimsBlock().queryByText(/Both switches are on/)).toBeNull();
  });

  describe("a spent GitHub limit in local time", () => {
    it("shows the instant in the idle reason in the browser's time zone", async () => {
      const instant = "2026-12-17T03:00:00.000Z";
      const idle = { project: "p2", idle: `GitHub's REST limit for softfac-bot is spent until ${instant}` } as FactoryStatus;
      await showVims({ factory: { p1: off, p2: fleetOn() }, statuses: { p2: idle } });
      expect(vimsBlock().getByText(`Idle: GitHub's REST limit for softfac-bot is spent until ${slotText(Date.parse(instant), browserZone())}`)).toBeDefined();
    });
  });
});

describe("SettingsProjects setting access", () => {
  const PEER = "machine-2";
  const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: { update_refused: null, version: null, update_ready: null }, workspaces: [] });
  const hostReason = `A host setting can be edited once the acting coordinator speaks protocol ${HOSTS_SINCE}`;
  const factoryReason = `A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`;
  const hostOn: ProjectHost = { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl" };

  async function behind(coordinator: number) {
    const calls = mockFetch();
    const state = {
      ...emptyState,
      synced: true,
      settings: settings({ projects, host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } }, project_host: { p2: hostOn } }),
      protocol: 33,
      protocols: { [PEER]: coordinator },
    };
    await renderApp(
      <FactoryContext.Provider value={both}>
        <SettingsProjects {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
      </FactoryContext.Provider>,
    );
    openRuns("foundry");
    return calls;
  }
  const vimsRow = (label: string) => within(block("foundry")).getByLabelText(label).closest("[data-row]") as HTMLElement;

  it("disables Overflow to Vims and both templates, says why on each Vims row, and an edit keeps no draft and sends nothing", async () => {
    const calls = await behind(HOSTS_SINCE - 1);
    const template = input("Vims template for foundry");
    expect(template.disabled).toBe(true);
    expect(input("Vims gate template for foundry").disabled).toBe(true);
    expect((within(block("foundry")).getByRole("switch", { name: "Overflow to Vims for foundry" }) as HTMLInputElement).disabled).toBe(true);
    expect(within(vimsRow("Vims template for foundry")).getByText(hostReason)).toBeDefined();
    expect(within(vimsRow("Overflow to Vims for foundry")).getByText(hostReason)).toBeDefined();
    expect((within(block("foundry")).getByRole("switch", { name: "Factory for foundry" }) as HTMLInputElement).disabled).toBe(false);
    expect(screen.queryByText(factoryReason)).toBeNull();
    type("Vims template for foundry", "other");
    expect(bar()).toBeNull();
    expect(posts(calls)).toEqual([]);
  });

  it("disables the factory switch, priority, logins and the Director login with the reason on the project's row, and an edit sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1);
    const demo = within(block("demo"));
    expect((demo.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).disabled).toBe(true);
    expect((demo.getByLabelText("Priority for demo") as HTMLSelectElement).disabled).toBe(true);
    expect(input("GitHub logins for demo").disabled).toBe(true);
    expect(input("Director login for demo").disabled).toBe(true);
    expect(demo.getByText(factoryReason)).toBeDefined();
    flip("demo");
    type("GitHub logins for demo", "other");
    type("Director login for demo", "director-bot");
    expect(bar()).toBeNull();
    expect(posts(calls)).toEqual([]);
  });

  it("disables the allowed machines with the reason beside them, and a tick sends nothing", async () => {
    const calls = await behind(MIN_PROTOCOL - 1);
    openRuns("demo");
    const group = within(block("demo")).getByRole("group", { name: "Allowed machines for demo" });
    const boxes = within(group).getAllByRole("checkbox") as HTMLInputElement[];
    expect(boxes.length).toBeGreaterThan(0);
    expect(boxes.every((box) => box.disabled)).toBe(true);
    expect(within(group.closest("tr")!).getByText(factoryReason)).toBeDefined();
    fireEvent.click(boxes[0]!);
    expect(bar()).toBeNull();
    expect(posts(calls)).toEqual([]);
  });

  async function shifting(since: number) {
    const calls = mockFetch();
    let lower: () => void = () => {};
    function Shifting() {
      const [coordinator, setCoordinator] = useState(since);
      useEffect(() => {
        lower = () => setCoordinator(since - 1);
      }, []);
      const state = {
        ...emptyState,
        synced: true,
        settings: settings({ projects, host: { vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } }, project_host: { p2: hostOn } }),
        protocol: 33,
        protocols: { [PEER]: coordinator },
      };
      return (
        <FactoryContext.Provider value={both}>
          <SettingsProjects {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
        </FactoryContext.Provider>
      );
    }
    await renderApp(<Shifting />);
    openRuns("foundry");
    return { calls, lower: () => act(() => lower()) };
  }
  const saveAfterLock = async () => {
    fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  };

  it("refuses Save of a factory edit made before the acting coordinator turned too old, and sends nothing", async () => {
    const { calls, lower } = await shifting(MIN_PROTOCOL);
    type("Director login for demo", "director-bot");
    expect(bar()).not.toBeNull();
    lower();
    expect(input("Director login for demo").disabled).toBe(true);
    await saveAfterLock();
    expect(posts(calls)).toEqual([]);
    expect(screen.getAllByText(factoryReason).length).toBeGreaterThan(1);
  });

  it("refuses Save of a Vims edit made before the acting coordinator turned too old, and sends nothing", async () => {
    const { calls, lower } = await shifting(HOSTS_SINCE);
    type("Vims template for foundry", "other");
    expect(bar()).not.toBeNull();
    lower();
    expect(input("Vims template for foundry").disabled).toBe(true);
    await saveAfterLock();
    expect(posts(calls)).toEqual([]);
    expect(screen.getAllByText(hostReason).length).toBeGreaterThan(3);
  });

  it("leaves the Director login editable while the factory family is, so its own protocol gate stays a refusal at Save", async () => {
    await behind(HOSTS_SINCE - 1);
    expect(input("Director login for demo").disabled).toBe(false);
    type("Director login for demo", "director-bot");
    expect(bar()).not.toBeNull();
  });
});

describe("SettingsProjects: the shared switch", () => {
  const track = (el: HTMLElement) => el.parentElement!.querySelector<HTMLElement>("[data-switch-track]")!;

  it("draws Factory for each project with the shared switch, its track in the --set-* tokens and no On/Off pill", async () => {
    await show({ factory: { p1: both.p1, p2: off } });
    const demo = screen.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement;
    const foundry = screen.getByRole("switch", { name: "Factory for foundry" }) as HTMLInputElement;
    expect(demo.tagName).toBe("INPUT");
    expect(track(demo).hasAttribute("data-checked")).toBe(true);
    expect(track(foundry).hasAttribute("data-checked")).toBe(false);
    expect(track(demo).className).toContain("--set-");
    expect(demo.parentElement!.textContent).toBe("");
    fireEvent.click(foundry);
    expect(foundry.checked).toBe(true);
    expect(within(bar()!).getByLabelText("foundry factory").textContent).toContain("off → on");
  });

  it("draws Overflow to Vims with the shared switch under its name as it is on main", async () => {
    const hostOn: ProjectHost = { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl" };
    await show({ factory: { p1: off, p2: off }, vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 }, projectHost: { p2: hostOn } });
    openRuns("foundry");
    const overflow = within(block("foundry")).getByRole("switch", { name: "Overflow to Vims for foundry" }) as HTMLInputElement;
    expect(overflow.tagName).toBe("INPUT");
    expect(overflow.checked).toBe(true);
    expect(track(overflow).hasAttribute("data-checked")).toBe(true);
    expect(within(block("foundry")).getByLabelText("Overflow to Vims")).toBe(overflow);
  });
});

describe("the shared draft", () => {
  const vims: VimsHost = { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 };
  const hostOn: ProjectHost = { kind: "vims", on: true, paused: false, login: "tomkaczocha", template: "tpl", gate_template: "gate-tpl" };
  const fleetOn: ProjectFactory = { on: true, logins: ["ops"], login: "ops", paused: false, priority: "normal" };
  const landed = (login: string) => json(200, { factory: { on: true, logins: [login], login, paused: false } });
  const refused = () => json(409, { error: "the edit breaks a project rule: no such template", field: "template" });
  const templateRow = () => within(block("foundry")).getByLabelText("Vims template for foundry").closest("[data-row]") as HTMLElement;

  it("leaves only the refused template in the bar after the factory edit lands, and keeps a login typed while the save is on its way", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const calls = mockFetch(landed("robot"), refused(), later as unknown as Response, refused());
    await show({ factory: { p1: off, p2: fleetOn }, vims, projectHost: { p2: hostOn } });
    openRuns("foundry");

    type("GitHub logins for foundry", "robot");
    type("Vims template for foundry", "tpl2");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(within(templateRow()).getByText(/no such template/)).toBeDefined());
    expect(posts(calls).map((c) => c.url)).toEqual(["/api/projects/p2/factory", "/api/projects/p2/host"]);
    expect(bar()?.textContent).toContain("1 change");
    expect(bar()?.textContent).toContain("foundry vims template");
    expect(bar()?.textContent).not.toContain("foundry logins");
    expect(input("GitHub logins for foundry").value).toBe("robot");
    expect(input("Vims template for foundry").value).toBe("tpl2");

    type("GitHub logins for foundry", "robot2");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(3));
    type("GitHub logins for foundry", "robot3");
    await act(async () => answer(landed("robot2")));

    await waitFor(() => expect(within(templateRow()).getByText(/no such template/)).toBeDefined());
    expect(posts(calls)).toHaveLength(4);
    expect(bar()?.textContent).toContain("2 changes");
    expect(bar()?.textContent).toContain("robot2 → robot3");
    expect(bar()?.textContent).toContain("foundry vims template");
    expect(input("GitHub logins for foundry").value).toBe("robot3");
    expect(input("Vims template for foundry").value).toBe("tpl2");
  });

  it("keeps a login typed back to the saved value while the save is on its way, once the sent login lands", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const calls = mockFetch(later as unknown as Response);
    await show({ factory: { p1: off, p2: fleetOn } });
    openRuns("foundry");

    type("GitHub logins for foundry", "robot");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    type("GitHub logins for foundry", "ops");
    await act(async () => answer(landed("robot")));

    await waitFor(() => expect(bar()?.textContent).toContain("robot → ops"));
    expect(bar()?.textContent).toContain("1 change");
    expect(input("GitHub logins for foundry").value).toBe("ops");
    expect(posts(calls)).toHaveLength(1);
  });

  it("drops a login typed back to the saved value while the save is on its way, once the sent login is refused", async () => {
    let answer: (r: Response) => void = () => {};
    const later = new Promise<Response>((resolve) => (answer = resolve));
    const calls = mockFetch(later as unknown as Response);
    await show({ factory: { p1: off, p2: fleetOn } });
    openRuns("foundry");

    type("GitHub logins for foundry", "robot");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(1));
    type("GitHub logins for foundry", "ops");
    await act(async () => answer(json(409, { error: "the edit breaks a project rule: no such login", field: "logins" })));

    await waitFor(() => expect(bar()).toBeNull());
    expect(input("GitHub logins for foundry").value).toBe("ops");
    expect(posts(calls)).toHaveLength(1);

    act(() => setGiven({ factory: { p1: off, p2: { ...fleetOn, logins: ["elsewhere"], login: "elsewhere" } } }));
    expect(input("GitHub logins for foundry").value).toBe("elsewhere");
    expect(bar()).toBeNull();
  });
});

describe("SettingsProjects: runs that have not ended", () => {
  const vims: VimsHost = { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 };
  const vimsOff: ProjectHost = { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" };
  const machines = [machine("m1", "studio"), machine("m2", "laptop"), machine("m3", "desk")];
  const review = liveRun({ run: "O__foundry__915__1", step: "pr-open", machine: "m1", pr_url: "https://github.com/O/foundry/pull/916" });
  const building = liveRun({ run: "O__foundry__2340__1", step: "building", machine: "m2" });
  const stuck = heldUp({ run: "O__foundry__5__1", kind: "stuck", machine: "m3" });
  const ended = heldUp({ run: "O__foundry__7__2", kind: "stuck", machine: "m3", pr_url: "https://github.com/O/foundry/pull/70" });
  const status = (over: Partial<FactoryStatus> = {}) => ({ p2: { project: "p2", runs: [review, building], held_up: [stuck, ended], ...over } as unknown as FactoryStatus });
  const named = [
    { run: "O__foundry__5__1", step: "stuck" },
    { run: "O__foundry__8__1", step: "claimed" },
    { run: "O__foundry__915__1", step: "pr-open" },
    { run: "O__foundry__2340__1", step: "building" },
  ];
  const reason = "cannot turn vims on while the project has fleet runs that have not ended: #5 (stuck), #8 (claimed), #915 (pr-open), #2340 (building)";
  const guidance = "A machine in the fleet runs an older Foundry, which cannot build one project on machines and Vims at once. Update every machine, then save again.";
  const p2cSteps = /In one save, set this project's Pause claims to Paused/;
  const showRuns = async (over: Given = {}) => {
    await show({ factory: { p1: off, p2: off }, vims, projectHost: { p2: vimsOff }, machines, statuses: status(), ...over });
    openRuns("foundry");
  };
  const vimsRow = () => within(block("foundry")).getByLabelText("Overflow to Vims for foundry").closest("[data-row]") as HTMLElement;
  const runs = () => within(vimsRow()).queryByRole("list", { name: "Runs that have not ended" });
  const flipVims = () => fireEvent.click(within(block("foundry")).getByRole("switch", { name: "Overflow to Vims for foundry" }));
  const save = () => fireEvent.click(screen.getByRole("button", { name: /^Save/ }));
  const refused = (runs: unknown = named, why = reason) => json(409, { error: `the edit breaks a project rule: 3f2b7c1e-9a4d-4e2f-8b1a-0c5d6e7f8a9b ${why}`, field: "on", runs });

  it("lists the runs a refused turn-on names, in its order, each with its issue, step, machine and pull request, and says how to end them, with no Stop", async () => {
    mockFetch(refused());
    await showRuns();
    flipVims();
    save();
    await waitFor(() => expect(within(vimsRow()).getByText(`the edit breaks a project rule: ${reason}`)).toBeDefined());
    expect(vimsRow().textContent).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/);
    const items = within(runs()!).getAllByRole("listitem");
    expect(items).toHaveLength(4);
    const [held, claimed, open, built] = items.map((item) => within(item));
    expect(held.getByRole("link", { name: "#5" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/5");
    expect(items[0].textContent).toContain("stuck");
    expect(items[0].textContent).toContain("desk");
    expect(held.queryByRole("link", { name: /^PR #/ })).toBeNull();
    expect(claimed.getByRole("link", { name: "#8" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/8");
    expect(items[1].textContent).toBe("#8claimed");
    expect(open.getByRole("link", { name: "#915" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/915");
    expect(items[2].textContent).toContain("pr-open");
    expect(items[2].textContent).toContain("studio");
    expect(items[2].textContent).not.toContain("m1");
    expect(open.getByRole("link", { name: "PR #916" }).getAttribute("href")).toBe("https://github.com/O/foundry/pull/916");
    expect(built.getByRole("link", { name: "#2340" }).getAttribute("href")).toBe("https://github.com/O/foundry/issues/2340");
    expect(items[3].textContent).toContain("building");
    expect(items[3].textContent).toContain("laptop");
    expect(built.queryByRole("link", { name: /^PR #/ })).toBeNull();
    expect(within(runs()!).queryByRole("link", { name: "#7" })).toBeNull();
    expect(vimsRow().textContent).not.toContain("ends when");
    expect(within(vimsRow()).queryByRole("button", { name: /^Stop/ })).toBeNull();
    expect(within(vimsRow()).getByText(guidance)).toBeDefined();
    expect(vimsRow().textContent).not.toMatch(p2cSteps);
  });

  it("gives a held-up run the refusal names its pull request from the status", async () => {
    mockFetch(refused([{ run: "O__foundry__7__2", step: "stuck" }], "cannot turn vims on while the project has fleet runs that have not ended: #7 (stuck)"));
    await showRuns();
    flipVims();
    save();
    await waitFor(() => expect(runs()).not.toBeNull());
    const [item] = within(runs()!).getAllByRole("listitem");
    expect(within(item).getByRole("link", { name: "PR #70" }).getAttribute("href")).toBe("https://github.com/O/foundry/pull/70");
  });

  it("lists nothing and gives no guidance without a refusal, though the fleet switch is off and the status has runs", async () => {
    mockFetch();
    await showRuns();
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
  });

  it("lists nothing and gives no guidance below a refused turn-on whose answer names no runs", async () => {
    mockFetch(json(409, { error: "the edit breaks a project rule: 3f2b7c1e-9a4d-4e2f-8b1a-0c5d6e7f8a9b cannot turn vims on while the protocol of machine m1 is not known", field: "on" }));
    await showRuns();
    flipVims();
    save();
    await waitFor(() => expect(within(vimsRow()).getByText(/protocol of machine/)).toBeDefined());
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
  });

  it("lists a run whose id names no issue by its id, with its machine's name from the settings", async () => {
    mockFetch(refused([{ run: "legacy-a", step: "building" }], "cannot turn vims on while the project has fleet runs that have not ended"));
    await showRuns({ statuses: status({ runs: [liveRun({ run: "legacy-a", step: "building", machine: ME })], held_up: [] }) });
    flipVims();
    save();
    await waitFor(() => expect(runs()).not.toBeNull());
    const [item] = within(runs()!).getAllByRole("listitem");
    expect(within(item).getByText("legacy-a")).toBeDefined();
    expect(item.textContent).toContain("studio");
    expect(item.textContent).not.toContain(ME);
  });

  it("lists no runs and gives no guidance on a project already on Vims, nor below its refused turn-off", async () => {
    const vimsOn: ProjectHost = { ...vimsOff, on: true, login: "tomkaczocha" };
    const onVims = liveRun({ run: "O__foundry__50__1", step: "building", machine: "m1", host: { kind: "vims", workspace: "foundry-50", unreachable: false } });
    mockFetch(json(409, { error: "the edit breaks a project rule: 3f2b7c1e-9a4d-4e2f-8b1a-0c5d6e7f8a9b cannot turn vims off or change its templates while the project has a run that has not ended", field: "on" }));
    await showRuns({ projectHost: { p2: vimsOn }, statuses: status({ runs: [onVims], held_up: [] }) });
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
    flipVims();
    save();
    await waitFor(() => expect(within(vimsRow()).getByText(/cannot turn vims off/)).toBeDefined());
    expect(runs()).toBeNull();
    expect(within(vimsRow()).queryByText(guidance)).toBeNull();
  });

  describe("the count of runs still finishing on Vims", () => {
    const onVims = (n: number) => liveRun({ run: `O__foundry__${n}__1`, step: "building", machine: "m1", host: { kind: "vims", workspace: `foundry-${n}`, unreachable: false } });

    it("says one run is still finishing on Vims while the switch reads Off", async () => {
      mockFetch();
      await showRuns({ statuses: status({ runs: [onVims(50), building], held_up: [] }) });
      expect(within(vimsRow()).getByText("1 run still finishing on Vims")).toBeDefined();
    });

    it("counts several runs on Vims", async () => {
      mockFetch();
      await showRuns({ projectHost: { p2: { ...vimsOff, on: true, paused: true } }, statuses: status({ runs: [onVims(50), onVims(51)], held_up: [] }) });
      expect(within(vimsRow()).getByText("2 runs still finishing on Vims")).toBeDefined();
    });

    it("counts no run on a host that is not Vims", async () => {
      mockFetch();
      const elsewhere = liveRun({ run: "O__foundry__60__1", step: "building", machine: "m1", host: { kind: "other" as HostKind, workspace: "foundry-60", unreachable: false } });
      await showRuns({ statuses: status({ runs: [onVims(50), elsewhere], held_up: [] }) });
      expect(within(vimsRow()).getByText("1 run still finishing on Vims")).toBeDefined();
    });

    it("says nothing while the switch reads On, nor for runs on the fleet", async () => {
      mockFetch();
      await showRuns({ projectHost: { p2: { ...vimsOff, on: true } }, statuses: status({ runs: [onVims(50)], held_up: [] }) });
      expect(vimsRow().textContent).not.toMatch(/still finishing on Vims/);
      cleanup();
      await showRuns();
      expect(vimsRow().textContent).not.toMatch(/still finishing on Vims/);
    });
  });
});

describe("SettingsProjects: the projects table", () => {
  const status = (pid: string, over: Partial<FactoryStatus> = {}) => ({ project: pid, runs: [], held_up: [], finished: [], ...over }) as unknown as FactoryStatus;
  const live = liveRun({ run: "o__demo__42__1", title: "Rework the form", step: "building", machine: ME, minutes_used: 17, workspaces: ["w1"], sessions: ["s1"], pr_url: "https://github.com/o/demo/pull/43" });
  const second = liveRun({ run: "o__demo__44__1", title: "Second run", step: "claimed", machine: ME, minutes_used: 2 });
  const stuck = heldUp({ run: "o__demo__7__1", kind: "stuck", reason: "the gate failed 3 times in a row on the same check", machine: ME });
  const asking = heldUp({ run: "o__demo__8__1", kind: "needs_info", reason: "which login?", machine: null });
  const fleetMachines = fleet([sample(ME, 1), workspace(ME, "w1", "fac/42-1"), terminal(ME, "t1", "w1", "running"), session(ME, "s1", "w1", "t1", "working")], settings({ projects }));
  const showRuns = (over: Given = {}) => show({ factory: both, machines: fleetMachines, statuses: { p1: status("p1", { runs: [live, second], held_up: [stuck, asking] }) }, ...over });
  const chevron = (name: string) => screen.getByRole("button", { name: `Runs for ${name}` });
  const children = (name: string) => Array.from(block(name).querySelectorAll("[data-child]")) as HTMLElement[];
  const help = {
    Factory: "Build this project's labelled issues. Off stops new claims. Runs already going carry on.",
    Priority: "A free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.",
    "GitHub logins":
      "The factory claims issues as the first of these logins the coordinator holds a token for; the others stand in. Where the repo owner's GitHub App is installed on the repo, the factory's own GitHub calls go through the App. Separate logins with commas or spaces. Blank takes the coordinator's default.",
  };

  it("heads the table with the five columns, each titled with its setting's help, and explains priority under it", async () => {
    await show();
    const headers = screen.getAllByRole("columnheader");
    expect(headers.map((h) => h.textContent)).toEqual(["Project", "Factory", "Priority", "GitHub logins", "Director"]);
    for (const [name, text] of Object.entries(help)) expect(headers.find((h) => h.textContent === name)!.getAttribute("title")).toBe(text);
    expect(screen.getByText("Priority: a free machine goes to the project furthest below its share. High takes about twice Normal's share, and Low about half.")).toBeDefined();
    expect(screen.getByRole("table").parentElement!.className).toContain("overflow-x-auto");
  });

  it("has no Pause claims switch, reads a project on and paused as Off, and puts turning it on in the bar", async () => {
    await show({ factory: { ...both, p1: { ...both.p1, paused: true } } });
    expect(screen.queryByRole("switch", { name: "Pause claims for demo" })).toBeNull();
    const demo = screen.getByRole("switch", { name: "Factory for demo" });
    expect((demo as HTMLInputElement).checked).toBe(false);
    fireEvent.click(demo);
    expect(within(bar()!).getByLabelText("demo factory").textContent).toContain("off → on");
    expect(demo.closest("[data-row]")!.hasAttribute("data-changed")).toBe(true);
  });

  it("sends on true and paused false when a project on and paused is turned on, and paused true with on kept when turned off", async () => {
    const calls = mockFetch(json(200, { factory: both.p1 }), json(200, { factory: { ...both.p2, paused: true } }));
    await show({ factory: { ...both, p1: { ...both.p1, paused: true } } });
    flip("demo");
    flip("foundry");
    fireEvent.click(screen.getByRole("button", { name: "Save 2 changes" }));
    await waitFor(() => expect(posts(calls)).toHaveLength(2));
    expect(posts(calls)).toEqual(
      expect.arrayContaining([
        { url: "/api/projects/p1/factory", method: "POST", body: { on: true, paused: false, logins: ["bot"] } },
        { url: "/api/projects/p2/factory", method: "POST", body: { on: true, paused: true, logins: ["ops"] } },
      ]),
    );
  });

  it("shows the factory switch reading on or off", async () => {
    await show({ factory: { p1: both.p1, p2: off } });
    expect((screen.getByRole("switch", { name: "Factory for demo" }) as HTMLInputElement).checked).toBe(true);
    expect((screen.getByRole("switch", { name: "Factory for foundry" }) as HTMLInputElement).checked).toBe(false);
  });

  it("starts every row collapsed and opens one on its chevron, its runs then its held-up runs between it and the next project", async () => {
    await showRuns();
    expect(document.querySelectorAll("[data-child]")).toHaveLength(0);
    expect(chevron("demo").getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(chevron("demo"));
    expect(chevron("demo").getAttribute("aria-expanded")).toBe("true");
    const rows = children("demo");
    expect(rows.map((r) => r.textContent)).toEqual([expect.stringContaining("Rework the form"), expect.stringContaining("Second run"), expect.stringContaining("#7"), expect.stringContaining("#8")]);
    const parent = chevron("demo").closest("tr")!;
    const next = chevron("foundry").closest("tr")!;
    for (const row of rows) {
      expect(parent.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(row.compareDocumentPosition(next) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(within(row).queryByRole("checkbox")).toBeNull();
      expect(within(row).queryByRole("switch")).toBeNull();
      expect(within(row).queryByRole("combobox")).toBeNull();
    }
    expect(children("foundry")).toHaveLength(0);
  });

  describe("with one Factory switch, the child rows", () => {
    const span = (row: HTMLElement) => Array.from(row.querySelectorAll(":scope > td")).reduce((n, cell) => n + ((cell as HTMLTableCellElement).colSpan || 1), 0);

    it("span as many columns as the table has, for runs, held-up runs and none", async () => {
      await showRuns({ statuses: { p1: status("p1", { runs: [live, second], held_up: [stuck, asking] }), p2: status("p2") } });
      const table = screen.getByRole("table");
      const columns = table.querySelectorAll("colgroup > col").length;
      expect(table.querySelectorAll("thead > tr > *").length).toBe(columns);
      fireEvent.click(chevron("demo"));
      fireEvent.click(chevron("foundry"));
      const rows = [...children("demo"), ...children("foundry")];
      expect(rows).toHaveLength(5);
      for (const row of rows) expect(span(row)).toBe(columns);
    });
  });

  it("collapses an open row on its chevron, and keeps several open at once", async () => {
    await showRuns();
    fireEvent.click(chevron("demo"));
    fireEvent.click(chevron("foundry"));
    expect(children("demo")).toHaveLength(4);
    expect(children("foundry")).toHaveLength(1);
    fireEvent.click(chevron("demo"));
    expect(chevron("demo").getAttribute("aria-expanded")).toBe("false");
    expect(children("demo")).toHaveLength(0);
    expect(children("foundry")).toHaveLength(1);
  });

  it("toggles a row clicked anywhere outside a control, and not on a control", async () => {
    await showRuns();
    fireEvent.click(within(block("demo")).getByText("/tmp/demo.git"));
    expect(chevron("demo").getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(input("GitHub logins for demo"));
    fireEvent.click(screen.getByRole("switch", { name: "Factory for demo" }));
    expect(chevron("demo").getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(within(block("demo")).getByText("demo"));
    expect(chevron("demo").getAttribute("aria-expanded")).toBe("false");
  });

  it("does not toggle a row on its priority select", async () => {
    await showRuns();
    fireEvent.click(screen.getByLabelText("Priority for demo"));
    expect(chevron("demo").getAttribute("aria-expanded")).toBe("false");
  });

  it("shows a live run's title, issue, place, step, minutes, pull request and workspace", async () => {
    await showRuns();
    fireEvent.click(chevron("demo"));
    const [row] = children("demo");
    const r = within(row);
    expect(r.getByText("Rework the form")).toBeDefined();
    expect(r.getByRole("link", { name: "#42" }).getAttribute("href")).toBe("https://github.com/o/demo/issues/42");
    expect(row.textContent).toContain("studio");
    expect(r.getByText("building").className).toContain("text-sky-300");
    expect(r.getByText("17 min")).toBeDefined();
    expect(r.getByRole("link", { name: "PR #43" }).getAttribute("href")).toBe("https://github.com/o/demo/pull/43");
    const open = r.getByRole("link", { name: "fac/42-1" });
    expect(open.textContent).toBe("↗");
    expect(open.getAttribute("href")).toBe("/terminals/t1");
    const [, other] = children("demo");
    expect(within(other).queryByRole("link", { name: /^PR #/ })).toBeNull();
    expect(within(other).getByText("workspace not here yet")).toBeDefined();
  });

  it("shows a held run's issue, machine or a dash, its kind coloured, no minutes and its reason in full as a title", async () => {
    await showRuns();
    fireEvent.click(chevron("demo"));
    const [, , held, asked] = children("demo");
    expect(within(held).getByRole("link", { name: "#7" }).getAttribute("href")).toBe("https://github.com/o/demo/issues/7");
    expect(held.textContent).toContain("studio");
    expect(within(held).getByText("stuck").className).toContain("text-red-400");
    expect(within(held).queryByText(/ min$/)).toBeNull();
    const reason = within(held).getByText("the gate failed 3 times in a row on the same check");
    expect(reason.getAttribute("title")).toBe("the gate failed 3 times in a row on the same check");
    expect(reason.className).toContain("truncate");
    expect(within(held).getByText("workspace not here")).toBeDefined();
    expect(within(asked).getByText("needs info").className).toContain("text-amber-300");
    expect(within(asked).getByText("—")).toBeDefined();
  });

  it("wraps where a live or held run runs instead of cutting the machine's name", async () => {
    await showRuns();
    fireEvent.click(chevron("demo"));
    const [live, , held] = children("demo");
    for (const row of [live, held]) {
      const cell = row.querySelectorAll(":scope > td")[2];
      expect(cell.textContent).toContain("studio");
      expect(cell.className.split(" ")).toContain("break-words");
      expect(cell.className.split(" ")).not.toContain("truncate");
    }
  });

  it("shows a held run's title over its issue when the status has one", async () => {
    await show({ factory: both, machines: fleetMachines, statuses: { p1: status("p1", { held_up: [{ ...stuck, title: "Fix the flaky gate" }] }) } });
    fireEvent.click(chevron("demo"));
    const [row] = children("demo");
    const cell = row.querySelectorAll(":scope > td")[1];
    expect(cell.textContent).toBe("Fix the flaky gate#7");
    expect(within(row).getByRole("link", { name: "#7" })).toBeDefined();
  });

  it("shows a project's held-up runs when it has no live run", async () => {
    await show({ factory: both, machines: fleetMachines, statuses: { p1: status("p1", { held_up: [stuck] }) } });
    fireEvent.click(chevron("demo"));
    const rows = children("demo");
    expect(rows).toHaveLength(1);
    expect(within(rows[0]).getByRole("link", { name: "#7" })).toBeDefined();
    expect(rows[0].textContent).not.toContain("No runs right now.");
  });

  it("names a held run on Vims by its integration's label, not its machine id", async () => {
    const onVims = heldUp({ run: "o__demo__9__1", kind: "stuck", reason: "the Vims workspace stopped", machine: "vims" });
    await show({ factory: both, machines: fleetMachines, statuses: { p1: status("p1", { held_up: [onVims] }) } });
    fireEvent.click(chevron("demo"));
    const [row] = children("demo");
    expect(row.querySelectorAll("td")[2].textContent).toBe("Vims");
  });

  it("says No runs right now. for a status with none, and No status yet. for a project with no status", async () => {
    await show({ factory: both, statuses: { p1: status("p1") } });
    fireEvent.click(chevron("demo"));
    fireEvent.click(chevron("foundry"));
    expect(children("demo").map((r) => r.textContent)).toEqual(["No runs right now."]);
    expect(children("foundry").map((r) => r.textContent)).toEqual(["No status yet."]);
  });

  it("gives a Vims run's child row its Vims workspace, as the Factory view's Live row does", async () => {
    const hosted = liveRun({ run: "o__demo__50__1", title: "On Vims", step: "building", machine: "vims", workspaces: [], sessions: [], host: { kind: "vims", workspace: "demo-50", unreachable: false } });
    await show({ factory: both, statuses: { p1: status("p1", { runs: [hosted] }) } });
    fireEvent.click(chevron("demo"));
    const [row] = children("demo");
    expect(row.textContent).toContain("demo-50");
    expect(row.textContent).not.toContain("workspace not here yet");
  });

  it("shows the Vims fields only in the open row, below its child rows", async () => {
    await show({ factory: { p1: off, p2: off }, vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 } });
    expect(screen.queryByRole("switch", { name: "Overflow to Vims for foundry" })).toBeNull();
    fireEvent.click(chevron("foundry"));
    const vims = within(block("foundry")).getByTestId("vims-block");
    const [empty] = children("foundry");
    expect(empty.compareDocumentPosition(vims) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(vims).getByRole("switch", { name: "Overflow to Vims for foundry" })).toBeDefined();
  });

  it("keeps a row open while a Vims field is changed or refused", async () => {
    mockFetch(json(409, { error: "no such template", field: "template" }));
    await show({ factory: { p1: off, p2: off }, vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 }, projectHost: { p2: { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" } } });
    fireEvent.click(chevron("foundry"));
    type("Vims template for foundry", "other");
    fireEvent.click(chevron("foundry"));
    expect(chevron("foundry").getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Save 1 change" }));
    await within(block("foundry")).findByText("no such template");
    fireEvent.click(chevron("foundry"));
    expect(chevron("foundry").getAttribute("aria-expanded")).toBe("true");
    expect(input("Vims template for foundry").closest("[data-row]")!.textContent).toContain("no such template");
  });

  it("ignores the chevron and a row click while a Vims field holds the row open, so it stays open once the hold ends", async () => {
    await show({ factory: { p1: off, p2: off }, vims: { kind: "vims", login: "tomkaczocha", vcpu_limit: 8 }, projectHost: { p2: { kind: "vims", on: false, paused: false, login: "", template: "tpl", gate_template: "" } } });
    fireEvent.click(chevron("foundry"));
    type("Vims template for foundry", "other");
    expect(chevron("foundry").hasAttribute("disabled")).toBe(true);
    fireEvent.click(chevron("foundry"));
    fireEvent.click(within(block("foundry")).getByText("foundry"));
    type("Vims template for foundry", "tpl");
    expect(chevron("foundry").hasAttribute("disabled")).toBe(false);
    expect(chevron("foundry").getAttribute("aria-expanded")).toBe("true");
  });

  describe("coverage", () => {
    const machines = [machine("m1", "personal-mac"), machine("m2", "studio-mini")];
    const factory = { p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" as const } };

    it("reads held on N/N machines when every machine it knows holds the login", async () => {
      await show({ factory, machines, held: { m1: held(["os-factory"]), m2: held(["os-factory"]) } });
      const line = within(block("demo")).getByTestId("coverage");
      expect(line.textContent).toBe("held on 2/2 machines");
      expect(line.getAttribute("title")).toBe("os-factory");
      expect(line.className).not.toContain("text-amber-300");
    });

    it("gives each fully held login its own compact line, titled with that login", async () => {
      const two = { p1: { ...factory.p1, logins: ["os-factory", "os-backup"] } };
      await show({ factory: two, machines, held: { m1: held(["os-factory", "os-backup"]), m2: held(["os-factory", "os-backup"]) } });
      const lines = within(block("demo")).getAllByTestId("coverage");
      expect(lines.map((l) => l.textContent)).toEqual(["held on 2/2 machines", "held on 2/2 machines"]);
      expect(lines.map((l) => l.getAttribute("title"))).toEqual(["os-factory", "os-backup"]);
    });

    it("reads held on N/N machines in amber when every machine it knows holds the login but none is online", async () => {
      const away = [machine("m1", "personal-mac", "offline"), machine("m2", "studio-mini", "offline")];
      await show({ factory, machines: away, held: { m1: held(["os-factory"]), m2: held(["os-factory"]) } });
      const line = within(block("demo")).getByTestId("coverage");
      expect(line.textContent).toBe("held on 2/2 machines");
      expect(line.className).toContain("text-amber-300");
    });

    it("keeps the amber line when no online machine reports the login and a machine is missing it", async () => {
      const away = [machine("m1", "personal-mac", "offline"), machine("m2", "studio-mini", "offline")];
      await show({ factory, machines: away, held: { m1: held(["os-factory"]), m2: held([]) } });
      expect(within(block("demo")).getByTestId("coverage").textContent).toBe("No online machine reports holding this login.");
    });

    it("keeps the amber line, not held on 0/0 machines, when it knows no machine", async () => {
      await show({ factory, machines: [], held: {} });
      expect(within(block("demo")).getByTestId("coverage").textContent).toBe("No online machine reports holding this login.");
    });

    it("does not toggle the row on a machine link in the full line", async () => {
      await show({ factory, machines, held: { m1: held(["os-factory"]), m2: held([]) } });
      fireEvent.click(within(within(block("demo")).getByTestId("coverage")).getByRole("link", { name: "personal-mac" }));
      expect(chevron("demo").getAttribute("aria-expanded")).toBe("false");
    });

    it("keeps the full line when a machine does not hold it", async () => {
      await show({ factory, machines, held: { m1: held(["os-factory"]), m2: held([]) } });
      expect(within(block("demo")).getByTestId("coverage").textContent).toBe("os-factory · held on personal-mac · not on studio-mini");
    });
  });

  describe("the Director login's coverage line", () => {
    const DIR = "fm-director";
    const at = (m: MachineView): MachineView => ({ ...m, acting: true });
    const on = (director: string) => ({ p1: { on: true, logins: ["os-factory"], login: "os-factory", paused: false, priority: "normal" as const, director } });
    const three = (acting?: string) => [machine("m1", "personal-mac"), machine("m2", "studio-mini"), machine("m3", "build-box")].map((m) => (m.id === acting ? at(m) : m));
    const directorLine = (name: string) => input(`Director login for ${name}`).closest("td")!.querySelector<HTMLElement>('[data-testid="coverage"]');

    it("reads held on N/N machines when every machine holds the Director login, titled with the login", async () => {
      await show({ factory: on(DIR), machines: three("m1"), held: { m1: held([DIR]), m2: held([DIR]), m3: held([DIR]) } });
      const line = directorLine("demo")!;
      expect(line.textContent).toBe("held on 3/3 machines");
      expect(line.getAttribute("title")).toBe(DIR);
      expect(line.className).not.toContain("text-amber-300");
    });

    it("is the factory logins' line when some machines hold it and the acting coordinator is among them", async () => {
      await show({ factory: on(DIR), machines: three("m1"), held: { m1: held([DIR]), m2: held([DIR]), m3: held([]) } });
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac, studio-mini · not on build-box`);
      expect(line.className).not.toContain("text-amber-300");
    });

    it("is amber and ends naming the acting coordinator, once, when it does not hold the login", async () => {
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held([DIR]), m2: held([]), m3: held([]) } });
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac · not on studio-mini · not on build-box, the acting coordinator`);
      expect(line.className).toContain("text-amber-300");
      expect(within(line).getAllByRole("link", { name: "build-box" })).toHaveLength(1);
      expect(within(line).getByRole("link", { name: "build-box" }).getAttribute("href")).toBe("/settings/machines/m3");
    });

    it("is amber and names the acting coordinator as not holding it when its holding is unknown, leaving it out of unknown on", async () => {
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held([DIR]), m2: held([DIR]) } });
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac, studio-mini · not on build-box, the acting coordinator`);
      expect(line.className).toContain("text-amber-300");
    });

    it("is amber and names each machine when no machine holds it", async () => {
      await show({ factory: on(DIR), machines: three("m1"), held: { m1: held([]), m2: held([]), m3: held([]) } });
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · not on studio-mini, build-box · not on personal-mac, the acting coordinator`);
      expect(line.className).toContain("text-amber-300");
    });

    it("is the factory logins' line, with its colours and wording, when no machine is marked acting", async () => {
      await show({ factory: on(DIR), machines: three(), held: { m1: held([DIR]), m2: held([]), m3: held([]) } });
      const line = directorLine("demo")!;
      expect(line.textContent).toBe(`${DIR} · held on personal-mac · not on studio-mini, build-box`);
      expect(line.className).not.toContain("text-amber-300");
    });

    it("keeps the factory logins' amber wording when no machine is marked acting and none holds it", async () => {
      await show({ factory: on(DIR), machines: three(), held: { m1: held([]), m2: held([]), m3: held([]) } });
      const line = directorLine("demo")!;
      expect(line.textContent).toBe("No online machine reports holding this login.");
      expect(line.className).toContain("text-amber-300");
    });

    it("leaves the factory logins' line alone when the acting coordinator does not hold a factory login", async () => {
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held(["os-factory", DIR]), m2: held(["os-factory", DIR]), m3: held([DIR]) } });
      const logins = input("GitHub logins for demo").closest("td")!.querySelector<HTMLElement>('[data-testid="coverage"]')!;
      expect(logins.textContent).toBe("os-factory · held on personal-mac, studio-mini · not on build-box");
      expect(logins.className).not.toContain("text-amber-300");
      expect(directorLine("demo")!.textContent).toBe("held on 3/3 machines");
    });

    it("shows no line for a project with no saved Director login, or whose factory is off", async () => {
      await show({ factory: { ...on(""), p2: { ...off, director: DIR } }, machines: three("m1"), held: { m1: held([DIR]) } });
      expect(directorLine("demo")).toBeNull();
      expect(directorLine("foundry")).toBeNull();
    });

    it("follows the saved Director login, not the one being typed", async () => {
      await show({ factory: on(""), machines: three("m1"), held: { m1: held([DIR]), m2: held([DIR]), m3: held([DIR]) } });
      type("Director login for demo", DIR);
      expect(directorLine("demo")).toBeNull();
    });

    it("fetches no secret to draw the line", async () => {
      const calls = mockFetch();
      await show({ factory: on(DIR), machines: three("m3"), held: { m1: held([DIR]), m2: held([]), m3: held([]) } });
      expect(directorLine("demo")).not.toBeNull();
      expect(calls.filter((c) => /secret|token/i.test(c.url))).toEqual([]);
    });
  });

  describe("Add project", () => {
    it("opens the Add form in a dialog from the header, and closes it and picks the project once added", async () => {
      mockFetch(json(201, { id: "p9" }));
      function Draft() {
        return <output aria-label="Picked">{useComposerDraft("task")[0].projectId}</output>;
      }
      await renderApp(
        <>
          <Draft />
          <FactoryContext.Provider value={both}>
            <SettingsProjects {...pageProps({ state: { ...emptyState, synced: true, settings: settings({ projects }) } })} />
          </FactoryContext.Provider>
        </>,
      );
      expect(screen.queryByLabelText("Name")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Add project" }));
      const dialog = screen.getByRole("dialog", { name: "Add project" });
      fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "api" } });
      fireEvent.change(within(dialog).getByLabelText("Repo URL"), { target: { value: "git@github.com:o/api.git" } });
      fireEvent.click(within(dialog).getByRole("button", { name: "Add" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      expect(screen.getByRole("status", { name: "Picked" }).textContent).toBe("p9");
    });
  });
});

describe("SettingsProjects: the repo field's example", () => {
  it("shows an HTTPS repo address in the Add form, the shape the factory can use", async () => {
    await show();
    openAdd();
    expect(within(screen.getByRole("dialog", { name: "Add project" })).getByLabelText<HTMLInputElement>("Repo URL").placeholder).toBe("https://github.com/org/repo");
  });
});

describe("SettingsProjects: the merge queue", () => {
  const route = "GET /api/projects/:id/merge-queue";
  const waits = "Every pull request that passed its gate and its review joins by itself. Still waits for a person: one in a project with review: off, one taken out of the queue, and one the queue could not merge.";
  const queue = () => within(block("foundry")).queryByTestId("merge-queue-block");
  const mode = () => within(queue()!).getByLabelText("Merge queue for foundry") as HTMLSelectElement;
  const orders = () => within(queue()!).getByRole("switch", { name: "Release Manager orders the queue for foundry" }) as HTMLInputElement;
  const choices = () => Array.from(mode().options).map((o) => [o.textContent, o.disabled]);
  const choose = (value: string) => fireEvent.change(mode(), { target: { value } });
  const save = () => fireEvent.click(within(bar()!).getByRole("button", { name: /^Save/ }));
  const stored = (over: Partial<ProjectFactory>) => ({ ...both, p2: { ...both.p2, ...over } });

  async function open(answer: unknown, { factory = both, routes = {} }: { factory?: Record<string, ProjectFactory>; routes?: Routes } = {}) {
    const daemon = fakeDaemon({ [route]: () => json(200, answer), ...routes });
    await show({ factory });
    openRuns("foundry");
    await waitFor(() => expect(queue()).not.toBeNull());
    return daemon;
  }

  it("shows the three modes and the Release Manager switch once the route answers open, as the setting holds them", async () => {
    await open({ open: true });
    expect(within(queue()!).getByRole("heading", { name: "Merge queue" })).toBeDefined();
    expect(within(queue()!).getByText("Release Manager orders the queue")).toBeDefined();
    expect(choices()).toEqual([
      ["Off", false],
      ["When I press", false],
      ["Automatic", false],
    ]);
    expect(mode().value).toBe("off");
    expect(orders().checked).toBe(true);
    expect(queue()!.textContent).not.toContain("Waits for");
    expect(queue()!.textContent).not.toContain("Still waits for a person");
  });

  it("shows a stored mode and a Release Manager turned off", async () => {
    await open({ open: true }, { factory: stored({ merge_queue: "press", release_manager: false }) });
    expect(mode().value).toBe("press");
    expect(orders().checked).toBe(false);
    expect(bar()).toBeNull();
  });

  it.each([
    ["says it is shut", () => json(200, { open: false })],
    ["says it is shut and names machines", () => json(200, { open: false, waits_for: ["machine-1"] })],
    ["is one this build does not have", () => json(404, { error: "not found" })],
    ["is not a boolean", () => json(200, { open: "true" })],
  ])("does not show the queue's block when the route's answer %s", async (_, reply) => {
    const daemon = fakeDaemon({ [route]: reply });
    await show({ factory: stored({ merge_queue: "auto" }) });
    openRuns("foundry");
    await waitFor(() => expect(daemon.reads.map((c) => c.url)).toContain("/api/projects/p2/merge-queue"));
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(queue()).toBeNull();
    expect(screen.queryByText("Merge queue")).toBeNull();
    expect(screen.queryByText("Release Manager orders the queue")).toBeNull();
  });

  describe("with the route shut", () => {
    const label = "Merges through its queue";
    const through = () => within(block("foundry")).queryByRole("switch", { name: `${label} for foundry` }) as HTMLInputElement | null;

    async function shut(factory: Record<string, ProjectFactory>, routes: Routes = {}) {
      const daemon = fakeDaemon({ [route]: () => json(200, { open: false }), ...routes });
      await show({ factory });
      openRuns("foundry");
      await waitFor(() => expect(daemon.reads.map((c) => c.url)).toContain("/api/projects/p2/merge-queue"));
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 0));
      });
      return daemon;
    }

    it.each([
      ["press", "When I press"],
      ["auto", "Automatic"],
    ] as const)("lets a person turn off a stored %s, and nothing else", async (merge_queue, words) => {
      const daemon = await shut(stored({ merge_queue }), { "POST /api/projects/p2/factory": () => json(200, { factory: { ...both.p2, merge_queue: "off" } }) });
      expect(queue()).toBeNull();
      expect(through()!.checked).toBe(true);
      expect(within(block("foundry")).getByText(/^This build has no merge queue yet\./)).toBeDefined();
      fireEvent.click(through()!);
      expect(within(bar()!).getByLabelText("foundry merge queue").textContent).toContain(`${words} → Off`);
      expect(through()!.checked).toBe(false);
      fireEvent.click(through()!);
      expect(bar()).toBeNull();
      fireEvent.click(through()!);
      save();
      await waitFor(() => expect(bar()).toBeNull());
      expect(posts(daemon.reads).at(-1)!.body).toEqual({ on: true, paused: false, logins: ["ops"], merge_queue: "off" });
      expect(through()).toBeNull();
    });

    it("shows nothing of the queue for a project whose queue is off", async () => {
      await shut(stored({ release_manager: false }));
      expect(queue()).toBeNull();
      expect(through()).toBeNull();
    });

    it("shows why a turn off was refused", async () => {
      await shut(stored({ merge_queue: "auto" }), { "POST /api/projects/p2/factory": () => json(422, { error: "Not now.", field: "merge_queue" }) });
      fireEvent.click(through()!);
      save();
      expect(await within(block("foundry")).findByText("Not now.")).toBeDefined();
    });

    it("is locked with the reason while the acting coordinator is too old for a factory setting", async () => {
      const PEER = "machine-2";
      const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: null, workspaces: [] });
      fakeDaemon({ [route]: () => json(200, { open: false }) });
      const state = { ...emptyState, synced: true, settings: settings({ projects }), protocol: 33, protocols: { [PEER]: MIN_PROTOCOL - 1 } };
      await renderApp(
        <FactoryContext.Provider value={stored({ merge_queue: "auto" })}>
          <SettingsProjects {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
        </FactoryContext.Provider>,
      );
      openRuns("foundry");
      await waitFor(() => expect(through()).not.toBeNull());
      expect(through()!.disabled).toBe(true);
      expect(through()!.closest("tr")!.textContent).toContain(`A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`);
    });
  });

  it("leaves turning off to the block once the route answers open", async () => {
    await open({ open: true }, { factory: stored({ merge_queue: "auto" }) });
    expect(within(block("foundry")).queryByRole("switch", { name: "Merges through its queue for foundry" })).toBeNull();
  });

  it("names the machines the queue waits for, and leaves only Off to choose", async () => {
    await open({ open: true, waits_for: ["machine-1", "machine-2"] }, { factory: stored({ merge_queue: "press" }) });
    expect(within(queue()!).getByText("Waits for machine-1, machine-2 to update.")).toBeDefined();
    expect(choices()).toEqual([
      ["Off", false],
      ["When I press", true],
      ["Automatic", true],
    ]);
    expect(mode().value).toBe("press");
    choose("off");
    expect(within(bar()!).getByLabelText("foundry merge queue").textContent).toContain("When I press → Off");
  });

  it("shows why the queue is refused, and leaves only Off to choose", async () => {
    await open({ open: true, refused: "The base branch is protected against the App." });
    expect(within(queue()!).getByText("The base branch is protected against the App.")).toBeDefined();
    expect(choices()).toEqual([
      ["Off", false],
      ["When I press", true],
      ["Automatic", true],
    ]);
    expect(queue()!.textContent).not.toContain("Waits for");
  });

  it("says what still waits for a person when Automatic is chosen, and only then", async () => {
    await open({ open: true });
    choose("press");
    expect(within(queue()!).queryByText(waits)).toBeNull();
    choose("auto");
    expect(within(queue()!).getByText(waits)).toBeDefined();
    choose("off");
    expect(within(queue()!).queryByText(waits)).toBeNull();
    expect(bar()).toBeNull();
  });

  it("sends each of the two only when it was edited, and shows what was saved", async () => {
    const saved = (over: Partial<ProjectFactory>) => () => json(200, { factory: { ...both.p2, ...over } });
    const daemon = await open({ open: true }, { routes: { "POST /api/projects/p2/factory": saved({ merge_queue: "auto" }) } });
    choose("auto");
    expect(within(bar()!).getByLabelText("foundry merge queue").textContent).toContain("Off → Automatic");
    save();
    await waitFor(() => expect(bar()).toBeNull());
    expect(posts(daemon.reads).at(-1)!.body).toEqual({ on: true, paused: false, logins: ["ops"], merge_queue: "auto" });
    expect(mode().value).toBe("auto");

    daemon.answer("POST /api/projects/p2/factory", saved({ merge_queue: "auto", release_manager: false }));
    fireEvent.click(orders());
    expect(within(bar()!).getByLabelText("foundry Release Manager orders the queue").textContent).toContain("on → off");
    save();
    await waitFor(() => expect(bar()).toBeNull());
    expect(posts(daemon.reads).at(-1)!.body).toEqual({ on: true, paused: false, logins: ["ops"], release_manager: false });
    expect(mode().value).toBe("auto");
    expect(orders().checked).toBe(false);
  });

  it("puts a refused mode's words in the block and keeps the row open on them", async () => {
    await open({ open: true }, { routes: { "POST /api/projects/p2/factory": () => json(422, { error: "This build has no merge queue yet.", field: "merge_queue" }) } });
    choose("press");
    save();
    expect(await within(queue()!).findByText("This build has no merge queue yet.")).toBeDefined();
    expect(mode().value).toBe("press");
    openRuns("foundry");
    expect(within(queue()!).getByText("This build has no merge queue yet.")).toBeDefined();
  });

  it("is locked with the reason while the acting coordinator is too old for a factory setting", async () => {
    const PEER = "machine-2";
    const view = (id: string, acting = false): MachineView => ({ id, name: id, listed: true, status: "online", acting, sample: null, workspaces: [] });
    fakeDaemon({ [route]: () => json(200, { open: true }) });
    const state = { ...emptyState, synced: true, settings: settings({ projects }), protocol: 33, protocols: { [PEER]: MIN_PROTOCOL - 1 } };
    await renderApp(
      <FactoryContext.Provider value={both}>
        <SettingsProjects {...pageProps({ state, machines: [view("machine-1"), view(PEER, true)], here: "machine-1" })} />
      </FactoryContext.Provider>,
    );
    openRuns("foundry");
    await waitFor(() => expect(queue()).not.toBeNull());
    expect(mode().disabled).toBe(true);
    expect(orders().disabled).toBe(true);
    expect(within(queue()!).getAllByText(`A factory setting can be edited once the acting coordinator speaks protocol ${MIN_PROTOCOL}`).length).toBeGreaterThan(0);
  });
});

describe("SettingsProjects: factory config", () => {
  const loaded: FactoryConfig = { text: "factory:\n  base: main\n", head: "abc123", branch: "main", errors: [] };
  const path = "/api/projects/p2/factory-config";
  const edited = "factory:\n  base: develop\n";
  const area = () => screen.getByRole("textbox", { name: "Factory config for foundry" }) as HTMLTextAreaElement;
  const propose = () => within(block("foundry")).getByRole("button", { name: "Propose change" }) as HTMLButtonElement;
  const configReads = <T extends { url: string }>(calls: T[]) => calls.filter((c) => c.url.includes("factory-config"));
  const before = (a: Node, b: Node) => expect(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  const showConfig = async (routes: Routes = {}) => {
    const daemon = fakeDaemon({ [`GET ${path}`]: () => json(200, loaded), ...routes });
    await show();
    openRuns("foundry");
    await waitFor(() => expect(area()).toBeDefined());
    return daemon;
  };
  const edit = (text = edited) => fireEvent.change(area(), { target: { value: text } });

  describe("the ignored factory.arbiter key", () => {
    const NOTE = "factory.arbiter is ignored. Turn rulings on in Settings → Director.";
    const notes = () => within(block("foundry")).queryAllByText((_, el) => el?.tagName === "P" && el.textContent === NOTE);

    it("shows the note once, in neutral text inside the In effect block, when the config sets the key", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, arbiter_set: true } satisfies FactoryConfig) });
      await waitFor(() => expect(notes()).toHaveLength(1));
      const note = notes()[0];
      expect(note.querySelector("code")?.textContent).toBe("factory.arbiter");
      expect(note.closest('[role="alert"]')).toBeNull();
      expect(note.getAttribute("role")).toBeNull();
      expect(within(block("foundry")).queryByRole("alert")).toBeNull();
      expect(within(screen.getByRole("region", { name: "In effect" })).getByText((_, el) => el === note)).toBe(note);
      before(note, within(block("foundry")).getByRole("heading", { name: "Factory config" }));
      before(note, area());
    });

    it.each([
      ["the key absent", loaded],
      ["arbiter_set false", { ...loaded, arbiter_set: false }],
      ["arbiter_set not a boolean", { ...loaded, arbiter_set: "true" }],
    ])("shows no note with %s", async (_, answer) => {
      await showConfig({ [`GET ${path}`]: () => json(200, answer) });
      expect(area().value).toBe(loaded.text);
      expect(notes()).toHaveLength(0);
      expect(within(block("foundry")).queryByText(/is ignored/)).toBeNull();
    });
  });

  describe("the merge notes", () => {
    const NOTE = "factory.autonomy: merge needs factory.review: council; the factory will not merge.";
    const OTHER = "factory.merge.max_lines: must be an integer of at least 1; the factory will not merge.";
    const lines = () => within(block("foundry")).queryAllByText((_, el) => el?.tagName === "P" && /the factory will not merge\.$/.test(el.textContent ?? ""));

    it("shows each note as its own neutral line directly after the arbiter note", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, arbiter_set: true, merge_notes: [NOTE, OTHER] } satisfies FactoryConfig) });
      await waitFor(() => expect(lines()).toHaveLength(2));
      const [first, second] = lines();
      expect(first.textContent).toBe(NOTE);
      expect(second.textContent).toBe(OTHER);
      expect(first.className).toBe("mt-2 text-xs text-neutral-400");
      expect(first.closest('[role="alert"]')).toBeNull();
      const arbiter = within(block("foundry")).getByText((_, el) => el?.tagName === "P" && /factory\.arbiter/.test(el.textContent ?? ""));
      expect(arbiter.nextElementSibling).toBe(first);
      expect(first.nextElementSibling).toBe(second);
      expect(within(screen.getByRole("region", { name: "In effect" })).getByText((_, el) => el === first)).toBe(first);
    });

    it("shows a note with no arbiter note", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, merge_notes: [NOTE] } satisfies FactoryConfig) });
      await waitFor(() => expect(lines()).toHaveLength(1));
    });

    it.each([
      ["the key absent", loaded],
      ["an empty list", { ...loaded, merge_notes: [] }],
      ["not an array", { ...loaded, merge_notes: NOTE }],
    ])("shows no note with %s", async (_, answer) => {
      await showConfig({ [`GET ${path}`]: () => json(200, answer) });
      expect(area().value).toBe(loaded.text);
      expect(lines()).toHaveLength(0);
    });

    it("keeps only the strings of the list", async () => {
      await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, merge_notes: [5, NOTE, null, { a: 1 }, OTHER] }) });
      await waitFor(() => expect(lines()).toHaveLength(2));
      expect(lines().map((el) => el.textContent)).toEqual([NOTE, OTHER]);
    });
  });

  describe("In effect", () => {
    const limits = [
      { key: "minutes", value: 60, default: false },
      { key: "gate_retries", value: 1, default: false },
      { key: "checks_minutes", value: 30, default: true },
      { key: "interruption_resumes", value: 2, default: true },
      { key: "review_rounds", value: 10, default: true },
      { key: "stuck_rounds", value: 0, default: true },
      { key: "stuck_window_hours", value: 24, default: true },
    ];
    const withLimits: FactoryConfig = { ...loaded, limits };
    const effect = () => screen.getByRole("region", { name: "In effect" });
    const entries = () =>
      Array.from(effect().querySelectorAll("dl > div")).map((entry) => [
        entry.querySelector("dt")?.textContent ?? "",
        ...Array.from(entry.querySelector("dd")?.children ?? []).map((part) => part.textContent ?? ""),
      ]);
    const showEffect = async (answer: unknown, given: Given = { factory: both }) => {
      fakeDaemon({ [`GET ${path}`]: () => json(200, answer) });
      await show(given);
      openRuns("foundry");
      await waitFor(() => expect(area()).toBeDefined());
    };

    it("sits after the Vims block and above the Factory config heading and its editor", async () => {
      await showEffect(withLimits);
      const heading = within(effect()).getByRole("heading", { name: "In effect" });
      before(within(block("foundry")).getByTestId("vims-block"), heading);
      before(heading, within(block("foundry")).getByRole("heading", { name: "Factory config" }));
      before(effect(), area());
    });

    it("shows the fleet model and effort for Factory, marked fleet, and fable at that effort for Director, every limit in the order answered with default where the file leaves it out, and Loads", async () => {
      await showEffect(withLimits, { factory: both, fleetFactory: { paused: false, poll_seconds: 30, feedback_seconds: 600, max_runs: 3, max_gates: 2, model: "sonnet", effort: "max" } });
      expect(entries()).toEqual([
        ["Factory", "sonnet · max", "fleet"],
        ["Director", "fable · max"],
        ["minutes", "60"],
        ["gate_retries", "1"],
        ["checks_minutes", "30", "default"],
        ["interruption_resumes", "2", "default"],
        ["review_rounds", "10", "default"],
        ["stuck_rounds", "0", "default"],
        ["stuck_window_hours", "24", "default"],
        ["Config", "Loads"],
      ]);
    });

    it("shows the Codex model and effort for Factory while builds are on Codex, and leaves the Director on Claude's effort", async () => {
      await showEffect(withLimits, { factory: both, fleetFactory: { paused: false, poll_seconds: 30, feedback_seconds: 600, max_runs: 3, max_gates: 2, model: "sonnet", effort: "max", codex: { model: "gpt-5.6-sol", effort: "medium" } } });
      expect(entries().slice(0, 2)).toEqual([
        ["Factory", "gpt-5.6-sol · medium", "fleet"],
        ["Director", "fable · max"],
      ]);
    });

    it("shows the fleet defaults when the shared settings hold no factory settings", async () => {
      await showEffect(withLimits);
      expect(entries().slice(0, 2)).toEqual([
        ["Factory", "opus · high", "fleet"],
        ["Director", "fable · high"],
      ]);
    });

    it("links Factory and Director to Settings → Factory", async () => {
      await showEffect(withLimits);
      for (const name of ["Factory", "Director"]) expect(within(effect()).getByRole("link", { name }).getAttribute("href")).toBe("/settings/factory");
    });

    it("shows each error of a config that does not load in place of Loads, once in the whole block", async () => {
      await showEffect({ ...loaded, errors: [{ field: "factory.gate", message: "must not be empty" }, { message: "the .dw/config.yml on main is missing" }] } satisfies FactoryConfig);
      expect(within(effect()).queryByText("Loads")).toBeNull();
      const title = within(effect()).getByText("This config does not load:");
      const first = within(effect()).getByText("factory.gate: must not be empty");
      before(title, first);
      before(first, within(effect()).getByText("the .dw/config.yml on main is missing"));
      expect(within(block("foundry")).getAllByText("This config does not load:")).toHaveLength(1);
      expect(within(block("foundry")).getAllByText("factory.gate: must not be empty")).toHaveLength(1);
      expect(entries().map((entry) => entry[0])).toEqual(["Factory", "Director", "Config"]);
    });

    it("shows only the model lines and the state for an answer with no limits, as an older daemon gives", async () => {
      await showEffect(loaded);
      expect(entries()).toEqual([
        ["Factory", "opus · high", "fleet"],
        ["Director", "fable · high"],
        ["Config", "Loads"],
      ]);
    });

    it("leaves out a limit entry that is not a key, a number and a flag", async () => {
      await showEffect({ ...loaded, limits: [{ key: "minutes", value: 60, default: false }, { key: "gate_retries", value: "1", default: false }, { key: 5, value: 1, default: true }, { key: "review_rounds", value: 10 }, null, "stuck_rounds"] });
      expect(entries()).toEqual([
        ["Factory", "opus · high", "fleet"],
        ["Director", "fable · high"],
        ["minutes", "60"],
        ["Config", "Loads"],
      ]);
    });

    it("shows the model lines but no state while the config is read, and Loading… once", async () => {
      fakeDaemon({ [`GET ${path}`]: () => new Promise<Response>(() => {}) });
      await show();
      openRuns("foundry");
      await waitFor(() => expect(entries()).toEqual([
        ["Factory", "opus · high", "fleet"],
        ["Director", "fable · high"],
      ]));
      expect(within(block("foundry")).getAllByText("Loading…")).toHaveLength(1);
    });

    it("does not read the factory's idle reason", async () => {
      fakeDaemon({ [`GET ${path}`]: () => json(200, withLimits) });
      await show({ factory: both, statuses: { p2: { ...factoryStatus("p2", {}).p2, idle: "the gate is red on main" } } });
      openRuns("foundry");
      await waitFor(() => expect(area()).toBeDefined());
      expect(within(effect()).queryByText(/the gate is red on main/)).toBeNull();
      expect(entries().at(-1)).toEqual(["Config", "Loads"]);
    });
  });

  it("shows no block for a project whose repo is a local path, and reads nothing for it", async () => {
    const daemon = fakeDaemon({});
    await show();
    openRuns("demo");
    expect(within(block("demo")).queryByRole("heading", { name: "Factory config" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "Factory config for demo" })).toBeNull();
    expect(configReads(daemon.reads)).toHaveLength(0);
  });

  it("reads the config only once the row opens, shows Loading… until it answers, then its text in a textarea after the Vims block", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = fakeDaemon({ [`GET ${path}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    await show();
    expect(configReads(daemon.reads)).toHaveLength(0);
    openRuns("foundry");
    const heading = within(block("foundry")).getByRole("heading", { name: "Factory config" });
    before(within(block("foundry")).getByTestId("vims-block"), heading);
    await waitFor(() => expect(configReads(daemon.reads)).toEqual([expect.objectContaining({ url: path, method: "GET" })]));
    expect(within(block("foundry")).getByText("Loading…")).toBeDefined();
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
    await act(async () => answer(json(200, loaded)));
    await waitFor(() => expect(area().value).toBe(loaded.text));
    expect(within(block("foundry")).queryByText("Loading…")).toBeNull();
    expect(within(block("foundry")).queryByText("This config does not load:")).toBeNull();
  });

  it("lists each error of a config that does not load above the textarea, one line each as field: message", async () => {
    await showConfig({
      [`GET ${path}`]: () =>
        json(200, { ...loaded, errors: [{ field: "factory.gate", message: "must not be empty" }, { field: "factory.base", message: "is not a branch" }] } satisfies FactoryConfig),
    });
    const title = within(block("foundry")).getByText("This config does not load:");
    const first = within(block("foundry")).getByText("factory.gate: must not be empty");
    const second = within(block("foundry")).getByText("factory.base: is not a branch");
    before(title, first);
    before(first, second);
    before(second, area());
  });

  it("shows a load error with no field as its message alone", async () => {
    await showConfig({ [`GET ${path}`]: () => json(200, { ...loaded, text: "", errors: [{ message: "the .dw/config.yml on main is missing" }] } satisfies FactoryConfig) });
    expect(area().value).toBe("");
    expect(within(block("foundry")).getByText("the .dw/config.yml on main is missing")).toBeDefined();
  });

  it.each([
    ["no errors list", { text: loaded.text, head: "abc123", branch: "main" }, loaded.text],
    ["errors that are not problems", { ...loaded, errors: [{ field: "factory.gate" }, "is not a branch", null] }, loaded.text],
  ])("reads a config answer with %s as a config with no errors", async (_, answer, text) => {
    await showConfig({ [`GET ${path}`]: () => json(200, answer) });
    expect(area().value).toBe(text);
    expect(within(block("foundry")).queryByText("This config does not load:")).toBeNull();
  });

  it.each([
    ["no text", { head: "abc123", branch: "main", errors: [] }],
    ["no head", { text: loaded.text, branch: "main", errors: [] }],
    ["no branch", { text: loaded.text, head: "abc123", errors: [] }],
  ])("says the daemon gives no factory config for an answer with %s, and shows no textarea", async (_, answer) => {
    fakeDaemon({ [`GET ${path}`]: () => json(200, answer) });
    await show();
    openRuns("foundry");
    await waitFor(() => expect(within(block("foundry")).getByRole("alert").textContent).toBe("This daemon gives no factory config."));
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
  });

  it("shows why the config could not be read when the read is refused", async () => {
    fakeDaemon({ [`GET ${path}`]: () => json(409, { error: "foundry has no factory login, so its factory config cannot be read or changed: add one in its factory settings" }) });
    await show();
    openRuns("foundry");
    await waitFor(() => expect(within(block("foundry")).getByRole("alert").textContent).toBe("foundry has no factory login, so its factory config cannot be read or changed: add one in its factory settings"));
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
    expect(within(block("foundry")).queryByText("Loading…")).toBeNull();
  });

  it("keeps Propose change disabled while the text is what loaded, and never puts the edit in the Unsaved changes bar", async () => {
    await showConfig();
    expect(propose().disabled).toBe(true);
    edit();
    expect(propose().disabled).toBe(false);
    expect(bar()).toBeNull();
    edit(loaded.text);
    expect(propose().disabled).toBe(true);
    expect(bar()).toBeNull();
  });

  it("posts the text with the head it read, links the pull request opened, and keeps the text", async () => {
    const url = "https://github.com/o/foundry/pull/42";
    const daemon = await showConfig({ [`POST ${path}`]: () => json(200, { url, number: 42 }) });
    edit();
    fireEvent.click(propose());
    const opened = await within(block("foundry")).findByText("Pull request opened:");
    expect(posts(configReads(daemon.reads))).toEqual([{ url: path, method: "POST", body: { text: edited, head: "abc123" } }]);
    const link = within(opened.parentElement!).getByRole("link", { name: "PR #42" });
    expect(link.getAttribute("href")).toBe(url);
    expect(area().value).toBe(edited);
    expect(bar()).toBeNull();
  });

  it("does not offer to propose the text it just opened a pull request for again, until it is edited", async () => {
    await showConfig({ [`POST ${path}`]: () => json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 }) });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    expect(propose().disabled).toBe(true);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("shows each error of a 422 under the textarea and keeps the text", async () => {
    await showConfig({
      [`POST ${path}`]: () =>
        json(422, { error: "the .dw/config.yml does not load: must not be empty; is not a branch", errors: [{ field: "factory.gate", message: "must not be empty" }, { field: "factory.base", message: "is not a branch" }] }),
    });
    edit();
    fireEvent.click(propose());
    const first = await within(block("foundry")).findByText("factory.gate: must not be empty");
    const second = within(block("foundry")).getByText("factory.base: is not a branch");
    before(area(), first);
    before(first, second);
    expect(within(block("foundry")).queryByText("Pull request opened:")).toBeNull();
    expect(area().value).toBe(edited);
  });

  it("shows a 422 that carries only an error as its message", async () => {
    await showConfig({ [`POST ${path}`]: () => json(422, { error: "nothing changed" }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText("nothing changed"));
    expect(area().value).toBe(edited);
  });

  it("shows a 409's message under the textarea and keeps the text", async () => {
    await showConfig({ [`POST ${path}`]: () => json(409, { error: "the default branch moved since you read the config: look again" }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText("the default branch moved since you read the config: look again"));
    expect(within(block("foundry")).queryByText("Pull request opened:")).toBeNull();
    expect(area().value).toBe(edited);
  });

  it("holds Propose change while a proposal is in flight, so a second click sends nothing", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = await showConfig({ [`POST ${path}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    edit();
    fireEvent.click(propose());
    await waitFor(() => expect(propose().disabled).toBe(true));
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(1);
    await act(async () => answer(json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 })));
    expect(await within(block("foundry")).findByText("Pull request opened:")).toBeDefined();
  });

  it.each([
    [500, "github said: Internal Server Error"],
    [502, "github said: HTTP 403: Resource not accessible: branch foundry/config-1 may hold the change, and a pull request from it may be open: look for both on GitHub before proposing again"],
    [504, "the link to w2 went down before it answered, so the proposal may have run there: a foundry/config-* branch and a pull request from it may be open; look for both on GitHub before proposing again"],
  ])("holds Propose change for the same text after a %i, which says the proposal may have run, until it is edited", async (status, lost) => {
    await showConfig({ [`POST ${path}`]: () => json(status, { error: lost }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText(lost));
    expect(propose().disabled).toBe(true);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("holds Propose change for the same text after a 409 that says the proposal may have run, and does not read the config again", async () => {
    const said = "gh: Bad credentials (HTTP 401): branch foundry/config-1 may hold the change, and a pull request from it may be open: look for both on GitHub before proposing again";
    const daemon = await showConfig({ [`POST ${path}`]: () => json(409, { error: said, reason: "may_have_run" }) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText(said));
    expect(propose().disabled).toBe(true);
    expect(daemon.reads.filter((c) => c.url === path && c.method === "GET")).toHaveLength(1);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("still shows a proposal sent before the row closed, and holds its text, when the row opens again", async () => {
    let answer: (response: Response) => void = () => {};
    const daemon = await showConfig({ [`POST ${path}`]: () => new Promise<Response>((resolve) => (answer = resolve)) });
    edit();
    fireEvent.click(propose());
    await waitFor(() => expect(posts(configReads(daemon.reads))).toHaveLength(1));
    openRuns("foundry");
    openRuns("foundry");
    await waitFor(() => expect(area().value).toBe(loaded.text));
    edit();
    expect(propose().disabled).toBe(true);
    openRuns("foundry");
    await act(async () => answer(json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 })));
    openRuns("foundry");
    await waitFor(() => expect(area().value).toBe(loaded.text));
    const opened = within(block("foundry")).getByText("Pull request opened:");
    expect(within(opened.parentElement!).getByRole("link", { name: "PR #42" })).toBeDefined();
    edit();
    expect(propose().disabled).toBe(true);
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(1);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("still says a proposal may have run, and holds its text, after the row closes and opens again", async () => {
    const lost = "github said: Internal Server Error";
    await showConfig({ [`POST ${path}`]: () => json(500, { error: lost }) });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText(lost);
    openRuns("foundry");
    openRuns("foundry");
    await waitFor(() => expect(area().value).toBe(loaded.text));
    expect(within(block("foundry")).getByText(lost)).toBeDefined();
    edit();
    expect(propose().disabled).toBe(true);
  });

  it.each([
    [422, { error: "nothing changed" }],
    [503, { error: "this machine no longer acts as coordinator, so nothing was read or changed; send it again" }],
  ])("keeps holding a text that opened a pull request after a later proposal of another text gets a %i, here and after the row reopens", async (status, refusal) => {
    const other = "factory:\n  base: trunk\n";
    const daemon = await showConfig({
      [`POST ${path}`]: (init) =>
        (JSON.parse(init.body as string) as { text: string }).text === edited ? json(200, { url: "https://github.com/o/foundry/pull/42", number: 42 }) : json(status, refusal),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    edit(other);
    fireEvent.click(propose());
    await within(block("foundry")).findByText(refusal.error);
    edit();
    expect(propose().disabled).toBe(true);
    openRuns("foundry");
    openRuns("foundry");
    await waitFor(() => expect(area().value).toBe(loaded.text));
    edit();
    expect(propose().disabled).toBe(true);
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(2);
  });

  it("keeps holding a text that may have opened a pull request after a later proposal of another text is refused", async () => {
    const other = "factory:\n  base: trunk\n";
    await showConfig({
      [`POST ${path}`]: (init) => ((JSON.parse(init.body as string) as { text: string }).text === edited ? json(500, { error: "github said: Internal Server Error" }) : json(422, { error: "nothing changed" })),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("github said: Internal Server Error");
    edit(other);
    fireEvent.click(propose());
    await within(block("foundry")).findByText("nothing changed");
    edit();
    expect(propose().disabled).toBe(true);
  });

  it("drops a refusal that says nothing ran once the row closes and opens again", async () => {
    await showConfig({ [`POST ${path}`]: () => json(422, { error: "nothing changed" }) });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("nothing changed");
    openRuns("foundry");
    openRuns("foundry");
    await waitFor(() => expect(area().value).toBe(loaded.text));
    expect(within(block("foundry")).queryByText("nothing changed")).toBeNull();
    edit();
    expect(propose().disabled).toBe(false);
  });

  it.each([
    ["no url", { number: 42 }],
    ["no number", { url: "https://github.com/o/foundry/pull/42" }],
  ])("says a 200 with %s may have opened a pull request, links nothing, and holds Propose change for that text", async (_, answer) => {
    await showConfig({ [`POST ${path}`]: () => json(200, answer) });
    edit();
    fireEvent.click(propose());
    before(area(), await within(block("foundry")).findByText("the answer did not name the pull request it opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again"));
    expect(within(block("foundry")).queryByText("Pull request opened:")).toBeNull();
    expect(propose().disabled).toBe(true);
    edit(`${edited}# more\n`);
    expect(propose().disabled).toBe(false);
  });

  it("says a proposal whose answer never arrived may have opened a pull request, and holds Propose change for that text", async () => {
    await showConfig({
      [`POST ${path}`]: () => {
        throw new TypeError("Failed to fetch");
      },
    });
    edit();
    fireEvent.click(propose());
    expect(await within(block("foundry")).findByText("the answer did not arrive, so a pull request may have been opened: look for a foundry/config-* branch and its pull request on GitHub before proposing again")).toBeDefined();
    expect(within(block("foundry")).queryByText("Failed to fetch")).toBeNull();
    expect(propose().disabled).toBe(true);
  });

  it("offers Propose change again for the same text after an answer that says nothing ran", async () => {
    const daemon = await showConfig({
      [`POST ${path}`]: () => json(503, { error: "this machine no longer acts as coordinator, so nothing was read or changed; send it again" }),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("this machine no longer acts as coordinator, so nothing was read or changed; send it again");
    expect(propose().disabled).toBe(false);
    fireEvent.click(propose());
    await waitFor(() => expect(posts(configReads(daemon.reads))).toHaveLength(2));
  });

  it("reads the config again after the default branch moved with the config unchanged, keeps the edit, and proposes it on the new head", async () => {
    let current: FactoryConfig = loaded;
    let refuse = true;
    const daemon = await showConfig({
      [`GET ${path}`]: () => json(200, current),
      [`POST ${path}`]: () => (refuse ? json(409, { error: "the default branch moved since you read the config: look again" }) : json(200, { url: "https://github.com/o/foundry/pull/43", number: 43 })),
    });
    edit();
    current = { ...loaded, head: "def456" };
    fireEvent.click(propose());
    await within(block("foundry")).findByText("the default branch moved since you read the config: look again");
    await waitFor(() => expect(daemon.reads.filter((c) => c.url === path && c.method === "GET")).toHaveLength(2));
    expect(area().value).toBe(edited);
    await waitFor(() => expect(propose().disabled).toBe(false));
    refuse = false;
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    expect(posts(configReads(daemon.reads)).at(-1)).toEqual({ url: path, method: "POST", body: { text: edited, head: "def456" } });
    expect(within(block("foundry")).queryByText(/changed since you read it/)).toBeNull();
  });

  it("holds an edit made on the old config when the default branch moved and the config changed, and shows the config as it now reads", async () => {
    const changed = "factory:\n  base: main\n  gate: [x]\n";
    let current: FactoryConfig = loaded;
    const daemon = await showConfig({
      [`GET ${path}`]: () => json(200, current),
      [`POST ${path}`]: (init) =>
        (JSON.parse(init.body as string) as { head: string }).head === "abc123"
          ? json(409, { error: "the default branch moved since you read the config: look again" })
          : json(200, { url: "https://github.com/o/foundry/pull/44", number: 44 }),
    });
    edit();
    current = { ...loaded, text: changed, head: "def456" };
    fireEvent.click(propose());
    const notice = await within(block("foundry")).findByText("The config on main changed since you read it, and your edit does not have those changes. Propose change waits until you edit it again. It now reads:");
    before(area(), notice);
    expect(within(block("foundry")).getByLabelText("Factory config on main").textContent).toBe(changed);
    expect(area().value).toBe(edited);
    expect(propose().disabled).toBe(true);
    fireEvent.click(propose());
    expect(posts(configReads(daemon.reads))).toHaveLength(1);
    const merged = "factory:\n  base: develop\n  gate: [x]\n";
    edit(merged);
    expect(propose().disabled).toBe(false);
    fireEvent.click(propose());
    await within(block("foundry")).findByText("Pull request opened:");
    expect(posts(configReads(daemon.reads)).at(-1)).toEqual({ url: path, method: "POST", body: { text: merged, head: "def456" } });
    expect(within(block("foundry")).queryByText(/changed since you read it/)).toBeNull();
  });

  it("shows the new config in place of a text put back as it loaded while the config was read again", async () => {
    const changed = "factory:\n  base: main\n  gate: [x]\n";
    let answer: (response: Response) => void = () => {};
    let reads = 0;
    await showConfig({
      [`GET ${path}`]: () => (++reads === 1 ? json(200, loaded) : new Promise<Response>((resolve) => (answer = resolve))),
      [`POST ${path}`]: () => json(409, { error: "the default branch moved since you read the config: look again" }),
    });
    edit();
    fireEvent.click(propose());
    await within(block("foundry")).findByText("the default branch moved since you read the config: look again");
    await waitFor(() => expect(reads).toBe(2));
    edit(loaded.text);
    await act(async () => answer(json(200, { ...loaded, text: changed, head: "def456" })));
    await waitFor(() => expect(area().value).toBe(changed));
    expect(propose().disabled).toBe(true);
    expect(within(block("foundry")).queryByText(/changed since you read it/)).toBeNull();
  });

  it("reads the config afresh when the row is closed and opened again", async () => {
    let current: FactoryConfig = loaded;
    const daemon = await showConfig({ [`GET ${path}`]: () => json(200, current) });
    current = { ...loaded, text: "factory:\n  base: trunk\n", head: "def456" };
    openRuns("foundry");
    expect(screen.queryByRole("textbox", { name: "Factory config for foundry" })).toBeNull();
    openRuns("foundry");
    await waitFor(() => expect(area().value).toBe("factory:\n  base: trunk\n"));
    expect(configReads(daemon.reads)).toHaveLength(2);
  });
});
